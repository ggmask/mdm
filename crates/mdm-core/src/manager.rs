use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use chrono::Utc;
use directories::{ProjectDirs, UserDirs};
use mdm_database::Database;
use mdm_database::credentials::protect_secret;
use mdm_engines::components::{
    self, ProgressCallback, check_all_components, check_latest_releases_with_base,
};
use mdm_engines::security::{
    apply_filename_template, infer_filename_from_url, resolve_safe_destination, sanitize_filename,
    validate_url,
};
use mdm_engines::traits::{DownloadEngine, EngineUpdate, EngineUpdateTx};
use mdm_engines::{
    Aria2Config, Aria2Engine, BandwidthLimiter, HttpEngine, HttpEngineConfig, YtDlpConfig,
    YtDlpEngine,
};
use mdm_models::{
    AppEvent, AppSettings, ComponentInstallSource, ComponentOp, DashboardStats, DownloadEngineKind,
    DownloadId, DownloadSegment, DownloadState, DownloadTask, EngineBinaryInfo, EngineMetadata,
    ErrorCategory, FileCategory, HistoryRecord, HttpTaskMetadata, ManagedEngineKind,
    NewHttpDownloadRequest, NewTorrentDownloadRequest, NewVideoDownloadRequest, Priority,
    QueueConfig, QueueItem, QueueKind, QueueRunState, ScheduleAction, ScheduleRepeat, ScheduleRule,
    SpeedSample, StructuredError, TaskEventRecord, TorrentPreview, TorrentTaskMetadata,
    VideoAnalysis, VideoTaskMetadata, new_download_id,
};
use sysinfo::Networks;
use tokio::sync::{Mutex, RwLock, mpsc};
use tokio_util::sync::CancellationToken;

use crate::clipboard::spawn_clipboard_monitor;
use crate::diagnostics::{LogBuffer, export_redacted_diagnostics};
use crate::events::EventBus;
use crate::notifications::send_notification;
use crate::queue::QueueManager;

#[derive(Debug, Clone)]
pub struct ManagerSnapshot {
    pub state_version: u64,
    pub tasks: Vec<DownloadTask>,
    pub segments: HashMap<DownloadId, Vec<DownloadSegment>>,
    pub queue_config: QueueConfig,
    pub queue_items: Vec<QueueItem>,
    pub schedules: Vec<ScheduleRule>,
    pub settings: AppSettings,
    pub engines: Vec<EngineBinaryInfo>,
    pub stats: DashboardStats,
    pub speed_history: Vec<SpeedSample>,
    pub auto_exit_armed: bool,
    pub auto_exit_countdown_secs: Option<u32>,
}

type ComponentOpsMap =
    Arc<std::sync::RwLock<HashMap<ManagedEngineKind, (ComponentOp, Option<f32>)>>>;

pub struct DownloadManager {
    db: Database,
    settings: Arc<RwLock<AppSettings>>,
    clipboard_settings: Arc<RwLock<mdm_models::ClipboardSettings>>,
    tasks: Arc<RwLock<HashMap<DownloadId, DownloadTask>>>,
    segments: Arc<RwLock<HashMap<DownloadId, Vec<DownloadSegment>>>>,
    known_urls: Arc<RwLock<HashSet<String>>>,
    queue: Arc<Mutex<QueueManager>>,
    schedules: Arc<RwLock<Vec<ScheduleRule>>>,
    engines_info: Arc<RwLock<Vec<EngineBinaryInfo>>>,
    component_ops: ComponentOpsMap,
    speed_history: Arc<Mutex<VecDeque<SpeedSample>>>,
    session_peaks: Arc<Mutex<(u64, u64)>>,
    network_online: Arc<RwLock<bool>>,
    auto_exit_armed: Arc<Mutex<bool>>,
    auto_exit_countdown: Arc<Mutex<Option<u32>>>,
    state_version: Arc<AtomicU64>,
    http_engine: Arc<HttpEngine>,
    ytdlp_engine: Arc<YtDlpEngine>,
    aria2_engine: Arc<Aria2Engine>,
    global_dl_limiter: BandwidthLimiter,
    update_tx: EngineUpdateTx,
    events: EventBus,
    managed_engines_dir: PathBuf,
    default_downloads_dir: PathBuf,
    allow_local_http_targets: bool,
    log_buffer: Option<LogBuffer>,
    cancel_bg: CancellationToken,
    started_at: Instant,
}

impl DownloadManager {
    pub fn default_dirs() -> (PathBuf, PathBuf) {
        let downloads_dir = UserDirs::new()
            .and_then(|u| u.download_dir().map(|p| p.to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("C:\\Downloads"));
        let data_dir = ProjectDirs::from("com", "Mask", "MaskDownloadManager")
            .map(|p| p.data_local_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        (downloads_dir, data_dir)
    }

    pub async fn new(log_buffer: Option<LogBuffer>) -> Result<Arc<Self>> {
        let (downloads_dir, data_dir) = Self::default_dirs();
        Self::new_with_dirs(downloads_dir, data_dir, false, log_buffer).await
    }

    pub async fn new_with_dirs(
        default_downloads_dir: PathBuf,
        data_dir: PathBuf,
        allow_local_http_targets: bool,
        log_buffer: Option<LogBuffer>,
    ) -> Result<Arc<Self>> {
        tokio::fs::create_dir_all(&data_dir).await?;
        let managed_engines_dir = data_dir.join("engines");
        tokio::fs::create_dir_all(&managed_engines_dir).await?;

        let db_path = data_dir.join("mdm.db");
        let toml_path = data_dir.join("config.toml");
        let db = Database::open(&db_path, &toml_path)?;

        let recovered = db.recover_interrupted_tasks().unwrap_or(0);
        if recovered > 0 {
            tracing::info!("Recovered {recovered} interrupted download(s) into Paused state.");
        }

        let settings = db.load_settings(default_downloads_dir.clone(), data_dir.clone())?;
        let mut all_tasks = db.list_all_tasks()?;

        let mut task_map = HashMap::new();
        let mut seg_map = HashMap::new();
        let mut url_set = HashSet::new();

        for task in &mut all_tasks {
            if task.status == DownloadState::Completed && !task.file_path.exists() {
                task.file_missing = true;
                let _ = db.upsert_task(task);
            }
            url_set.insert(task.url.clone());
            let segs = db.list_segments(&task.id).unwrap_or_default();
            if !segs.is_empty() {
                seg_map.insert(task.id.clone(), segs);
            }
            task_map.insert(task.id.clone(), task.clone());
        }

        let mut queue = QueueManager::load(db.clone());
        queue.config.max_simultaneous_general = settings.downloads.max_simultaneous_downloads;
        queue.config.max_simultaneous_video = settings.downloads.max_simultaneous_video;
        queue.config.max_simultaneous_torrent = settings.downloads.max_simultaneous_torrent;
        queue.config.max_concurrent_connections = settings.downloads.max_concurrent_connections;
        queue.save_config();

        let mut cached_engines = db.list_engine_info().unwrap_or_default();
        for info in &mut cached_engines {
            let spec = components::spec_for(info.kind);
            if info.license.is_empty() {
                info.license = spec.license.to_string();
            }
            if info.upstream_url.is_empty() {
                info.upstream_url = spec.upstream_url.to_string();
            }
            if info.required_by.is_empty() {
                info.required_by = spec.required_by.iter().map(|s| s.to_string()).collect();
            }
        }

        let global_dl_limiter = BandwidthLimiter::new(settings.network.global_download_limit_bps);
        let http_cfg = build_http_config(&settings, allow_local_http_targets);
        let http_engine = Arc::new(HttpEngine::new(
            db.clone(),
            http_cfg,
            global_dl_limiter.clone(),
        ));
        let ytdlp_engine = Arc::new(YtDlpEngine::new(build_ytdlp_config(&settings)));
        let aria2_engine = Arc::new(Aria2Engine::new(build_aria2_config(&settings)));

        let (update_tx, update_rx) = mpsc::unbounded_channel();
        let events = EventBus::new(512);
        let clipboard_settings = Arc::new(RwLock::new(settings.clipboard.clone()));
        let known_urls = Arc::new(RwLock::new(url_set));
        let cancel_bg = CancellationToken::new();

        let auto_check = settings.engines.auto_check_updates;
        let auto_update = settings.engines.auto_update_engines;
        let schedules = db.list_schedules().unwrap_or_default();
        let mgr = Arc::new(Self {
            db,
            settings: Arc::new(RwLock::new(settings)),
            clipboard_settings: clipboard_settings.clone(),
            tasks: Arc::new(RwLock::new(task_map)),
            segments: Arc::new(RwLock::new(seg_map)),
            known_urls: known_urls.clone(),
            queue: Arc::new(Mutex::new(queue)),
            schedules: Arc::new(RwLock::new(schedules)),
            engines_info: Arc::new(RwLock::new(cached_engines)),
            component_ops: Arc::new(std::sync::RwLock::new(HashMap::new())),
            speed_history: Arc::new(Mutex::new(VecDeque::with_capacity(600))),
            session_peaks: Arc::new(Mutex::new((0, 0))),
            network_online: Arc::new(RwLock::new(true)),
            auto_exit_armed: Arc::new(Mutex::new(false)),
            auto_exit_countdown: Arc::new(Mutex::new(None)),
            state_version: Arc::new(AtomicU64::new(1)),
            http_engine,
            ytdlp_engine,
            aria2_engine,
            global_dl_limiter,
            update_tx,
            events: events.clone(),
            managed_engines_dir,
            default_downloads_dir,
            allow_local_http_targets,
            log_buffer,
            cancel_bg: cancel_bg.clone(),
            started_at: Instant::now(),
        });

        mgr.spawn_engine_update_loop(update_rx);
        mgr.spawn_background_ticker();
        spawn_clipboard_monitor(clipboard_settings, known_urls, events, cancel_bg);

        let mgr_engines = mgr.clone();
        tokio::spawn(async move {
            let infos = mgr_engines.refresh_engines(auto_check).await;
            if auto_check && auto_update {
                for info in infos {
                    if info.install_source == ComponentInstallSource::MdmManaged
                        && info.update_available
                        && info.healthy
                    {
                        let _ = mgr_engines.install_or_update_component(info.kind).await;
                    }
                }
            }
        });

        Ok(mgr)
    }

    pub fn events(&self) -> &EventBus {
        &self.events
    }

    pub fn db(&self) -> &Database {
        &self.db
    }

    pub fn managed_engines_dir(&self) -> &Path {
        &self.managed_engines_dir
    }

    pub fn recent_logs(&self) -> Vec<String> {
        self.log_buffer
            .as_ref()
            .map(|b| b.recent_lines())
            .unwrap_or_default()
    }

    pub fn current_state_version(&self) -> u64 {
        self.state_version.load(Ordering::Relaxed)
    }

    fn bump_version(&self) {
        self.state_version.fetch_add(1, Ordering::Relaxed);
    }

    pub async fn snapshot(&self) -> ManagerSnapshot {
        let mut tasks: Vec<DownloadTask> = self.tasks.read().await.values().cloned().collect();
        tasks.sort_by_key(|a| std::cmp::Reverse(a.created_at));
        let segments = self.segments.read().await.clone();
        let queue_guard = self.queue.lock().await;
        let queue_config = queue_guard.config.clone();
        let queue_items = queue_guard.items.clone();
        drop(queue_guard);
        let schedules = self.schedules.read().await.clone();
        let settings = self.settings.read().await.clone();
        let mut engines = self.engines_info.read().await.clone();
        if let Ok(ops) = self.component_ops.read() {
            for e in &mut engines {
                if let Some(&(op, prog)) = ops.get(&e.kind) {
                    e.active_op = Some(op);
                    e.op_progress = prog;
                }
            }
        }
        let speed_history = self.speed_history.lock().await.iter().copied().collect();
        let (peak_dl, peak_ul) = *self.session_peaks.lock().await;
        let network_online = *self.network_online.read().await;
        let auto_exit_armed = *self.auto_exit_armed.lock().await;
        let auto_exit_countdown_secs = *self.auto_exit_countdown.lock().await;

        let mut stats = DashboardStats {
            session_peak_download_bps: peak_dl,
            session_peak_upload_bps: peak_ul,
            network_online,
            ..Default::default()
        };

        for t in &tasks {
            stats.total_downloaded_bytes = stats
                .total_downloaded_bytes
                .saturating_add(t.downloaded_size);
            stats.total_uploaded_bytes = stats.total_uploaded_bytes.saturating_add(t.uploaded_size);
            if t.status.is_active() {
                stats.active_count += 1;
                stats.current_download_bps = stats.current_download_bps.saturating_add(t.speed_bps);
                stats.current_upload_bps =
                    stats.current_upload_bps.saturating_add(t.upload_speed_bps);
            } else if matches!(t.status, DownloadState::Queued | DownloadState::Pending) {
                stats.queued_count += 1;
            } else if t.status == DownloadState::Completed {
                stats.completed_count += 1;
            } else if t.status == DownloadState::Failed {
                stats.failed_count += 1;
            }
        }

        ManagerSnapshot {
            state_version: self.current_state_version(),
            tasks,
            segments,
            queue_config,
            queue_items,
            schedules,
            settings,
            engines,
            stats,
            speed_history,
            auto_exit_armed,
            auto_exit_countdown_secs,
        }
    }

    pub async fn add_http_download(
        &self,
        req: NewHttpDownloadRequest,
    ) -> Result<DownloadId, StructuredError> {
        let settings = self.settings.read().await.clone();
        let allow_local = self.is_local_allowed_in_tests().await;
        let (parsed_url, _) = validate_url(&req.url, settings.advanced.ftp_enabled, allow_local)?;

        let mut meta = HttpTaskMetadata {
            custom_headers: req.custom_headers,
            user_agent: req.user_agent,
            referer: req.referer,
            cookies_protected: req
                .cookies
                .as_deref()
                .filter(|s| !s.is_empty())
                .and_then(|s| protect_secret(s).ok()),
            auth_username: req.auth_username,
            auth_password_protected: req
                .auth_password
                .as_deref()
                .filter(|s| !s.is_empty())
                .and_then(|s| protect_secret(s).ok()),
            auth_header_protected: req
                .auth_header
                .as_deref()
                .filter(|s| !s.is_empty())
                .and_then(|s| protect_secret(s).ok()),
            proxy_url: req.proxy_url,
            requested_connections: req
                .connections
                .unwrap_or(settings.downloads.default_connections)
                .clamp(1, 32),
            connect_timeout_secs: Some(settings.network.connect_timeout_secs),
            read_timeout_secs: Some(settings.network.read_timeout_secs),
            auto_extract_archive: req.auto_extract_archive,
            use_partial_extension: settings.downloads.use_mdm_partial_extension,
            ..Default::default()
        };

        // Fast metadata probe when adding (non-fatal if server rejects HEAD; actual download probes too).
        let mut probed_total = None;
        let mut probed_filename = req
            .filename
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(sanitize_filename);

        if let Ok(probe) = self.http_engine.probe_url(&req.url, &meta).await {
            probed_total = probe.total_size;
            if probed_filename.is_none() {
                probed_filename = Some(probe.filename);
            }
            meta.etag = probe.etag;
            meta.last_modified = probe.last_modified;
            meta.accept_ranges = probe.accept_ranges;
            meta.content_type = probe.content_type;
        }

        let has_explicit_filename = req
            .filename
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        let raw_filename =
            probed_filename.unwrap_or_else(|| infer_filename_from_url(&parsed_url, None));
        let category = if settings.downloads.auto_categorize {
            FileCategory::detect_with_rules(
                &settings.categories,
                DownloadEngineKind::Http,
                &raw_filename,
            )
        } else {
            settings.downloads.default_category
        };
        let filename = if has_explicit_filename {
            raw_filename
        } else {
            apply_filename_template(
                &settings.downloads.filename_template,
                &raw_filename,
                category.label(),
            )
        };
        let save_dir = req
            .save_dir
            .unwrap_or_else(|| self.resolve_category_dir(&settings, category));
        let _ = std::fs::create_dir_all(&save_dir);
        let dup_policy = req
            .duplicate_override
            .unwrap_or(settings.downloads.duplicate_policy);
        let file_path = resolve_safe_destination(&save_dir, &filename, dup_policy)?;

        let id = new_download_id();
        let now = Utc::now();
        let task = DownloadTask {
            id: id.clone(),
            name: file_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&filename)
                .to_string(),
            url: req.url.trim().to_string(),
            engine: DownloadEngineKind::Http,
            status: if req.auto_start {
                DownloadState::Queued
            } else {
                DownloadState::Pending
            },
            category,
            save_dir,
            file_path,
            total_size: probed_total,
            downloaded_size: 0,
            speed_bps: 0,
            average_speed_bps: 0,
            upload_speed_bps: 0,
            uploaded_size: 0,
            eta_seconds: None,
            connections: meta.requested_connections,
            max_speed_bps: req.max_speed_bps,
            priority: req.priority,
            retry_count: 0,
            max_retries: settings.downloads.max_retries,
            checksum_sha256: req.checksum_sha256,
            checksum_verified: None,
            file_missing: false,
            created_at: now,
            updated_at: now,
            started_at: None,
            completed_at: None,
            error: None,
            metadata: EngineMetadata::Http(meta),
        };

        self.insert_new_task(task, req.auto_start).await?;
        Ok(id)
    }

    pub async fn import_http_urls(
        &self,
        urls: Vec<String>,
        save_dir: Option<PathBuf>,
        connections: Option<u16>,
        auto_start: bool,
    ) -> Vec<Result<DownloadId, StructuredError>> {
        let mut results = Vec::new();
        for raw in urls {
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let req = NewHttpDownloadRequest {
                url: trimmed.to_string(),
                filename: None,
                save_dir: save_dir.clone(),
                connections,
                priority: Priority::Normal,
                max_speed_bps: None,
                checksum_sha256: None,
                custom_headers: Default::default(),
                user_agent: None,
                referer: None,
                cookies: None,
                auth_username: None,
                auth_password: None,
                auth_header: None,
                proxy_url: None,
                auto_start,
                auto_extract_archive: false,
                duplicate_override: None,
            };
            results.push(self.add_http_download(req).await);
        }
        results
    }

    pub async fn analyze_video(
        &self,
        url: &str,
        analyze_playlist: bool,
        cookies_from_browser: Option<String>,
        cookies_file: Option<String>,
        custom_headers: std::collections::BTreeMap<String, String>,
    ) -> Result<VideoAnalysis, StructuredError> {
        self.ytdlp_engine
            .analyze_url(
                url,
                analyze_playlist,
                cookies_from_browser.as_deref(),
                cookies_file.as_deref(),
                &custom_headers,
            )
            .await
    }

    pub async fn add_video_download(
        &self,
        req: NewVideoDownloadRequest,
    ) -> Result<DownloadId, StructuredError> {
        let mut ids = self.add_video_downloads(req).await?;
        ids.pop().ok_or_else(|| {
            StructuredError::new(
                ErrorCategory::UnsupportedVideo,
                "No video downloads were created.",
                "The download request did not produce any queueable tasks.",
                "Verify the URL or playlist selection and try again.",
                false,
            )
        })
    }

    /// Creates one queued download task for a single video, or one task per selected playlist entry.
    pub async fn add_video_downloads(
        &self,
        mut req: NewVideoDownloadRequest,
    ) -> Result<Vec<DownloadId>, StructuredError> {
        let settings = self.settings.read().await.clone();
        validate_url(&req.url, false, false)?;

        // Auto-expand playlist URLs submitted directly (before UI preview finishes or via Batch import).
        if req.playlist_entries.is_empty()
            && req.playlist_selected_indices.is_empty()
            && mdm_engines::ytdlp::is_explicit_playlist_url(&req.url)
            && let Ok(analysis) = self
                .ytdlp_engine
                .analyze_url(
                    &req.url,
                    true,
                    req.cookies_from_browser.as_deref(),
                    req.cookies_file_path.as_deref(),
                    &req.custom_headers,
                )
                .await
            && analysis.is_playlist
            && !analysis.entries.is_empty()
        {
            req.playlist_entries = analysis.entries;
            if req.playlist_title.is_none() {
                req.playlist_title = Some(analysis.title);
            }
            if req.uploader.is_none() {
                req.uploader = analysis.uploader;
            }
        }

        let ext = if req.audio_only {
            let a = req.audio_format.as_str();
            if a == "best" { "m4a" } else { a }
        } else {
            req.output_format.as_str()
        };

        let category = if req.audio_only {
            FileCategory::Audio
        } else {
            FileCategory::Videos
        };

        let mut save_dir = req
            .save_dir
            .clone()
            .unwrap_or_else(|| self.resolve_category_dir(&settings, category));
        if req.organize_playlist_folder
            && let Some(ref pl_title) = req.playlist_title
            && !pl_title.trim().is_empty()
        {
            save_dir = save_dir.join(sanitize_filename(pl_title));
        }
        std::fs::create_dir_all(&save_dir).map_err(|e| {
            StructuredError::permission_denied(format!("Failed to create folder: {e}"))
        })?;

        let build_task = |task_url: &str,
                          raw_name: &str,
                          playlist_index: Option<u32>,
                          playlist_items_spec: Option<String>,
                          uploader: Option<String>,
                          duration_secs: Option<u64>,
                          thumbnail_url: Option<String>|
         -> Result<DownloadTask, StructuredError> {
            let title = sanitize_filename(raw_name);
            let expected_suffix = format!(".{}", ext.to_ascii_lowercase());
            let filename = if title.to_ascii_lowercase().ends_with(&expected_suffix) {
                title.clone()
            } else {
                format!("{title}.{ext}")
            };
            let file_path = resolve_safe_destination(
                &save_dir,
                &filename,
                settings.downloads.duplicate_policy,
            )?;
            let meta = VideoTaskMetadata {
                quality_label: req.quality.label().to_string(),
                quality_preset: Some(req.quality),
                format_id: req.custom_format_id.clone(),
                output_format: req.output_format.as_str().to_string(),
                audio_only: req.audio_only,
                audio_format: Some(req.audio_format.as_str().to_string()),
                audio_bitrate_kbps: req.audio_bitrate_kbps,
                embed_subtitles: req.embed_subtitles,
                external_subtitles: req.external_subtitles,
                auto_subtitles: req.auto_subtitles,
                subtitle_lang: req.subtitle_lang.clone(),
                embed_thumbnail: req.embed_thumbnail,
                embed_metadata: req.embed_metadata,
                embed_chapters: req.embed_chapters,
                playlist_title: req.playlist_title.clone(),
                playlist_index,
                playlist_items_spec,
                uploader,
                duration_secs,
                thumbnail_url,
                cookies_from_browser: req.cookies_from_browser.clone(),
                cookies_file_path: req.cookies_file_path.clone(),
                custom_headers: req.custom_headers.clone(),
                child_pid: None,
                duplicate_policy: Some(settings.downloads.duplicate_policy),
            };

            let id = new_download_id();
            let now = Utc::now();
            Ok(DownloadTask {
                id,
                name: title,
                url: task_url.trim().to_string(),
                engine: DownloadEngineKind::Video,
                status: if req.auto_start {
                    DownloadState::Queued
                } else {
                    DownloadState::Pending
                },
                category,
                save_dir: save_dir.clone(),
                file_path,
                total_size: None,
                downloaded_size: 0,
                speed_bps: 0,
                average_speed_bps: 0,
                upload_speed_bps: 0,
                uploaded_size: 0,
                eta_seconds: None,
                connections: 1,
                max_speed_bps: None,
                priority: Priority::Normal,
                retry_count: 0,
                max_retries: settings.downloads.max_retries,
                checksum_sha256: None,
                checksum_verified: None,
                file_missing: false,
                created_at: now,
                updated_at: now,
                started_at: None,
                completed_at: None,
                error: None,
                metadata: EngineMetadata::Video(meta),
            })
        };

        if !req.playlist_entries.is_empty() {
            let selected_entries: Vec<&mdm_models::PlaylistEntry> = req
                .playlist_entries
                .iter()
                .filter(|entry| {
                    if req.playlist_selected_indices.is_empty() {
                        entry.selected
                    } else {
                        entry.selected && req.playlist_selected_indices.contains(&entry.index)
                    }
                })
                .collect();

            if selected_entries.is_empty() {
                return Err(StructuredError::new(
                    ErrorCategory::UnsupportedVideo,
                    "No playlist items selected for download.",
                    "The playlist was analyzed, but 0 items are currently checked.",
                    "Select one or more videos in the playlist list and try again.",
                    false,
                ));
            }

            let width = if req.playlist_entries.len() >= 100 {
                3
            } else {
                2
            };
            let mut ids = Vec::with_capacity(selected_entries.len());
            for entry in selected_entries {
                validate_url(&entry.url, false, false)?;
                let item_title = entry.title.trim();
                let raw_name = if item_title.is_empty() {
                    format!("{:0width$} - video_{}", entry.index, entry.index)
                } else {
                    format!("{:0width$} - {}", entry.index, item_title)
                };
                let task = build_task(
                    &entry.url,
                    &raw_name,
                    Some(entry.index),
                    None,
                    entry.uploader.clone().or_else(|| req.uploader.clone()),
                    entry.duration_secs,
                    None,
                )?;
                let id = task.id.clone();
                self.insert_task_record(task, req.auto_start).await?;
                ids.push(id);
            }
            self.dispatch_queue().await;
            return Ok(ids);
        }

        let title = req
            .title
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("video_download");

        let items_spec = if !req.playlist_selected_indices.is_empty() {
            Some(
                req.playlist_selected_indices
                    .iter()
                    .map(|i| i.to_string())
                    .collect::<Vec<_>>()
                    .join(","),
            )
        } else if mdm_engines::ytdlp::is_explicit_playlist_url(&req.url) {
            Some("1-200".to_string())
        } else {
            None
        };

        let task = build_task(
            &req.url,
            title,
            None,
            items_spec,
            req.uploader.clone(),
            req.duration_secs,
            req.thumbnail_url.clone(),
        )?;
        let id = task.id.clone();
        self.insert_new_task(task, req.auto_start).await?;
        Ok(vec![id])
    }

    pub async fn preview_torrent(
        &self,
        source: &str,
        is_file: bool,
    ) -> Result<TorrentPreview, StructuredError> {
        self.aria2_engine.preview_torrent(source, is_file).await
    }

    pub async fn add_torrent_download(
        &self,
        req: NewTorrentDownloadRequest,
    ) -> Result<DownloadId, StructuredError> {
        let settings = self.settings.read().await.clone();
        if !req.is_torrent_file {
            validate_url(&req.source, false, false)?;
        }

        let name = req
            .name
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(sanitize_filename)
            .unwrap_or_else(|| "Torrent Download".to_string());

        let save_dir = req
            .save_dir
            .unwrap_or_else(|| settings.torrent.download_dir.clone());
        let _ = std::fs::create_dir_all(&save_dir);
        let file_path = save_dir.join(&name);

        let total_size: u64 = req
            .files
            .iter()
            .filter(|f| {
                req.selected_file_indices.is_empty() || req.selected_file_indices.contains(&f.index)
            })
            .map(|f| f.size_bytes)
            .sum();

        let meta = TorrentTaskMetadata {
            aria2_gid: None,
            info_hash: None,
            torrent_file_path: if req.is_torrent_file {
                Some(req.source.clone())
            } else {
                None
            },
            selected_file_indices: req.selected_file_indices,
            files: req.files,
            seed_ratio_limit: req.seed_ratio_limit.or(settings.torrent.default_seed_ratio),
            seed_time_limit_mins: req.seed_time_limit_mins,
            seeding_enabled: settings.torrent.seed_after_completion,
            is_seeding: false,
            peers: 0,
            seeds: 0,
            ratio: 0.0,
            max_upload_bps: req.max_upload_bps,
            trackers: Vec::new(),
        };

        let id = new_download_id();
        let now = Utc::now();
        let task = DownloadTask {
            id: id.clone(),
            name,
            url: req.source,
            engine: DownloadEngineKind::Torrent,
            status: if req.auto_start {
                DownloadState::Queued
            } else {
                DownloadState::Pending
            },
            category: FileCategory::Torrents,
            save_dir,
            file_path,
            total_size: if total_size > 0 {
                Some(total_size)
            } else {
                None
            },
            downloaded_size: 0,
            speed_bps: 0,
            average_speed_bps: 0,
            upload_speed_bps: 0,
            uploaded_size: 0,
            eta_seconds: None,
            connections: 1,
            max_speed_bps: req.max_download_bps,
            priority: Priority::Normal,
            retry_count: 0,
            max_retries: settings.downloads.max_retries,
            checksum_sha256: None,
            checksum_verified: None,
            file_missing: false,
            created_at: now,
            updated_at: now,
            started_at: None,
            completed_at: None,
            error: None,
            metadata: EngineMetadata::Torrent(meta),
        };

        self.insert_new_task(task, req.auto_start).await?;
        Ok(id)
    }

    async fn insert_task_record(
        &self,
        task: DownloadTask,
        auto_enqueue: bool,
    ) -> Result<(), StructuredError> {
        let id = task.id.clone();
        self.db.upsert_task(&task).map_err(|e| {
            StructuredError::new(
                ErrorCategory::DatabaseError,
                "Failed to persist download task.",
                e.to_string(),
                "Check database permissions.",
                false,
            )
        })?;
        let _ = self
            .db
            .append_event(&id, "created", "Download task created");

        self.known_urls.write().await.insert(task.url.clone());
        self.tasks.write().await.insert(id.clone(), task.clone());

        if auto_enqueue {
            let mut q = self.queue.lock().await;
            q.enqueue(&task);
        }
        self.bump_version();
        self.events.publish(AppEvent::TaskAdded(id));
        Ok(())
    }

    async fn insert_new_task(
        &self,
        task: DownloadTask,
        auto_enqueue: bool,
    ) -> Result<(), StructuredError> {
        self.insert_task_record(task, auto_enqueue).await?;
        self.dispatch_queue().await;
        Ok(())
    }

    pub async fn start_task(&self, id: &str) -> Result<(), StructuredError> {
        self.start_task_inner(id, false).await
    }

    async fn start_queued_retry(&self, id: &str) -> Result<(), StructuredError> {
        self.start_task_inner(id, true).await
    }

    async fn start_task_inner(
        &self,
        id: &str,
        only_if_queued: bool,
    ) -> Result<(), StructuredError> {
        let task = {
            let mut tasks = self.tasks.write().await;
            let Some(task) = tasks.get_mut(id) else {
                return Ok(());
            };
            if only_if_queued && task.status != DownloadState::Queued {
                return Ok(());
            }
            if task.status.is_active() || task.status == DownloadState::Completed {
                return Ok(());
            }
            task.error = None;
            // Mark Preparing immediately under lock so concurrent dispatch_queue calls never double-start.
            task.status = DownloadState::Preparing;
            task.started_at.get_or_insert_with(Utc::now);
            task.updated_at = Utc::now();
            let cloned = task.clone();
            if let Err(err) = self.db.upsert_task(&cloned) {
                tracing::warn!(task_id = %cloned.id, "Failed to persist task start: {err}");
            }
            cloned
        };

        let tx = self.update_tx.clone();
        let res = match task.engine {
            DownloadEngineKind::Http => self.http_engine.start(task.clone(), tx).await,
            DownloadEngineKind::Video => self.ytdlp_engine.start(task.clone(), tx).await,
            DownloadEngineKind::Torrent => self.aria2_engine.start(task.clone(), tx).await,
        };
        if let Err(ref err) = res {
            let name = {
                let mut tasks = self.tasks.write().await;
                if let Some(t) = tasks.get_mut(id) {
                    t.status = DownloadState::Failed;
                    t.error = Some(err.clone());
                    t.speed_bps = 0;
                    t.upload_speed_bps = 0;
                    t.updated_at = Utc::now();
                    let _ = self.db.upsert_task(t);
                    t.name.clone()
                } else {
                    id.to_string()
                }
            };
            self.queue.lock().await.remove(id);
            let _ = self.db.append_event(id, "failed", &err.message);
            self.events.publish(AppEvent::TaskFailed {
                task_id: id.to_string(),
                name,
                message: err.message.clone(),
            });
        }
        res
    }

    pub async fn pause_task(&self, id: &str) -> Result<(), StructuredError> {
        let (engine, was_queued) = {
            let mut tasks = self.tasks.write().await;
            let Some(task) = tasks.get_mut(id) else {
                return Ok(());
            };
            if !task.status.can_pause() {
                return Ok(());
            }
            let queued = matches!(task.status, DownloadState::Queued | DownloadState::Pending);
            if queued {
                task.status = DownloadState::Paused;
                task.speed_bps = 0;
                task.upload_speed_bps = 0;
                task.updated_at = Utc::now();
                let _ = self.db.upsert_task(task);
            } else {
                let _ = task.status.transition_to(DownloadState::Pausing);
                task.updated_at = Utc::now();
                let _ = self.db.upsert_task(task);
            }
            (task.engine, queued)
        };

        let _ = self.db.append_event(id, "paused", "Pause requested");
        if !was_queued {
            match engine {
                DownloadEngineKind::Http => self.http_engine.pause(id).await?,
                DownloadEngineKind::Video => self.ytdlp_engine.pause(id).await?,
                DownloadEngineKind::Torrent => self.aria2_engine.pause(id).await?,
            }
        }
        self.bump_version();
        self.events.publish(AppEvent::TaskUpdated(id.to_string()));
        Ok(())
    }

    pub async fn resume_task(&self, id: &str) -> Result<(), StructuredError> {
        let task = {
            let mut tasks = self.tasks.write().await;
            let Some(task) = tasks.get_mut(id) else {
                return Ok(());
            };
            if !task.status.can_resume() {
                return Ok(());
            }
            task.error = None;
            task.status = DownloadState::Resuming;
            task.started_at.get_or_insert_with(Utc::now);
            task.updated_at = Utc::now();
            let cloned = task.clone();
            let _ = self.db.upsert_task(&cloned);
            cloned
        };

        let _ = self.db.append_event(id, "resumed", "Resume requested");
        let tx = self.update_tx.clone();
        match task.engine {
            DownloadEngineKind::Http => self.http_engine.resume(task, tx).await,
            DownloadEngineKind::Video => self.ytdlp_engine.resume(task, tx).await,
            DownloadEngineKind::Torrent => self.aria2_engine.resume(task, tx).await,
        }
    }

    pub async fn cancel_task(&self, id: &str) -> Result<(), StructuredError> {
        let (engine, is_active) = {
            let mut tasks = self.tasks.write().await;
            let Some(task) = tasks.get_mut(id) else {
                return Ok(());
            };
            if !task.status.can_cancel() {
                return Ok(());
            }
            let active = task.status.is_active();
            if !active {
                task.status = DownloadState::Cancelled;
                task.speed_bps = 0;
                task.upload_speed_bps = 0;
                task.updated_at = Utc::now();
                let partial = task.partial_path();
                if partial.exists() {
                    let _ = std::fs::remove_file(partial);
                }
                let _ = self.db.upsert_task(task);
            }
            (task.engine, active)
        };

        self.queue.lock().await.remove(id);
        let _ = self.db.append_event(id, "cancelled", "Task cancelled");

        if is_active {
            match engine {
                DownloadEngineKind::Http => self.http_engine.cancel(id).await?,
                DownloadEngineKind::Video => self.ytdlp_engine.cancel(id).await?,
                DownloadEngineKind::Torrent => self.aria2_engine.cancel(id).await?,
            }
        }
        self.bump_version();
        self.events.publish(AppEvent::TaskUpdated(id.to_string()));
        self.dispatch_queue().await;
        Ok(())
    }

    pub async fn retry_task(&self, id: &str) -> Result<(), StructuredError> {
        {
            let mut tasks = self.tasks.write().await;
            let Some(task) = tasks.get_mut(id) else {
                return Ok(());
            };
            if !task.status.can_retry() {
                return Ok(());
            }
            task.error = None;
            task.retry_count = 0;
            task.status = DownloadState::Queued;
            task.updated_at = Utc::now();
            let _ = self.db.upsert_task(task);
            self.queue.lock().await.enqueue(task);
        }
        let _ = self.db.append_event(id, "retry", "Retry queued");
        self.dispatch_queue().await;
        Ok(())
    }

    pub async fn pause_all(&self) {
        let ids: Vec<DownloadId> = self
            .tasks
            .read()
            .await
            .values()
            .filter(|t| t.status.can_pause())
            .map(|t| t.id.clone())
            .collect();
        for id in ids {
            let _ = self.pause_task(&id).await;
        }
    }

    pub async fn resume_all(&self) {
        let ids: Vec<DownloadId> = self
            .tasks
            .read()
            .await
            .values()
            .filter(|t| t.status == DownloadState::Paused)
            .map(|t| t.id.clone())
            .collect();
        for id in ids {
            let _ = self.resume_task(&id).await;
        }
    }

    pub async fn remove_task(&self, id: &str, delete_file: bool) -> Result<()> {
        let task_opt = {
            let tasks = self.tasks.read().await;
            tasks.get(id).cloned()
        };
        if let Some(task) = task_opt {
            if task.status.is_active() {
                let _ = self.cancel_task(id).await;
            }
            if delete_file {
                let torrent_root = self.settings.read().await.torrent.download_dir.clone();
                let is_protected_root = task.file_path == task.save_dir
                    || task.file_path == self.default_downloads_dir
                    || task.file_path == torrent_root;
                if task.file_path.exists() {
                    if task.file_path.is_dir() {
                        if is_protected_root {
                            tracing::warn!(
                                task_id = %id,
                                path = %task.file_path.display(),
                                "Refusing to recursively delete protected download directory"
                            );
                        } else {
                            let _ = std::fs::remove_dir_all(&task.file_path);
                        }
                    } else {
                        let _ = std::fs::remove_file(&task.file_path);
                    }
                }
                let partial = task.partial_path();
                if partial != task.file_path && partial.exists() {
                    let _ = std::fs::remove_file(partial);
                }
            }
            if matches!(
                task.status,
                DownloadState::Completed | DownloadState::Failed | DownloadState::Cancelled
            ) {
                let _ = self.db.insert_history_from_task(&task);
            }
        }

        self.queue.lock().await.remove(id);
        self.tasks.write().await.remove(id);
        self.segments.write().await.remove(id);
        self.db.delete_task(id)?;
        self.bump_version();
        self.events.publish(AppEvent::TaskRemoved(id.to_string()));
        Ok(())
    }

    /// Removes all failed and cancelled tasks from the active list and database, cleans any
    /// leftover `.mdm-partial` files, and clears failed/cancelled history records.
    pub async fn clear_failed_and_cancelled(&self) -> Result<usize> {
        let targets: Vec<(DownloadId, PathBuf)> = {
            let tasks = self.tasks.read().await;
            tasks
                .values()
                .filter(|t| matches!(t.status, DownloadState::Failed | DownloadState::Cancelled))
                .map(|t| (t.id.clone(), t.partial_path()))
                .collect()
        };

        let mut removed_tasks = 0usize;
        {
            let mut q = self.queue.lock().await;
            let mut tasks = self.tasks.write().await;
            let mut segs = self.segments.write().await;
            for (id, partial) in &targets {
                q.remove(id);
                tasks.remove(id);
                segs.remove(id);
                let _ = self.db.delete_task(id);
                if partial.exists() {
                    let _ = std::fs::remove_file(partial);
                }
                removed_tasks += 1;
            }
        }

        let removed_hist = self.db.clear_failed_and_cancelled_history()?;
        self.bump_version();
        for (id, _) in targets {
            self.events.publish(AppEvent::TaskRemoved(id));
        }
        Ok(removed_tasks.max(removed_hist))
    }

    /// Clears all completed, failed, and cancelled tasks plus SQLite history,
    /// while preserving active, downloading, queued, pending, and paused downloads.
    pub async fn clear_finished_and_history(&self) -> Result<usize> {
        let targets: Vec<(DownloadId, Option<PathBuf>)> = {
            let tasks = self.tasks.read().await;
            tasks
                .values()
                .filter(|t| {
                    matches!(
                        t.status,
                        DownloadState::Completed | DownloadState::Failed | DownloadState::Cancelled
                    )
                })
                .map(|t| {
                    let partial =
                        if matches!(t.status, DownloadState::Failed | DownloadState::Cancelled) {
                            Some(t.partial_path())
                        } else {
                            None
                        };
                    (t.id.clone(), partial)
                })
                .collect()
        };

        let mut removed_tasks = 0usize;
        {
            let mut q = self.queue.lock().await;
            let mut tasks = self.tasks.write().await;
            let mut segs = self.segments.write().await;
            for (id, partial_opt) in &targets {
                q.remove(id);
                tasks.remove(id);
                segs.remove(id);
                let _ = self.db.delete_task(id);
                if let Some(partial) = partial_opt
                    && partial.exists()
                {
                    let _ = std::fs::remove_file(partial);
                }
                removed_tasks += 1;
            }
        }

        self.db.clear_history()?;
        self.bump_version();
        for (id, _) in targets {
            self.events.publish(AppEvent::TaskRemoved(id));
        }
        Ok(removed_tasks)
    }

    pub async fn set_task_priority(&self, id: &str, priority: Priority) {
        if let Some(task) = self.tasks.write().await.get_mut(id) {
            task.priority = priority;
            task.updated_at = Utc::now();
            let _ = self.db.upsert_task(task);
        }
        self.queue.lock().await.set_priority(id, priority);
        self.bump_version();
        self.events.publish(AppEvent::TaskUpdated(id.to_string()));
    }

    pub async fn set_task_speed_limit(&self, id: &str, limit_bps: Option<u64>) {
        let engine_opt = {
            let mut tasks = self.tasks.write().await;
            if let Some(t) = tasks.get_mut(id) {
                t.max_speed_bps = limit_bps;
                t.updated_at = Utc::now();
                let _ = self.db.upsert_task(t);
                Some(t.engine)
            } else {
                None
            }
        };
        if let Some(eng) = engine_opt {
            match eng {
                DownloadEngineKind::Http => {
                    self.http_engine.set_task_speed_limit(id, limit_bps).await
                }
                DownloadEngineKind::Torrent => {
                    let _ = self.aria2_engine.set_task_limits(id, limit_bps, None).await;
                }
                DownloadEngineKind::Video => {}
            }
        }
        self.bump_version();
        self.events.publish(AppEvent::TaskUpdated(id.to_string()));
    }

    pub async fn stop_torrent_seeding(&self, id: &str) -> Result<(), StructuredError> {
        self.aria2_engine.stop_seeding(id).await
    }

    pub async fn update_torrent_selected_files(
        &self,
        id: &str,
        selected_indices: Vec<usize>,
    ) -> Result<(), StructuredError> {
        self.aria2_engine
            .update_torrent_files(id, &selected_indices)
            .await?;
        let mut tasks = self.tasks.write().await;
        if let Some(t) = tasks.get_mut(id)
            && let EngineMetadata::Torrent(ref mut tm) = t.metadata
        {
            tm.selected_file_indices = selected_indices.clone();
            for f in &mut tm.files {
                f.selected = selected_indices.contains(&f.index);
            }
            t.updated_at = Utc::now();
            if let Err(err) = self.db.upsert_task(t) {
                tracing::warn!(task_id = %id, "Failed to persist torrent file selection: {err}");
            }
        }
        self.bump_version();
        self.events.publish(AppEvent::TaskUpdated(id.to_string()));
        Ok(())
    }

    pub async fn refresh_task_url(
        &self,
        id: &str,
        new_url: String,
        cookies: Option<String>,
        referer: Option<String>,
        auth_header: Option<String>,
    ) -> Result<(), StructuredError> {
        let settings = self.settings.read().await.clone();
        let allow_local = self.is_local_allowed_in_tests().await;
        validate_url(&new_url, settings.advanced.ftp_enabled, allow_local)?;

        let mut tasks = self.tasks.write().await;
        let task = tasks.get_mut(id).ok_or_else(|| {
            StructuredError::new(
                ErrorCategory::InvalidStateTransition,
                "Download task no longer exists.",
                id.to_string(),
                "Refresh the download list.",
                false,
            )
        })?;
        if task.status.is_active() || task.status == DownloadState::Completed {
            return Err(StructuredError::new(
                ErrorCategory::InvalidStateTransition,
                "Pause the active download before refreshing its URL.",
                format!("Current state: {:?}", task.status),
                "Pause the task and try again.",
                false,
            ));
        }

        task.url = new_url.trim().to_string();
        task.error = None;
        if let EngineMetadata::Http(ref mut hm) = task.metadata {
            if let Some(c) = cookies.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                hm.cookies_protected = protect_secret(c).ok();
            }
            if let Some(r) = referer.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                hm.referer = Some(r.to_string());
            }
            if let Some(a) = auth_header
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                hm.auth_header_protected = protect_secret(a).ok();
            }
        }
        task.updated_at = Utc::now();
        if let Err(err) = self.db.upsert_task(task) {
            tracing::warn!(task_id = %id, "Failed to persist refreshed task URL: {err}");
        }
        drop(tasks);
        let _ = self
            .db
            .append_event(id, "url_refreshed", "Source URL updated by user");
        self.bump_version();
        self.bump_version();
        self.events.publish(AppEvent::TaskUpdated(id.to_string()));
        Ok(())
    }

    pub async fn verify_completed_task_sha256(&self, id: &str) -> Result<String> {
        let (path, expected) = {
            let tasks = self.tasks.read().await;
            let t = tasks.get(id).context("Task not found")?;
            (t.file_path.clone(), t.checksum_sha256.clone())
        };
        if !path.exists() {
            anyhow::bail!("File does not exist at {}", path.display());
        }
        let path_clone = path.clone();
        let actual = tokio::task::spawn_blocking(move || {
            mdm_engines::components::verify::sha256_file(&path_clone)
        })
        .await
        .context("SHA-256 verification task panicked")??;

        let verified = expected
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|exp| exp.eq_ignore_ascii_case(&actual));

        {
            let mut tasks = self.tasks.write().await;
            if let Some(t) = tasks.get_mut(id) {
                if t.checksum_sha256.is_none() {
                    t.checksum_sha256 = Some(actual.clone());
                }
                t.checksum_verified = verified.or(Some(true));
                t.updated_at = Utc::now();
                if let Err(err) = self.db.upsert_task(t) {
                    tracing::warn!(task_id = %id, "Failed to persist checksum verification: {err}");
                }
            }
        }
        self.bump_version();
        self.bump_version();
        self.events.publish(AppEvent::TaskUpdated(id.to_string()));
        Ok(actual)
    }

    pub async fn upsert_schedule(&self, mut rule: ScheduleRule) -> Result<()> {
        if rule.id.trim().is_empty() {
            rule.id = new_download_id();
        }
        rule.next_run_at = crate::scheduler::compute_next_run(&rule, chrono::Local::now());
        self.db.upsert_schedule(&rule)?;
        let schedules = self.db.list_schedules()?;
        *self.schedules.write().await = schedules;
        self.bump_version();
        self.events.publish(AppEvent::QueueCompleted);
        Ok(())
    }

    pub async fn delete_schedule(&self, id: &str) -> Result<()> {
        self.db.delete_schedule(id)?;
        let schedules = self.db.list_schedules()?;
        *self.schedules.write().await = schedules;
        self.bump_version();
        self.events.publish(AppEvent::QueueCompleted);
        Ok(())
    }

    pub async fn move_completed_file(&self, id: &str, target_dir: &Path) -> Result<PathBuf> {
        std::fs::create_dir_all(target_dir)?;
        let mut tasks = self.tasks.write().await;
        let task = tasks.get_mut(id).context("Task not found")?;
        if !task.file_path.exists() {
            anyhow::bail!("Source file no longer exists on disk");
        }
        let file_name = task
            .file_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("download.bin");
        let dest = resolve_safe_destination(
            target_dir,
            file_name,
            mdm_models::DuplicatePolicy::AutoRename,
        )
        .map_err(|e| anyhow::anyhow!(e.message))?;

        if std::fs::rename(&task.file_path, &dest).is_err() {
            std::fs::copy(&task.file_path, &dest)?;
            std::fs::remove_file(&task.file_path)?;
        }
        task.save_dir = target_dir.to_path_buf();
        task.file_path = dest.clone();
        task.file_missing = false;
        task.updated_at = Utc::now();
        self.db.upsert_task(task)?;
        self.bump_version();
        self.events.publish(AppEvent::TaskUpdated(id.to_string()));
        Ok(dest)
    }

    pub async fn open_file(&self, id: &str) -> Result<()> {
        let path = {
            let tasks = self.tasks.read().await;
            tasks
                .get(id)
                .map(|t| t.file_path.clone())
                .context("Task not found")?
        };
        if !path.exists() {
            anyhow::bail!("File does not exist at {}", path.display());
        }
        #[cfg(windows)]
        {
            std::process::Command::new("explorer.exe")
                .arg(&path)
                .spawn()?;
        }
        Ok(())
    }

    pub async fn open_containing_folder(&self, id: &str) -> Result<()> {
        let (file_path, save_dir) = {
            let tasks = self.tasks.read().await;
            let t = tasks.get(id).context("Task not found")?;
            (t.file_path.clone(), t.save_dir.clone())
        };
        #[cfg(windows)]
        {
            if file_path.exists() {
                std::process::Command::new("explorer.exe")
                    .arg(format!("/select,{}", file_path.display()))
                    .spawn()?;
            } else {
                std::process::Command::new("explorer.exe")
                    .arg(&save_dir)
                    .spawn()?;
            }
        }
        Ok(())
    }

    pub async fn queue_set_state(&self, kind: QueueKind, state: QueueRunState) {
        self.queue.lock().await.set_queue_state(kind, state);
        self.bump_version();
        if state == QueueRunState::Running {
            self.dispatch_queue().await;
        } else if state == QueueRunState::Paused || state == QueueRunState::Stopped {
            let ids: Vec<DownloadId> = self
                .tasks
                .read()
                .await
                .values()
                .filter(|t| QueueKind::from_engine(t.engine) == kind && t.status.can_pause())
                .map(|t| t.id.clone())
                .collect();
            for id in ids {
                let _ = self.pause_task(&id).await;
            }
        }
    }

    pub async fn queue_move_up(&self, task_id: &str) {
        self.queue.lock().await.move_up(task_id);
        self.bump_version();
    }

    pub async fn queue_move_down(&self, task_id: &str) {
        self.queue.lock().await.move_down(task_id);
        self.bump_version();
    }

    pub async fn update_queue_config(&self, cfg: QueueConfig) {
        let mut q = self.queue.lock().await;
        q.config = cfg;
        q.save_config();
        drop(q);
        self.bump_version();
        self.dispatch_queue().await;
    }

    pub async fn update_settings(&self, new_settings: AppSettings) -> Result<()> {
        self.db.save_settings(&new_settings)?;
        self.global_dl_limiter
            .set_limit(new_settings.network.global_download_limit_bps);

        let allow_local = self.is_local_allowed_in_tests().await;
        self.http_engine
            .update_config(build_http_config(&new_settings, allow_local))
            .await;
        self.ytdlp_engine
            .update_config(build_ytdlp_config(&new_settings))
            .await;
        self.aria2_engine
            .update_config(build_aria2_config(&new_settings))
            .await;

        {
            let mut q = self.queue.lock().await;
            q.config.max_simultaneous_general = new_settings.downloads.max_simultaneous_downloads;
            q.config.max_simultaneous_video = new_settings.downloads.max_simultaneous_video;
            q.config.max_simultaneous_torrent = new_settings.downloads.max_simultaneous_torrent;
            q.config.max_concurrent_connections = new_settings.downloads.max_concurrent_connections;
            q.save_config();
        }

        *self.clipboard_settings.write().await = new_settings.clipboard.clone();
        let start_win = new_settings.general.start_with_windows;
        *self.settings.write().await = new_settings;
        self.bump_version();
        let _ = apply_windows_startup(start_win);
        Ok(())
    }

    pub async fn reset_settings(&self) -> Result<()> {
        let data_dir = self.settings.read().await.advanced.data_dir.clone();
        let defaults = AppSettings::default_with_dirs(self.default_downloads_dir.clone(), data_dir);
        self.update_settings(defaults).await
    }

    pub async fn refresh_engines(&self, check_remote: bool) -> Vec<EngineBinaryInfo> {
        let eng_settings = self.settings.read().await.engines.clone();
        let mut infos = check_all_components(&eng_settings, &self.managed_engines_dir).await;

        if check_remote {
            let _ = check_latest_releases_with_base(&mut infos, None, false).await;
        } else {
            let prev = self.engines_info.read().await;
            for info in &mut infos {
                if let Some(old) = prev.iter().find(|p| p.kind == info.kind)
                    && let Some(ref latest) = old.latest_version
                {
                    info.latest_version = Some(latest.clone());
                    info.update_available = info
                        .version
                        .as_deref()
                        .is_some_and(|cur| cur != latest.as_str());
                }
            }
        }

        if let Ok(ops) = self.component_ops.read() {
            for info in &mut infos {
                if let Some(&(op, prog)) = ops.get(&info.kind) {
                    info.active_op = Some(op);
                    info.op_progress = prog;
                }
            }
        }

        for info in &infos {
            let _ = self.db.upsert_engine_info(info);
        }

        // Persist discovered paths if unset or if previous path no longer exists.
        {
            let mut settings = self.settings.write().await;
            let mut changed = false;
            if check_remote {
                settings.engines.last_update_check_utc = Some(Utc::now().to_rfc3339());
                changed = true;
            }
            for info in &infos {
                let slot = match info.kind {
                    ManagedEngineKind::YtDlp => &mut settings.engines.ytdlp_path,
                    ManagedEngineKind::Aria2 => &mut settings.engines.aria2_path,
                    ManagedEngineKind::Ffmpeg => &mut settings.engines.ffmpeg_path,
                    ManagedEngineKind::Deno => &mut settings.engines.deno_path,
                };
                let stale = slot.as_ref().is_some_and(|p| !p.exists());
                if (slot.is_none() || stale) && info.path.is_some() {
                    *slot = info.path.clone();
                    changed = true;
                } else if stale && info.path.is_none() {
                    *slot = None;
                    changed = true;
                }
            }
            if changed {
                let _ = self.db.save_settings(&settings);
                self.ytdlp_engine
                    .update_config(build_ytdlp_config(&settings))
                    .await;
                self.aria2_engine
                    .update_config(build_aria2_config(&settings))
                    .await;
            }
        }

        *self.engines_info.write().await = infos.clone();
        self.bump_version();
        self.events
            .publish(AppEvent::EngineHealthUpdated(infos.clone()));
        infos
    }

    async fn ensure_component_idle(&self, kind: ManagedEngineKind) -> Result<()> {
        let busy = {
            let tasks = self.tasks.read().await;
            tasks.values().any(|t| {
                t.status.is_active()
                    && match kind {
                        ManagedEngineKind::YtDlp
                        | ManagedEngineKind::Ffmpeg
                        | ManagedEngineKind::Deno => t.engine == DownloadEngineKind::Video,
                        ManagedEngineKind::Aria2 => t.engine == DownloadEngineKind::Torrent,
                    }
            })
        };
        if busy {
            anyhow::bail!(
                "Cannot modify {} while active downloads are using it. Pause or complete those tasks first.",
                kind.label()
            );
        }

        // Release idle aria2c.exe process lock before modifying/removing its binary on Windows.
        if kind == ManagedEngineKind::Aria2 && self.aria2_engine.is_daemon_running().await {
            self.aria2_engine.shutdown().await;
        }
        Ok(())
    }

    fn set_component_op_state(
        &self,
        kind: ManagedEngineKind,
        op: Option<(ComponentOp, Option<f32>)>,
    ) {
        if let Ok(mut guard) = self.component_ops.write() {
            match op {
                Some(pair) => {
                    guard.insert(kind, pair);
                }
                None => {
                    guard.remove(&kind);
                }
            }
        }
    }

    fn make_component_progress_cb(
        &self,
        kind: ManagedEngineKind,
        op: ComponentOp,
    ) -> ProgressCallback {
        let ops_map = self.component_ops.clone();
        let events = self.events.clone();
        Arc::new(move |progress, message| {
            if let Ok(mut guard) = ops_map.write() {
                guard.insert(kind, (op, progress));
            }
            events.publish(AppEvent::ComponentOperationProgress {
                kind,
                op,
                progress,
                message,
            });
        })
    }

    async fn apply_resolved_component_path(
        &self,
        kind: ManagedEngineKind,
        new_path: Option<PathBuf>,
    ) -> Result<()> {
        let mut settings = self.settings.write().await;
        let slot = match kind {
            ManagedEngineKind::YtDlp => &mut settings.engines.ytdlp_path,
            ManagedEngineKind::Aria2 => &mut settings.engines.aria2_path,
            ManagedEngineKind::Ffmpeg => &mut settings.engines.ffmpeg_path,
            ManagedEngineKind::Deno => &mut settings.engines.deno_path,
        };
        *slot = new_path;
        self.db.save_settings(&settings)?;
        match kind {
            ManagedEngineKind::YtDlp | ManagedEngineKind::Ffmpeg | ManagedEngineKind::Deno => {
                self.ytdlp_engine
                    .update_config(build_ytdlp_config(&settings))
                    .await;
            }
            ManagedEngineKind::Aria2 => {
                self.aria2_engine
                    .update_config(build_aria2_config(&settings))
                    .await;
            }
        }
        self.bump_version();
        Ok(())
    }

    pub async fn install_or_update_component(
        &self,
        kind: ManagedEngineKind,
    ) -> Result<EngineBinaryInfo> {
        self.ensure_component_idle(kind).await?;
        let op = ComponentOp::Installing;
        self.set_component_op_state(kind, Some((op, Some(0.0))));
        let cb = self.make_component_progress_cb(kind, op);

        let res =
            components::install_or_update_component(kind, &self.managed_engines_dir, Some(cb))
                .await;
        self.set_component_op_state(kind, None);

        let info = res?;
        self.apply_resolved_component_path(kind, info.path.clone())
            .await?;
        self.refresh_engines(false).await;
        Ok(info)
    }

    pub async fn repair_component(&self, kind: ManagedEngineKind) -> Result<EngineBinaryInfo> {
        self.ensure_component_idle(kind).await?;
        let op = ComponentOp::Repairing;
        self.set_component_op_state(kind, Some((op, Some(0.0))));
        let cb = self.make_component_progress_cb(kind, op);

        let res = components::repair_component(kind, &self.managed_engines_dir, Some(cb)).await;
        self.set_component_op_state(kind, None);

        let info = res?;
        self.apply_resolved_component_path(kind, info.path.clone())
            .await?;
        self.refresh_engines(false).await;
        Ok(info)
    }

    pub async fn rollback_component(&self, kind: ManagedEngineKind) -> Result<EngineBinaryInfo> {
        self.ensure_component_idle(kind).await?;
        self.set_component_op_state(kind, Some((ComponentOp::RollingBack, None)));
        let res = components::rollback_managed_component(kind, &self.managed_engines_dir).await;
        self.set_component_op_state(kind, None);

        let info = res?;
        self.apply_resolved_component_path(kind, info.path.clone())
            .await?;
        self.refresh_engines(false).await;
        Ok(info)
    }

    pub async fn uninstall_component(&self, kind: ManagedEngineKind) -> Result<()> {
        self.ensure_component_idle(kind).await?;
        self.set_component_op_state(kind, Some((ComponentOp::Uninstalling, None)));
        let res = components::uninstall_managed_component(kind, &self.managed_engines_dir).await;
        self.set_component_op_state(kind, None);
        res?;

        self.apply_resolved_component_path(kind, None).await?;
        self.refresh_engines(false).await;
        Ok(())
    }

    pub async fn set_component_override(
        &self,
        kind: ManagedEngineKind,
        path: Option<PathBuf>,
    ) -> Result<()> {
        self.apply_resolved_component_path(kind, path).await?;
        self.refresh_engines(false).await;
        Ok(())
    }

    pub async fn install_all_missing_components(
        &self,
    ) -> Vec<(ManagedEngineKind, Result<EngineBinaryInfo>)> {
        let missing: Vec<ManagedEngineKind> = {
            let engs = self.engines_info.read().await;
            if engs.is_empty() {
                ManagedEngineKind::all().to_vec()
            } else {
                engs.iter()
                    .filter(|e| !e.healthy || !e.secondary_binaries_ok)
                    .map(|e| e.kind)
                    .collect()
            }
        };
        let mut results = Vec::new();
        for kind in missing {
            let res = self.install_or_update_component(kind).await;
            results.push((kind, res));
        }
        results
    }

    pub async fn install_or_update_engine(&self, kind: ManagedEngineKind) -> Result<PathBuf> {
        let info = self.install_or_update_component(kind).await?;
        info.path
            .ok_or_else(|| anyhow::anyhow!("{} installed without resolved path", kind.label()))
    }

    pub async fn rollback_engine(&self, kind: ManagedEngineKind) -> Result<PathBuf> {
        let info = self.rollback_component(kind).await?;
        info.path
            .ok_or_else(|| anyhow::anyhow!("{} rolled back without resolved path", kind.label()))
    }

    pub fn query_history(
        &self,
        search: &str,
        engine_filter: Option<DownloadEngineKind>,
        limit: usize,
        offset: usize,
    ) -> Result<(Vec<HistoryRecord>, usize)> {
        self.db.query_history(search, engine_filter, limit, offset)
    }

    pub fn clear_history(&self) -> Result<()> {
        self.db.clear_history()
    }

    pub fn clear_failed_and_cancelled_history(&self) -> Result<usize> {
        self.db.clear_failed_and_cancelled_history()
    }

    pub fn delete_history_record(&self, id: i64) -> Result<bool> {
        self.db.delete_history_record(id)
    }

    pub fn list_task_events(&self, task_id: &str) -> Vec<TaskEventRecord> {
        self.db
            .list_events_for_task(task_id, 50)
            .unwrap_or_default()
    }

    pub fn backup_database(&self, dest: &Path) -> Result<()> {
        self.db.backup_to(dest)
    }

    pub async fn restore_database(&self, src: &Path) -> Result<()> {
        self.pause_all().await;
        self.db.restore_from(src)?;
        let _ = self.db.recover_interrupted_tasks();

        let data_dir = self.settings.read().await.advanced.data_dir.clone();
        let reloaded_settings = self
            .db
            .load_settings(self.default_downloads_dir.clone(), data_dir)?;
        let mut reloaded_tasks = self.db.list_all_tasks()?;

        let mut task_map = HashMap::new();
        let mut seg_map = HashMap::new();
        let mut url_set = HashSet::new();
        for task in &mut reloaded_tasks {
            if task.status == DownloadState::Completed && !task.file_path.exists() {
                task.file_missing = true;
            }
            url_set.insert(task.url.clone());
            let segs = self.db.list_segments(&task.id).unwrap_or_default();
            if !segs.is_empty() {
                seg_map.insert(task.id.clone(), segs);
            }
            task_map.insert(task.id.clone(), task.clone());
        }

        *self.tasks.write().await = task_map;
        *self.segments.write().await = seg_map;
        *self.known_urls.write().await = url_set;
        *self.queue.lock().await = QueueManager::load(self.db.clone());
        self.update_settings(reloaded_settings).await?;
        self.refresh_engines(false).await;
        self.events.publish(AppEvent::QueueCompleted);
        Ok(())
    }

    pub async fn export_settings_and_history_json(&self, dest: &Path) -> Result<()> {
        let settings = self.settings.read().await.clone();
        let bundle = self.db.export_backup_bundle(&settings)?;
        let json = serde_json::to_string_pretty(&bundle)?;
        std::fs::write(dest, json)?;
        Ok(())
    }

    pub async fn export_diagnostics(&self, dest: &Path) -> Result<()> {
        let integrity = self.db.integrity_check().unwrap_or_else(|e| e.to_string());
        let engines = self.engines_info.read().await;
        let engine_summary = engines
            .iter()
            .map(|e| {
                format!(
                    "{}: installed={}, healthy={}, version={:?}, path={:?}, error={:?}",
                    e.kind.label(),
                    e.installed,
                    e.healthy,
                    e.version,
                    e.path,
                    e.error
                )
            })
            .collect::<Vec<_>>()
            .join("\n");

        if let Some(ref buf) = self.log_buffer {
            export_redacted_diagnostics(dest, buf, &integrity, &engine_summary)?;
        } else {
            let empty = LogBuffer::new(&std::env::temp_dir().join("mdm-logs"))?;
            export_redacted_diagnostics(dest, &empty, &integrity, &engine_summary)?;
        }
        Ok(())
    }

    pub async fn arm_auto_exit_after_finish(&self, armed: bool) {
        *self.auto_exit_armed.lock().await = armed;
        self.bump_version();
        if !armed {
            *self.auto_exit_countdown.lock().await = None;
            self.events.publish(AppEvent::AutoExitCountdown(None));
        }
    }

    pub async fn shutdown(&self) {
        self.cancel_bg.cancel();
        self.pause_all().await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        self.aria2_engine.shutdown().await;
        let tasks: Vec<DownloadTask> = self.tasks.read().await.values().cloned().collect();
        let _ = self.db.batch_upsert_tasks(&tasks);
    }

    async fn dispatch_queue(&self) {
        let next_ids = {
            let tasks = self.tasks.read().await;
            let q = self.queue.lock().await;
            q.pick_tasks_to_start(&tasks)
        };
        for id in next_ids {
            let _ = self.start_task(&id).await;
        }
    }

    fn resolve_category_dir(&self, settings: &AppSettings, category: FileCategory) -> PathBuf {
        settings
            .categories
            .iter()
            .find(|c| c.category == category)
            .map(|c| c.directory.clone())
            .unwrap_or_else(|| settings.general.default_download_dir.clone())
    }

    async fn is_local_allowed_in_tests(&self) -> bool {
        self.allow_local_http_targets
    }

    fn spawn_engine_update_loop(self: &Arc<Self>, mut rx: mpsc::UnboundedReceiver<EngineUpdate>) {
        let mgr = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut last_batch_persist = Instant::now();
            while let Some(update) = rx.recv().await {
                let Some(mgr) = mgr.upgrade() else {
                    break;
                };
                mgr.handle_engine_update(update).await;

                if last_batch_persist.elapsed() >= Duration::from_secs(2) {
                    let active_tasks: Vec<DownloadTask> = mgr
                        .tasks
                        .read()
                        .await
                        .values()
                        .filter(|t| t.status.is_active())
                        .cloned()
                        .collect();
                    if !active_tasks.is_empty() {
                        let db = mgr.db.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            db.batch_upsert_tasks(&active_tasks)
                        })
                        .await;
                    }
                    last_batch_persist = Instant::now();
                }
            }
        });
    }

    async fn handle_engine_update(self: &Arc<Self>, update: EngineUpdate) {
        let notify_enabled = self.settings.read().await.general.notifications_enabled;

        match update {
            EngineUpdate::StateChanged { task_id, state } => {
                let mut tasks = self.tasks.write().await;
                if let Some(t) = tasks.get_mut(&task_id) {
                    if matches!(
                        t.status,
                        DownloadState::Completed | DownloadState::Cancelled
                    ) {
                        return;
                    }
                    t.status = state;
                    if !state.is_active() {
                        t.speed_bps = 0;
                        t.upload_speed_bps = 0;
                    }
                    t.updated_at = Utc::now();
                    let _ = self.db.upsert_task(t);
                }
                self.bump_version();
                self.events.publish(AppEvent::TaskUpdated(task_id));
            }
            EngineUpdate::Progress {
                task_id,
                downloaded_size,
                total_size,
                speed_bps,
                upload_speed_bps,
                uploaded_size,
                eta_seconds,
                connections,
            } => {
                let mut tasks = self.tasks.write().await;
                if let Some(t) = tasks.get_mut(&task_id) {
                    if matches!(
                        t.status,
                        DownloadState::Completed | DownloadState::Cancelled
                    ) {
                        return;
                    }
                    t.downloaded_size = downloaded_size;
                    if let Some(tot) = total_size {
                        t.total_size = Some(tot);
                    }
                    t.speed_bps = speed_bps;
                    t.upload_speed_bps = upload_speed_bps;
                    t.uploaded_size = uploaded_size;
                    t.eta_seconds = eta_seconds;
                    t.connections = connections.max(1);
                    if let Some(started) = t.started_at {
                        let secs = (Utc::now() - started).num_seconds().max(1) as u64;
                        t.average_speed_bps = downloaded_size / secs;
                    }
                    t.updated_at = Utc::now();
                }
                self.bump_version();
                self.events.publish(AppEvent::TaskUpdated(task_id));
            }
            EngineUpdate::SegmentsUpdated { task_id, segments } => {
                self.segments.write().await.insert(task_id, segments);
                self.bump_version();
            }
            EngineUpdate::MetadataUpdated {
                task_id,
                name,
                file_path,
                metadata,
            } => {
                let mut tasks = self.tasks.write().await;
                if let Some(t) = tasks.get_mut(&task_id) {
                    if matches!(
                        t.status,
                        DownloadState::Completed | DownloadState::Cancelled
                    ) {
                        return;
                    }
                    if let Some(n) = name
                        && !n.is_empty()
                    {
                        t.name = n;
                    }
                    if let Some(fp) = file_path {
                        t.file_path = fp;
                    }
                    t.metadata = *metadata;
                    t.updated_at = Utc::now();
                    let _ = self.db.upsert_task(t);
                }
                self.bump_version();
                self.events.publish(AppEvent::TaskUpdated(task_id));
            }
            EngineUpdate::Completed {
                task_id,
                final_path,
                total_size,
                checksum_verified,
            } => {
                let (name, is_torrent, should_extract, final_for_extract) = {
                    let mut tasks = self.tasks.write().await;
                    let Some(t) = tasks.get_mut(&task_id) else {
                        return;
                    };
                    t.status = DownloadState::Completed;
                    t.file_path = final_path.clone();
                    t.total_size = Some(total_size);
                    t.downloaded_size = total_size;
                    t.speed_bps = 0;
                    t.upload_speed_bps = 0;
                    t.eta_seconds = Some(0);
                    t.checksum_verified = checksum_verified;
                    t.file_missing = false;
                    t.completed_at = Some(Utc::now());
                    t.updated_at = Utc::now();
                    if let Err(err) = self.db.upsert_task(t) {
                        tracing::warn!(task_id = %task_id, "Failed to persist completion: {err}");
                    }
                    if let Err(err) = self.db.insert_history_from_task(t) {
                        tracing::warn!(task_id = %task_id, "Failed to insert history: {err}");
                    }
                    let _ = self
                        .db
                        .append_event(&task_id, "completed", "Download completed");
                    let extract = matches!(
                        &t.metadata,
                        EngineMetadata::Http(hm) if hm.auto_extract_archive
                    ) && final_path
                        .extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
                    (
                        t.name.clone(),
                        t.engine == DownloadEngineKind::Torrent,
                        extract,
                        final_path,
                    )
                };

                if should_extract {
                    let db_ext = self.db.clone();
                    let ev_ext = self.events.clone();
                    let tid = task_id.clone();
                    let tname = name.clone();
                    tokio::spawn(async move {
                        let out_dir = final_for_extract.with_extension("");
                        let zip_p = final_for_extract.clone();
                        let dir_p = out_dir.clone();
                        let res = tokio::task::spawn_blocking(move || {
                            mdm_engines::components::verify::extract_zip_safely(
                                &zip_p,
                                &dir_p,
                                mdm_engines::components::verify::MAX_ARCHIVE_UNCOMPRESSED_BYTES,
                            )
                        })
                        .await;
                        match res {
                            Ok(Ok(files)) => {
                                let msg = format!(
                                    "Auto-extracted {} file(s) to {}",
                                    files.len(),
                                    out_dir.display()
                                );
                                let _ = db_ext.append_event(&tid, "extracted", &msg);
                                send_notification(
                                    &ev_ext,
                                    notify_enabled,
                                    "Archive Extracted",
                                    format!("{tname}: {msg}"),
                                    false,
                                );
                            }
                            Ok(Err(e)) => {
                                let msg = format!("Auto-extract failed: {e}");
                                let _ = db_ext.append_event(&tid, "extract_failed", &msg);
                                send_notification(
                                    &ev_ext,
                                    notify_enabled,
                                    "Extract Failed",
                                    format!("{tname}: {e}"),
                                    true,
                                );
                            }
                            Err(e) => {
                                let _ = db_ext.append_event(&tid, "extract_failed", &e.to_string());
                            }
                        }
                    });
                }

                self.queue.lock().await.remove(&task_id);
                let title = if is_torrent {
                    "Torrent Completed"
                } else {
                    "Download Completed"
                };
                send_notification(&self.events, notify_enabled, title, &name, false);
                self.bump_version();
                self.events
                    .publish(AppEvent::TaskCompleted { task_id, name });
                self.dispatch_queue().await;
                self.check_queue_completion_and_auto_exit().await;
            }
            EngineUpdate::Failed { task_id, error } => {
                let should_auto_retry = {
                    let mut tasks = self.tasks.write().await;
                    let settings = self.settings.read().await;
                    let Some(t) = tasks.get_mut(&task_id) else {
                        return;
                    };
                    if settings.downloads.auto_retry
                        && error.retryable
                        && t.retry_count < t.max_retries
                    {
                        t.retry_count += 1;
                        t.error = Some(error.clone());
                        t.status = DownloadState::Queued;
                        t.speed_bps = 0;
                        t.updated_at = Utc::now();
                        let _ = self.db.upsert_task(t);
                        let _ = self.db.append_event(
                            &task_id,
                            "retry_scheduled",
                            &format!("Auto-retry #{} after: {}", t.retry_count, error.message),
                        );
                        true
                    } else {
                        t.status = DownloadState::Failed;
                        t.error = Some(error.clone());
                        t.speed_bps = 0;
                        t.upload_speed_bps = 0;
                        t.updated_at = Utc::now();
                        let _ = self.db.upsert_task(t);
                        let _ = self.db.insert_history_from_task(t);
                        let _ = self.db.append_event(&task_id, "failed", &error.message);
                        false
                    }
                };

                if should_auto_retry {
                    let delay = self.settings.read().await.downloads.retry_delay_secs.max(1);
                    let id_clone = task_id.clone();
                    let weak_mgr = Arc::downgrade(self);
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(delay)).await;
                        if let Some(mgr) = weak_mgr.upgrade() {
                            let _ = mgr.start_queued_retry(&id_clone).await;
                        }
                    });
                } else {
                    let name = self
                        .tasks
                        .read()
                        .await
                        .get(&task_id)
                        .map(|t| t.name.clone())
                        .unwrap_or_else(|| task_id.clone());
                    self.queue.lock().await.remove(&task_id);
                    send_notification(
                        &self.events,
                        notify_enabled,
                        "Download Failed",
                        format!("{name}: {}", error.message),
                        true,
                    );
                    self.events.publish(AppEvent::TaskFailed {
                        task_id,
                        name,
                        message: error.message,
                    });
                    self.dispatch_queue().await;
                }
            }
            EngineUpdate::Cancelled { task_id } => {
                {
                    let mut tasks = self.tasks.write().await;
                    if let Some(t) = tasks.get_mut(&task_id) {
                        t.status = DownloadState::Cancelled;
                        t.speed_bps = 0;
                        t.upload_speed_bps = 0;
                        t.updated_at = Utc::now();
                        let _ = self.db.upsert_task(t);
                    }
                }
                self.queue.lock().await.remove(&task_id);
                self.bump_version();
                self.events.publish(AppEvent::TaskUpdated(task_id));
                self.dispatch_queue().await;
            }
            EngineUpdate::LogEvent {
                task_id,
                event_type,
                message,
            } => {
                let _ = self.db.append_event(&task_id, &event_type, &message);
            }
        }
    }

    async fn check_queue_completion_and_auto_exit(&self) {
        let (any_active_or_queued, any_failed) = {
            let tasks = self.tasks.read().await;
            let active_or_q = tasks.values().any(|t| {
                t.status.is_active()
                    || matches!(t.status, DownloadState::Queued | DownloadState::Pending)
            });
            let failed = tasks.values().any(|t| t.status == DownloadState::Failed);
            (active_or_q, failed)
        };

        if !any_active_or_queued {
            let notify_enabled = self.settings.read().await.general.notifications_enabled;
            if !any_failed {
                send_notification(
                    &self.events,
                    notify_enabled,
                    "Queue Completed",
                    "All queued downloads have finished.",
                    false,
                );
            }
            self.events.publish(AppEvent::QueueCompleted);

            if *self.auto_exit_armed.lock().await {
                let delay = self
                    .settings
                    .read()
                    .await
                    .advanced
                    .shutdown_delay_secs
                    .clamp(3, 120);
                *self.auto_exit_countdown.lock().await = Some(delay);
                self.events
                    .publish(AppEvent::AutoExitCountdown(Some(delay)));
            }
        }
    }

    fn spawn_background_ticker(self: &Arc<Self>) {
        let mgr = Arc::downgrade(self);
        let cancel = self.cancel_bg.clone();

        tokio::spawn(async move {
            let mut networks = Networks::new_with_refreshed_list();
            let mut tick_idx: u64 = 0;

            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = tokio::time::sleep(Duration::from_millis(500)) => {}
                }
                let Some(mgr) = mgr.upgrade() else {
                    break;
                };
                tick_idx += 1;

                // 1. Sample download/upload speed for real-time Dashboard graph.
                let (dl_bps, ul_bps) = {
                    let tasks = mgr.tasks.read().await;
                    let mut dl = 0_u64;
                    let mut ul = 0_u64;
                    for t in tasks.values() {
                        if t.status.is_active() {
                            dl = dl.saturating_add(t.speed_bps);
                            ul = ul.saturating_add(t.upload_speed_bps);
                        }
                    }
                    (dl, ul)
                };

                {
                    let mut peaks = mgr.session_peaks.lock().await;
                    peaks.0 = peaks.0.max(dl_bps);
                    peaks.1 = peaks.1.max(ul_bps);
                }

                {
                    let mut hist = mgr.speed_history.lock().await;
                    if hist.len() >= 600 {
                        hist.pop_front();
                    }
                    hist.push_back(SpeedSample {
                        timestamp_secs: mgr.started_at.elapsed().as_secs_f64(),
                        download_bps: dl_bps,
                        upload_bps: ul_bps,
                    });
                }

                // 2. Check network interface availability every 2 seconds.
                if tick_idx.is_multiple_of(4) {
                    let has_iface = if let Ok(ref mut nets) = networks {
                        nets.refresh(true);
                        nets.iter().any(|(name, data)| {
                            !name
                                .to_string_lossy()
                                .to_ascii_lowercase()
                                .contains("loopback")
                                && (data.total_received() > 0 || data.total_transmitted() > 0)
                        })
                    } else {
                        true
                    };
                    *mgr.network_online.write().await = has_iface || dl_bps > 0;
                }

                // 3. Tick auto-exit countdown once per second if armed & counting down.
                if tick_idx.is_multiple_of(2) {
                    let trigger_exit = {
                        let mut cd = mgr.auto_exit_countdown.lock().await;
                        if let Some(sec) = *cd {
                            if sec <= 1 {
                                *cd = None;
                                *mgr.auto_exit_armed.lock().await = false;
                                true
                            } else {
                                *cd = Some(sec - 1);
                                mgr.events
                                    .publish(AppEvent::AutoExitCountdown(Some(sec - 1)));
                                false
                            }
                        } else {
                            false
                        }
                    };

                    if trigger_exit {
                        mgr.events.publish(AppEvent::AutoExitCountdown(None));
                        mgr.events.publish(AppEvent::AutoExitRequested);
                        mgr.shutdown().await;
                        tokio::time::sleep(Duration::from_millis(350)).await;
                        std::process::exit(0);
                    }
                }
                // 4. Evaluate scheduled download rules every 5 seconds.
                if tick_idx.is_multiple_of(10) {
                    mgr.run_scheduler_tick().await;
                }
            }
        });
    }

    async fn run_scheduler_tick(&self) {
        let now_utc = Utc::now();
        let now_local = chrono::Local::now();
        let mut list = self.schedules.write().await;
        if list.is_empty() {
            return;
        }
        let mut changed = false;
        let mut actions_to_run: Vec<(ScheduleAction, Option<QueueKind>, Option<DownloadId>)> =
            Vec::new();

        for rule in list.iter_mut() {
            if !rule.enabled {
                continue;
            }
            if let Some(until) = rule.active_until
                && now_utc >= until
            {
                rule.active_until = None;
                if rule.auto_pause_on_stop {
                    actions_to_run.push((
                        ScheduleAction::PauseQueue,
                        rule.queue_kind,
                        rule.target_task_id.clone(),
                    ));
                }
                changed = true;
            }
            if rule.next_run_at.is_none() {
                let next = crate::scheduler::compute_next_run(rule, now_local);
                if next != rule.next_run_at {
                    rule.next_run_at = next;
                    changed = true;
                }
            }
            if let Some(next_at) = rule.next_run_at
                && now_utc >= next_at
            {
                actions_to_run.push((rule.action, rule.queue_kind, rule.target_task_id.clone()));
                rule.last_run_at = Some(now_utc);
                rule.active_until = crate::scheduler::compute_active_until(rule, now_local);
                if rule.repeat == ScheduleRepeat::Once {
                    rule.enabled = false;
                    rule.next_run_at = None;
                } else {
                    rule.next_run_at = crate::scheduler::compute_next_run(
                        rule,
                        now_local + chrono::Duration::seconds(1),
                    );
                }
                changed = true;
            }
        }
        if changed {
            for rule in list.iter() {
                let _ = self.db.upsert_schedule(rule);
            }
            self.bump_version();
        }
        drop(list);

        for (act, qk, tid) in actions_to_run {
            let kind = qk.unwrap_or(QueueKind::General);
            match act {
                ScheduleAction::StartQueue => {
                    self.queue_set_state(kind, QueueRunState::Running).await;
                }
                ScheduleAction::PauseQueue => {
                    self.queue_set_state(kind, QueueRunState::Paused).await;
                }
                ScheduleAction::StopQueue => {
                    self.queue_set_state(kind, QueueRunState::Stopped).await;
                }
                ScheduleAction::StartTask => {
                    if let Some(id) = tid {
                        let _ = self.start_task(&id).await;
                    }
                }
            }
        }
    }
}

fn build_http_config(settings: &AppSettings, allow_local_targets: bool) -> HttpEngineConfig {
    let proxy_pass = settings
        .network
        .proxy_password_protected
        .as_deref()
        .and_then(|p| mdm_database::credentials::unprotect_secret(p).ok());
    HttpEngineConfig {
        user_agent: settings.network.user_agent.clone(),
        proxy_url: if settings.network.proxy_enabled {
            Some(settings.network.proxy_url.clone())
        } else {
            None
        },
        proxy_username: if settings.network.proxy_enabled {
            Some(settings.network.proxy_username.clone())
        } else {
            None
        },
        proxy_password: proxy_pass,
        connect_timeout_secs: settings.network.connect_timeout_secs,
        read_timeout_secs: settings.network.read_timeout_secs,
        default_max_retries: settings.network.retry_count,
        verify_tls: settings.downloads.verify_tls,
        allow_ftp: settings.advanced.ftp_enabled,
        allow_local_targets,
    }
}

fn format_proxy_url_with_auth(settings: &AppSettings) -> Option<String> {
    if !settings.network.proxy_enabled || settings.network.proxy_url.trim().is_empty() {
        return None;
    }
    let raw = settings.network.proxy_url.trim();
    if let Ok(mut parsed) = url::Url::parse(raw) {
        if !settings.network.proxy_username.is_empty() && parsed.username().is_empty() {
            let _ = parsed.set_username(&settings.network.proxy_username);
            if let Some(ref enc) = settings.network.proxy_password_protected
                && let Ok(pass) = mdm_database::credentials::unprotect_secret(enc)
                && !pass.is_empty()
            {
                let _ = parsed.set_password(Some(&pass));
            }
        }
        return Some(parsed.to_string());
    }
    Some(raw.to_string())
}

fn build_ytdlp_config(settings: &AppSettings) -> YtDlpConfig {
    let extra_args = mdm_engines::ytdlp::split_shell_args(&settings.video.extra_ytdlp_args);
    YtDlpConfig {
        ytdlp_path: settings.engines.ytdlp_path.clone(),
        ffmpeg_path: settings.engines.ffmpeg_path.clone(),
        deno_path: settings.engines.deno_path.clone(),
        extra_args,
        global_download_limit_bps: settings.network.global_download_limit_bps,
        proxy_url: format_proxy_url_with_auth(settings),
    }
}

fn build_aria2_config(settings: &AppSettings) -> Aria2Config {
    let proxy_pass = if settings.network.proxy_enabled {
        settings
            .network
            .proxy_password_protected
            .as_deref()
            .and_then(|p| mdm_database::credentials::unprotect_secret(p).ok())
    } else {
        None
    };
    Aria2Config {
        aria2_path: settings.engines.aria2_path.clone(),
        rpc_port: settings.torrent.rpc_port,
        enable_dht: settings.torrent.enable_dht,
        enable_pex: settings.torrent.enable_pex,
        max_peers: settings.torrent.max_peers_per_torrent,
        global_download_limit_bps: settings
            .torrent
            .global_download_limit_bps
            .or(settings.network.global_download_limit_bps),
        global_upload_limit_bps: settings
            .torrent
            .global_upload_limit_bps
            .or(settings.network.global_upload_limit_bps),
        seed_after_completion: settings.torrent.seed_after_completion,
        default_seed_ratio: settings.torrent.default_seed_ratio,
        proxy_url: if settings.network.proxy_enabled
            && !settings.network.proxy_url.trim().is_empty()
        {
            Some(settings.network.proxy_url.trim().to_string())
        } else {
            None
        },
        proxy_username: if settings.network.proxy_enabled
            && !settings.network.proxy_username.is_empty()
        {
            Some(settings.network.proxy_username.clone())
        } else {
            None
        },
        proxy_password: proxy_pass,
    }
}

fn apply_windows_startup(enabled: bool) -> Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;

        let exe = std::env::current_exe()?;
        let val = format!("\"{}\" --minimized", exe.display());
        if enabled {
            let _ = std::process::Command::new("reg")
                .creation_flags(CREATE_NO_WINDOW)
                .args([
                    "add",
                    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                    "/v",
                    "MaskDownloadManager",
                    "/t",
                    "REG_SZ",
                    "/d",
                    &val,
                    "/f",
                ])
                .output();
        } else {
            let _ = std::process::Command::new("reg")
                .creation_flags(CREATE_NO_WINDOW)
                .args([
                    "delete",
                    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                    "/v",
                    "MaskDownloadManager",
                    "/f",
                ])
                .output();
        }
    }
    #[cfg(not(windows))]
    let _ = enabled;
    Ok(())
}
