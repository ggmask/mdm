use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{Color32, CornerRadius, Frame, Margin, RichText, Stroke, vec2};
use mdm_core::{DownloadManager, ManagerSnapshot};
use mdm_models::{
    AccentColor, AppEvent, ClipboardCandidate, DownloadEngineKind, ErrorCategory,
    ManagedEngineKind, NewHttpDownloadRequest, NewTorrentDownloadRequest, NewVideoDownloadRequest,
    Priority, QueueKind, ThemeMode, TorrentPreview, VideoAnalysis,
};
use muda::{Menu, MenuEvent, MenuId, MenuItem};
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use tray_icon::{MouseButton, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::components::{
    UiCommand, format_speed, icon_action_button, icon_label_button, mini_speedometer,
    primary_icon_button, secondary_icon_button,
};
use crate::icons::{Icon, IconName};
use crate::pages::dashboard_page::{DashboardAction, render_dashboard_page};
use crate::pages::downloads_list::{ListFilterState, ListScope, render_downloads_list};
use crate::pages::queue_page::{QueuePageAction, render_queue_page};
use crate::pages::scheduler_page::{
    SchedulerPageAction, SchedulerPageState, render_scheduler_page,
};
use crate::pages::settings_page::{
    SettingsPageAction, SettingsPageState, SettingsSection, render_settings_page,
};
use crate::pages::tools_page::{ToolsPageAction, ToolsPageState, render_tools_page};
use crate::pages::torrents_page::{EngineTab, render_engine_downloads_page};
use crate::pages::{NavPage, PageRenderCtx};
use crate::theme::MdmPalette;
use crate::widgets::{
    AddHttpDialogState, AddHttpModalAction, AddUrlMode, DuplicateResolution,
    FirstLaunchModalAction, RefreshUrlAction, RefreshUrlDialogState, ToastItem, render_toasts,
    show_add_http_modal, show_clipboard_prompt_modal, show_duplicate_prompt_modal,
    show_first_launch_engine_modal, show_refresh_url_modal, task_details_panel,
};

enum AsyncResult {
    Snapshot(Box<ManagerSnapshot>),
    VideoAnalyzed {
        request_id: u64,
        result: Result<VideoAnalysis, mdm_models::StructuredError>,
    },
    TorrentInspected(Result<TorrentPreview, mdm_models::StructuredError>),
    DuplicateConflict(Box<NewHttpDownloadRequest>, String),
    Toast {
        title: String,
        body: String,
        is_error: bool,
    },
    SettingsSaved,
    DatabaseRestored,
    AppUpdateChecked(Result<mdm_core::AppUpdateInfo, String>),
    AppUpdateProgress {
        progress: f32,
        status: String,
    },
    AppUpdateDownloaded {
        result: Result<std::path::PathBuf, String>,
        is_installer: bool,
    },
    GrabFinished(Result<Vec<mdm_core::grabber::GrabbedItem>, String>),
    HfRepoLoaded(Result<mdm_core::huggingface::HfRepoDetails, String>),
    ZipPeekLoaded(Result<Vec<mdm_core::zip_peek::RemoteZipEntry>, String>),
}

struct TrayBundle {
    _tray: TrayIcon,
    open_id: MenuId,
    pause_all_id: MenuId,
    resume_all_id: MenuId,
    cancel_all_id: MenuId,
    exit_id: MenuId,
}

pub struct MdmApp {
    manager: Arc<DownloadManager>,
    rt: Handle,
    snapshot: ManagerSnapshot,
    snapshot_in_flight: bool,
    snapshot_dirty: bool,
    last_snapshot_req: Instant,
    async_tx: mpsc::UnboundedSender<AsyncResult>,
    async_rx: mpsc::UnboundedReceiver<AsyncResult>,
    event_rx: tokio::sync::broadcast::Receiver<AppEvent>,

    active_page: NavPage,
    brand_texture_light: Option<egui::TextureHandle>,
    brand_texture_dark: Option<egui::TextureHandle>,
    last_icon_dark: Option<bool>,
    list_filter: ListFilterState,
    direct_tab: EngineTab,
    video_tab: EngineTab,
    torrent_tab: EngineTab,
    queue_kind: QueueKind,
    scheduler_state: SchedulerPageState,
    tools_state: ToolsPageState,
    settings_state: SettingsPageState,

    selected_task_id: Option<String>,
    details_speed_input: String,
    torrent_selected_draft: Option<(String, BTreeSet<usize>)>,
    add_http_modal: AddHttpDialogState,
    refresh_url_modal: RefreshUrlDialogState,
    duplicate_prompt: Option<(NewHttpDownloadRequest, String)>,
    clipboard_candidate: Option<ClipboardCandidate>,
    first_launch_modal_open: bool,
    checked_first_launch: bool,

    toasts: Vec<ToastItem>,
    confirm_exit_open: bool,
    force_exit: bool,
    shutdown_started: bool,
    window_hidden: bool,
    tray: Option<TrayBundle>,
    cached_events: Arc<Mutex<(String, u64, Vec<mdm_models::TaskEventRecord>)>>,
    last_palette_key: Option<(ThemeMode, AccentColor, bool, bool)>,
    cached_palette: Option<MdmPalette>,
    speed_sampler: SpeedMeterSampler,
    app_update_cancel: Option<mdm_core::AppUpdateCancelHandle>,
}

/// Averages incoming speed samples and commits a displayed reading once per second
/// so the speedometer needle, status bar, and dashboard cards stay calm and readable.
struct SpeedMeterSampler {
    display_dl_bps: u64,
    display_ul_bps: u64,
    dl_sum: u128,
    ul_sum: u128,
    samples: u64,
    last_commit: Instant,
}

impl SpeedMeterSampler {
    fn new(now: Instant) -> Self {
        Self {
            display_dl_bps: 0,
            display_ul_bps: 0,
            dl_sum: 0,
            ul_sum: 0,
            samples: 0,
            last_commit: now,
        }
    }

    fn ingest(
        &mut self,
        raw_dl_bps: u64,
        raw_ul_bps: u64,
        active_count: usize,
        now: Instant,
    ) -> (u64, u64) {
        if active_count == 0 {
            self.display_dl_bps = 0;
            self.display_ul_bps = 0;
            self.dl_sum = 0;
            self.ul_sum = 0;
            self.samples = 0;
            self.last_commit = now;
            return (0, 0);
        }

        // Show the first non-zero reading right away instead of sitting at 0 for a full second.
        if self.display_dl_bps == 0
            && self.display_ul_bps == 0
            && (raw_dl_bps > 0 || raw_ul_bps > 0)
            && self.samples == 0
        {
            self.display_dl_bps = raw_dl_bps;
            self.display_ul_bps = raw_ul_bps;
            self.last_commit = now;
            return (self.display_dl_bps, self.display_ul_bps);
        }

        self.dl_sum = self.dl_sum.saturating_add(u128::from(raw_dl_bps));
        self.ul_sum = self.ul_sum.saturating_add(u128::from(raw_ul_bps));
        self.samples = self.samples.saturating_add(1);

        if now.duration_since(self.last_commit) >= Duration::from_secs(1) {
            self.display_dl_bps = (self.dl_sum / u128::from(self.samples)) as u64;
            self.display_ul_bps = (self.ul_sum / u128::from(self.samples)) as u64;
            self.dl_sum = 0;
            self.ul_sum = 0;
            self.samples = 0;
            self.last_commit = now;
        }

        (self.display_dl_bps, self.display_ul_bps)
    }
}

impl MdmApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        manager: Arc<DownloadManager>,
        rt: Handle,
        initial_snapshot: ManagerSnapshot,
        start_minimized: bool,
    ) -> Self {
        let default_dir = initial_snapshot
            .settings
            .general
            .default_download_dir
            .clone();
        let torrent_dir = initial_snapshot.settings.torrent.download_dir.clone();
        let default_conns = initial_snapshot.settings.downloads.default_connections;

        let (async_tx, async_rx) = mpsc::unbounded_channel();
        let event_rx = manager.events().subscribe();

        let os_dark = cc
            .egui_ctx
            .system_theme()
            .map(|t| t == egui::Theme::Dark)
            .unwrap_or(true);
        let initial_dark =
            MdmPalette::from_settings(&initial_snapshot.settings.appearance, os_dark).dark;

        let tray = create_system_tray(initial_dark).ok();
        let brand_texture_light = Some(cc.egui_ctx.load_texture(
            "mdm_brand_logo_light",
            crate::branding::brand_color_image_for_theme(64, false),
            egui::TextureOptions::LINEAR,
        ));
        let brand_texture_dark = Some(cc.egui_ctx.load_texture(
            "mdm_brand_logo_dark",
            crate::branding::brand_color_image_for_theme(64, true),
            egui::TextureOptions::LINEAR,
        ));
        send_window_icon(&cc.egui_ctx, initial_dark);

        if start_minimized {
            cc.egui_ctx
                .send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }

        Self {
            manager,
            rt,
            snapshot: initial_snapshot,
            snapshot_in_flight: false,
            snapshot_dirty: false,
            last_snapshot_req: Instant::now(),
            async_tx,
            async_rx,
            event_rx,
            active_page: NavPage::AllDownloads,
            brand_texture_light,
            brand_texture_dark,
            last_icon_dark: Some(initial_dark),
            list_filter: ListFilterState::default(),
            direct_tab: EngineTab::All,
            video_tab: EngineTab::All,
            torrent_tab: EngineTab::All,
            queue_kind: QueueKind::General,
            scheduler_state: SchedulerPageState::default(),
            tools_state: ToolsPageState::default(),
            settings_state: SettingsPageState::default(),
            selected_task_id: None,
            details_speed_input: "0".to_string(),
            torrent_selected_draft: None,
            add_http_modal: AddHttpDialogState::new(default_dir, torrent_dir, default_conns),
            refresh_url_modal: RefreshUrlDialogState::default(),
            duplicate_prompt: None,
            clipboard_candidate: None,
            first_launch_modal_open: false,
            checked_first_launch: false,
            toasts: Vec::new(),
            confirm_exit_open: false,
            force_exit: false,
            shutdown_started: false,
            window_hidden: start_minimized,
            tray,
            cached_events: Arc::new(Mutex::new((String::new(), 0, Vec::new()))),
            last_palette_key: None,
            cached_palette: None,
            speed_sampler: SpeedMeterSampler::new(Instant::now()),
            app_update_cancel: None,
        }
    }

    fn request_snapshot(&mut self) {
        if self.window_hidden {
            self.snapshot_dirty = true;
            return;
        }
        if self.snapshot_in_flight {
            self.snapshot_dirty = true;
            return;
        }
        self.snapshot_in_flight = true;
        self.snapshot_dirty = false;
        self.last_snapshot_req = Instant::now();
        let mgr = self.manager.clone();
        let tx = self.async_tx.clone();
        let selected = self.selected_task_id.clone();
        self.rt.spawn(async move {
            let snap = mgr.snapshot_for_ui(selected.as_deref()).await;
            let _ = tx.send(AsyncResult::Snapshot(Box::new(snap)));
        });
    }

    fn submit_http_request(&self, req: NewHttpDownloadRequest) {
        let mgr = self.manager.clone();
        let tx = self.async_tx.clone();
        self.rt.spawn(async move {
            if let Err(e) = mgr.add_http_download(req.clone()).await {
                if e.category == ErrorCategory::DuplicateConflict {
                    let _ = tx.send(AsyncResult::DuplicateConflict(
                        Box::new(req),
                        e.technical_details,
                    ));
                } else {
                    let _ = tx.send(AsyncResult::Toast {
                        title: "Invalid Download".into(),
                        body: if e.suggested_action.is_empty() {
                            e.message
                        } else {
                            format!("{}\n{}", e.message, e.suggested_action)
                        },
                        is_error: true,
                    });
                }
            }
        });
    }

    fn push_toast(
        &mut self,
        time: f64,
        title: impl Into<String>,
        body: impl Into<String>,
        is_error: bool,
    ) {
        self.toasts.push(ToastItem {
            title: title.into(),
            body: body.into(),
            is_error,
            expires_at: time + 5.0,
        });
    }

    fn spawn_install_component(&self, kind: ManagedEngineKind) {
        let mgr = self.manager.clone();
        let tx = self.async_tx.clone();
        self.rt.spawn(async move {
            match mgr.install_or_update_component(kind).await {
                Ok(info) => {
                    let ver = info.version.unwrap_or_else(|| "ready".to_string());
                    let _ = tx.send(AsyncResult::Toast {
                        title: format!("{} Ready", kind.label()),
                        body: format!("Installed & verified ({ver})"),
                        is_error: false,
                    });
                }
                Err(e) => {
                    let msg = format!("{e:#}");
                    let is_cancelled = msg.contains("cancelled by user");
                    let _ = tx.send(AsyncResult::Toast {
                        title: if is_cancelled {
                            format!("{} Cancelled", kind.label())
                        } else {
                            format!("{} Install Failed", kind.label())
                        },
                        body: msg,
                        is_error: !is_cancelled,
                    });
                }
            }
        });
    }

    fn spawn_install_all_missing(&self) {
        let mgr = self.manager.clone();
        let tx = self.async_tx.clone();
        self.rt.spawn(async move {
            let results = mgr.install_all_missing_components().await;
            let mut ok_count = 0usize;
            let mut errs = Vec::new();
            for (kind, res) in results {
                match res {
                    Ok(_) => ok_count += 1,
                    Err(e) => errs.push(format!("{}: {e:#}", kind.label())),
                }
            }
            if errs.is_empty() {
                let _ = tx.send(AsyncResult::Toast {
                    title: "Components Installed".into(),
                    body: format!("{ok_count} missing component(s) installed and verified."),
                    is_error: false,
                });
            } else {
                let _ = tx.send(AsyncResult::Toast {
                    title: "Component Setup Issues".into(),
                    body: errs.join(" | "),
                    is_error: true,
                });
            }
        });
    }

    fn poll_background(&mut self, ctx: &egui::Context, now_time: f64) {
        while let Ok(res) = self.async_rx.try_recv() {
            match res {
                AsyncResult::Snapshot(mut snap) => {
                    let (dl, ul) = self.speed_sampler.ingest(
                        snap.stats.current_download_bps,
                        snap.stats.current_upload_bps,
                        snap.stats.active_count,
                        Instant::now(),
                    );
                    snap.stats.current_download_bps = dl;
                    snap.stats.current_upload_bps = ul;
                    self.snapshot = *snap;
                    self.snapshot_in_flight = false;
                    if self.snapshot_dirty {
                        self.request_snapshot();
                    }
                }
                AsyncResult::VideoAnalyzed { request_id, result } => {
                    if request_id == self.add_http_modal.analyze_request_id {
                        self.add_http_modal.analyzing = false;
                        match result {
                            Ok(analysis) => {
                                if analysis.is_playlist {
                                    self.add_http_modal.analyze_playlist = true;
                                }
                                self.add_http_modal.analysis = Some(analysis);
                                self.add_http_modal.analysis_error = None;
                            }
                            Err(err) => {
                                self.add_http_modal.analysis_error = Some(err);
                            }
                        }
                    }
                }
                AsyncResult::TorrentInspected(Ok(preview)) => {
                    self.add_http_modal.loading_torrent_preview = false;
                    self.add_http_modal.torrent_preview = Some(preview);
                    self.add_http_modal.torrent_error = None;
                }
                AsyncResult::TorrentInspected(Err(err)) => {
                    self.add_http_modal.loading_torrent_preview = false;
                    self.add_http_modal.torrent_error = Some(err);
                }
                AsyncResult::DuplicateConflict(req, existing_path) => {
                    self.duplicate_prompt = Some((*req, existing_path));
                }
                AsyncResult::Toast {
                    title,
                    body,
                    is_error,
                } => {
                    self.push_toast(now_time, title, body, is_error);
                }
                AsyncResult::SettingsSaved => {
                    self.settings_state.dirty = false;
                    self.settings_state.proxy_pass_input.clear();
                    self.request_snapshot();
                    self.push_toast(now_time, "Settings Saved", "Preferences persisted.", false);
                }
                AsyncResult::DatabaseRestored => {
                    self.settings_state.draft = None;
                    self.request_snapshot();
                    self.push_toast(
                        now_time,
                        "Database Restored",
                        "Backup loaded and active state refreshed.",
                        false,
                    );
                }
                AsyncResult::AppUpdateChecked(res) => {
                    self.settings_state.app_update.checking = false;
                    match res {
                        Ok(info) => {
                            let is_new = info.update_available;
                            let ver = info.latest_version.clone();
                            self.settings_state.app_update.error = None;
                            self.settings_state.app_update.info = Some(info);
                            self.push_toast(
                                now_time,
                                if is_new {
                                    "Update Available"
                                } else {
                                    "Up to Date"
                                },
                                if is_new {
                                    format!("Mask Download Manager v{ver} is available on GitHub.")
                                } else {
                                    format!(
                                        "You are running the latest version (v{}).",
                                        env!("CARGO_PKG_VERSION")
                                    )
                                },
                                false,
                            );
                        }
                        Err(err) => {
                            self.settings_state.app_update.error = Some(err.clone());
                            self.push_toast(now_time, "Update Check Failed", err, true);
                        }
                    }
                }
                AsyncResult::AppUpdateProgress { progress, status } => {
                    self.settings_state.app_update.download_progress = progress;
                    self.settings_state.app_update.download_status = status;
                }
                AsyncResult::AppUpdateDownloaded {
                    result,
                    is_installer,
                } => {
                    self.settings_state.app_update.downloading = false;
                    self.app_update_cancel = None;
                    match result {
                        Ok(path) => {
                            let name = path
                                .file_name()
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or_default();
                            self.settings_state.app_update.error = None;
                            self.settings_state.app_update.downloaded_path = Some(path);
                            self.settings_state.app_update.downloaded_is_installer = is_installer;
                            self.push_toast(
                                now_time,
                                "Update Downloaded",
                                format!("{name} is ready."),
                                false,
                            );
                        }
                        Err(err) => {
                            let is_cancelled = err.contains("cancelled by user");
                            if !is_cancelled {
                                self.settings_state.app_update.error = Some(err.clone());
                            }
                            self.push_toast(
                                now_time,
                                if is_cancelled {
                                    "Update Cancelled"
                                } else {
                                    "Update Download Failed"
                                },
                                err,
                                !is_cancelled,
                            );
                        }
                    }
                }
                AsyncResult::GrabFinished(res) => {
                    self.tools_state.grab_busy = false;
                    match res {
                        Ok(items) => {
                            self.tools_state.grab_error = None;
                            self.tools_state.grab_results = items;
                        }
                        Err(e) => {
                            self.tools_state.grab_error = Some(e);
                        }
                    }
                }
                AsyncResult::HfRepoLoaded(res) => {
                    self.tools_state.hf_busy = false;
                    match res {
                        Ok(repo) => {
                            self.tools_state.hf_error = None;
                            self.tools_state.hf_repo_id = Some(repo.id);
                            self.tools_state.hf_files = repo.files;
                        }
                        Err(e) => {
                            self.tools_state.hf_error = Some(e);
                        }
                    }
                }
                AsyncResult::ZipPeekLoaded(res) => {
                    self.tools_state.zip_busy = false;
                    match res {
                        Ok(entries) => {
                            self.tools_state.zip_error = None;
                            self.tools_state.zip_entries = entries;
                        }
                        Err(e) => {
                            self.tools_state.zip_error = Some(e);
                        }
                    }
                }
            }
        }

        loop {
            let ev = match self.event_rx.try_recv() {
                Ok(ev) => ev,
                Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {
                    self.request_snapshot();
                    continue;
                }
                Err(tokio::sync::broadcast::error::TryRecvError::Empty)
                | Err(tokio::sync::broadcast::error::TryRecvError::Closed) => break,
            };
            match ev {
                AppEvent::ClipboardUrlDetected(cand) => {
                    let clip_cfg = &self.snapshot.settings.clipboard;
                    if clip_cfg.ignore_duplicate_urls {
                        let cand_key = mdm_core::clipboard::normalize_url_key(&cand.url);
                        let already_present = self.snapshot.tasks.iter().any(|t| {
                            !matches!(
                                t.status,
                                mdm_models::DownloadState::Failed
                                    | mdm_models::DownloadState::Cancelled
                            ) && mdm_core::clipboard::normalize_url_key(&t.url) == cand_key
                        });
                        if already_present {
                            continue;
                        }
                    }
                    let confirm_dl = self.snapshot.settings.general.confirm_before_download;
                    if cand.detected_engine == DownloadEngineKind::Http
                        && clip_cfg.auto_add_direct_links
                        && !confirm_dl
                    {
                        let req = NewHttpDownloadRequest {
                            url: cand.url.clone(),
                            filename: None,
                            save_dir: None,
                            connections: None,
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
                            auto_start: true,
                            auto_extract_archive: false,
                            duplicate_override: None,
                            mirrors: Vec::new(),
                        };
                        self.submit_http_request(req);
                        self.push_toast(now_time, "Clipboard Download Added", cand.url, false);
                    } else if !clip_cfg.ask_before_downloading && !confirm_dl {
                        let mgr = self.manager.clone();
                        let tx = self.async_tx.clone();
                        match cand.detected_engine {
                            DownloadEngineKind::Http => {
                                let req = NewHttpDownloadRequest {
                                    url: cand.url.clone(),
                                    filename: None,
                                    save_dir: None,
                                    connections: None,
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
                                    auto_start: true,
                                    auto_extract_archive: false,
                                    duplicate_override: None,
                                    mirrors: Vec::new(),
                                };
                                self.submit_http_request(req);
                            }
                            DownloadEngineKind::Video => {
                                let v = self.snapshot.settings.video.clone();
                                let req = NewVideoDownloadRequest {
                                    url: cand.url.clone(),
                                    title: None,
                                    save_dir: None,
                                    quality: v.default_quality,
                                    custom_format_id: None,
                                    output_format: v.default_video_format,
                                    audio_only: false,
                                    audio_format: v.default_audio_format,
                                    audio_bitrate_kbps: Some(v.default_audio_bitrate_kbps),
                                    embed_subtitles: v.download_subtitles_by_default,
                                    external_subtitles: false,
                                    auto_subtitles: false,
                                    subtitle_lang: v.subtitle_language,
                                    embed_thumbnail: v.embed_thumbnail,
                                    embed_metadata: v.embed_metadata,
                                    embed_chapters: true,
                                    playlist_selected_indices: Vec::new(),
                                    playlist_entries: Vec::new(),
                                    playlist_title: None,
                                    organize_playlist_folder: v.organize_playlists_in_folders,
                                    uploader: None,
                                    duration_secs: None,
                                    thumbnail_url: None,
                                    cookies_from_browser: None,
                                    cookies_file_path: None,
                                    custom_headers: Default::default(),
                                    auto_start: true,
                                };
                                self.rt.spawn(async move {
                                    if let Err(e) = mgr.add_video_downloads(req).await {
                                        let _ = tx.send(AsyncResult::Toast {
                                            title: "Clipboard Video Error".into(),
                                            body: e.message,
                                            is_error: true,
                                        });
                                    }
                                });
                            }
                            DownloadEngineKind::Torrent => {
                                let is_file = PathBuf::from(&cand.url).exists();
                                let req = NewTorrentDownloadRequest {
                                    source: cand.url.clone(),
                                    is_torrent_file: is_file,
                                    name: None,
                                    save_dir: None,
                                    selected_file_indices: Vec::new(),
                                    files: Vec::new(),
                                    max_download_bps: None,
                                    max_upload_bps: None,
                                    seed_ratio_limit: None,
                                    seed_time_limit_mins: None,
                                    auto_start: true,
                                };
                                self.rt.spawn(async move {
                                    if let Err(e) = mgr.add_torrent_download(req).await {
                                        let _ = tx.send(AsyncResult::Toast {
                                            title: "Clipboard Torrent Error".into(),
                                            body: e.message,
                                            is_error: true,
                                        });
                                    }
                                });
                            }
                        }
                    } else {
                        self.clipboard_candidate = Some(cand);
                        self.window_hidden = false;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    }
                }
                AppEvent::Notification {
                    title,
                    body,
                    is_error,
                } => {
                    self.push_toast(now_time, title, body, is_error);
                }
                AppEvent::EngineHealthUpdated(engines) => {
                    if !self.checked_first_launch {
                        self.checked_first_launch = true;
                        if engines.iter().any(|e| {
                            e.kind != ManagedEngineKind::Deno
                                && (!e.healthy || !e.secondary_binaries_ok)
                        }) {
                            self.first_launch_modal_open = true;
                        }
                    }
                    self.snapshot.engines = engines;
                }
                AppEvent::ComponentOperationProgress {
                    kind, op, progress, ..
                } => {
                    if let Some(eng) = self.snapshot.engines.iter_mut().find(|e| e.kind == kind) {
                        eng.active_op = Some(op);
                        eng.op_progress = progress;
                    }
                }
                AppEvent::TaskCompleted { .. } | AppEvent::TaskFailed { .. } => {
                    self.request_snapshot();
                }
                AppEvent::TaskUpdated(_) | AppEvent::TaskAdded(_) | AppEvent::TaskRemoved(_) => {
                    self.request_snapshot();
                }
                AppEvent::AutoExitCountdown(cd) => {
                    self.snapshot.auto_exit_countdown_secs = cd;
                }
                AppEvent::AutoExitRequested => {
                    self.force_exit = true;
                    self.tray = None;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                AppEvent::QueueCompleted | AppEvent::SchedulesUpdated | AppEvent::StateReloaded => {
                    self.request_snapshot();
                }
            }
        }

        self.toasts.retain(|t| t.expires_at > now_time);

        let mut drop_tray = false;
        let mut restored_from_tray = false;
        if let Some(ref tray) = self.tray {
            while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    ..
                } = ev
                {
                    self.window_hidden = false;
                    restored_from_tray = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
            }
            while let Ok(ev) = MenuEvent::receiver().try_recv() {
                if ev.id == tray.open_id {
                    self.window_hidden = false;
                    restored_from_tray = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                } else if ev.id == tray.pause_all_id {
                    let mgr = self.manager.clone();
                    self.rt.spawn(async move {
                        mgr.pause_all().await;
                    });
                } else if ev.id == tray.resume_all_id {
                    let mgr = self.manager.clone();
                    self.rt.spawn(async move {
                        mgr.resume_all().await;
                    });
                } else if ev.id == tray.cancel_all_id {
                    let mgr = self.manager.clone();
                    let tx = self.async_tx.clone();
                    self.rt.spawn(async move {
                        let count = mgr.cancel_all_active().await;
                        if count > 0 {
                            let _ = tx.send(AsyncResult::Toast {
                                title: "Cancelled Active Downloads".into(),
                                body: format!("Cancelled {count} active/queued download(s)."),
                                is_error: false,
                            });
                        }
                    });
                } else if ev.id == tray.exit_id {
                    self.force_exit = true;
                    drop_tray = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
        if drop_tray {
            self.tray = None;
        }
        if restored_from_tray {
            self.request_snapshot();
        }
    }

    fn execute_commands(&mut self, ctx: &egui::Context, commands: Vec<UiCommand>) {
        for cmd in commands {
            let mgr = self.manager.clone();
            let tx = self.async_tx.clone();
            match cmd {
                UiCommand::StartTask(id) => {
                    self.rt.spawn(async move {
                        if let Err(e) = mgr.start_task(&id).await {
                            let _ = tx.send(AsyncResult::Toast {
                                title: "Start Failed".into(),
                                body: e.message,
                                is_error: true,
                            });
                        }
                    });
                }
                UiCommand::PauseTask(id) => {
                    self.rt.spawn(async move {
                        let _ = mgr.pause_task(&id).await;
                    });
                }
                UiCommand::ResumeTask(id) => {
                    self.rt.spawn(async move {
                        if let Err(e) = mgr.resume_task(&id).await {
                            let _ = tx.send(AsyncResult::Toast {
                                title: "Resume Failed".into(),
                                body: e.message,
                                is_error: true,
                            });
                        }
                    });
                }
                UiCommand::CancelTask(id) => {
                    self.rt.spawn(async move {
                        let _ = mgr.cancel_task(&id).await;
                    });
                }
                UiCommand::RetryTask(id) => {
                    self.rt.spawn(async move {
                        let _ = mgr.retry_task(&id).await;
                    });
                }
                UiCommand::RemoveTask { id, delete_file } => {
                    if self.selected_task_id.as_deref() == Some(&id) {
                        self.selected_task_id = None;
                    }
                    self.rt.spawn(async move {
                        let _ = mgr.remove_task(&id, delete_file).await;
                    });
                }
                UiCommand::SetPriority { id, priority } => {
                    self.rt.spawn(async move {
                        mgr.set_task_priority(&id, priority).await;
                    });
                }
                UiCommand::SetTaskSpeedLimit { id, limit_bps } => {
                    self.rt.spawn(async move {
                        mgr.set_task_speed_limit(&id, limit_bps).await;
                    });
                }
                UiCommand::OpenFile(id) => {
                    self.rt.spawn(async move {
                        if let Err(e) = mgr.open_file(&id).await {
                            let _ = tx.send(AsyncResult::Toast {
                                title: "Open File".into(),
                                body: e.to_string(),
                                is_error: true,
                            });
                        }
                    });
                }
                UiCommand::OpenFolder(id) => {
                    self.rt.spawn(async move {
                        let _ = mgr.open_containing_folder(&id).await;
                    });
                }
                UiCommand::CopyUrl(url) => {
                    ctx.copy_text(url);
                }
                UiCommand::SelectTaskDetails(id) => {
                    if let Some(t) = self.snapshot.tasks.iter().find(|t| t.id == id) {
                        self.details_speed_input = t
                            .max_speed_bps
                            .map(|b| (b / 1024).to_string())
                            .unwrap_or_else(|| "0".to_string());
                    }
                    self.torrent_selected_draft = None;
                    self.selected_task_id = Some(id);
                    self.request_snapshot();
                }
                UiCommand::OpenRefreshUrlModal(id) => {
                    if let Some(t) = self.snapshot.tasks.iter().find(|t| t.id == id) {
                        self.refresh_url_modal = RefreshUrlDialogState {
                            open: true,
                            task_id: t.id.clone(),
                            task_name: t.name.clone(),
                            new_url: t.url.clone(),
                            referer: match &t.metadata {
                                mdm_models::EngineMetadata::Http(hm) => {
                                    hm.referer.clone().unwrap_or_default()
                                }
                                _ => String::new(),
                            },
                            cookies: String::new(),
                            auth_header: String::new(),
                        };
                    }
                }
                UiCommand::VerifyTaskSha256(id) => {
                    self.rt.spawn(async move {
                        match mgr.verify_completed_task_sha256(&id).await {
                            Ok(hash) => {
                                let _ = tx.send(AsyncResult::Toast {
                                    title: "SHA-256 Verified".into(),
                                    body: hash,
                                    is_error: false,
                                });
                            }
                            Err(e) => {
                                let _ = tx.send(AsyncResult::Toast {
                                    title: "Verification Failed".into(),
                                    body: e.to_string(),
                                    is_error: true,
                                });
                            }
                        }
                    });
                }
                UiCommand::UpdateTorrentFiles {
                    id,
                    selected_indices,
                } => {
                    self.rt.spawn(async move {
                        match mgr
                            .update_torrent_selected_files(&id, selected_indices)
                            .await
                        {
                            Ok(_) => {
                                let _ = tx.send(AsyncResult::Toast {
                                    title: "Torrent Files Updated".into(),
                                    body: "Applied selected files to aria2.".into(),
                                    is_error: false,
                                });
                            }
                            Err(e) => {
                                let _ = tx.send(AsyncResult::Toast {
                                    title: "Update Failed".into(),
                                    body: e.message,
                                    is_error: true,
                                });
                            }
                        }
                    });
                }
                UiCommand::MoveCompletedFile { id, dir } => {
                    self.rt.spawn(async move {
                        match mgr.move_completed_file(&id, &dir).await {
                            Ok(dest) => {
                                let _ = tx.send(AsyncResult::Toast {
                                    title: "File Moved".into(),
                                    body: dest.to_string_lossy().to_string(),
                                    is_error: false,
                                });
                            }
                            Err(e) => {
                                let _ = tx.send(AsyncResult::Toast {
                                    title: "Move Failed".into(),
                                    body: e.to_string(),
                                    is_error: true,
                                });
                            }
                        }
                    });
                }
                UiCommand::StopTorrentSeeding(id) => {
                    self.rt.spawn(async move {
                        let _ = mgr.stop_torrent_seeding(&id).await;
                    });
                }
                UiCommand::PauseAll => {
                    self.rt.spawn(async move {
                        mgr.pause_all().await;
                    });
                }
                UiCommand::ResumeAll => {
                    self.rt.spawn(async move {
                        mgr.resume_all().await;
                    });
                }
                UiCommand::CancelAllActive => {
                    self.rt.spawn(async move {
                        let count = mgr.cancel_all_active().await;
                        let _ = tx.send(AsyncResult::Toast {
                            title: "Cancelled Active Downloads".into(),
                            body: if count == 0 {
                                "No active or queued downloads to cancel.".into()
                            } else {
                                format!("Cancelled {count} active/queued download(s).")
                            },
                            is_error: false,
                        });
                    });
                }
                UiCommand::CancelAllActiveForEngine(engine) => {
                    self.rt.spawn(async move {
                        let count = mgr.cancel_all_active_for_engine(engine).await;
                        let _ = tx.send(AsyncResult::Toast {
                            title: format!("Cancelled {} Downloads", engine.label()),
                            body: if count == 0 {
                                "No active or queued downloads to cancel.".into()
                            } else {
                                format!("Cancelled {count} active/queued download(s).")
                            },
                            is_error: false,
                        });
                    });
                }
                UiCommand::CancelQueueActive(queue_kind) => {
                    self.rt.spawn(async move {
                        let count = mgr.cancel_all_active_in_queue(queue_kind).await;
                        let _ = tx.send(AsyncResult::Toast {
                            title: format!("Cancelled {} Queue", queue_kind.label()),
                            body: if count == 0 {
                                "No active or queued items to cancel.".into()
                            } else {
                                format!("Cancelled {count} active/queued item(s).")
                            },
                            is_error: false,
                        });
                    });
                }
                UiCommand::ClearFailedAndCancelled => {
                    self.rt.spawn(async move {
                        match mgr.clear_failed_and_cancelled().await {
                            Ok(count) => {
                                let _ = tx.send(AsyncResult::Toast {
                                    title: "Cleared Failed & Cancelled".into(),
                                    body: format!("Removed {count} failed/cancelled item(s)."),
                                    is_error: false,
                                });
                            }
                            Err(e) => {
                                let _ = tx.send(AsyncResult::Toast {
                                    title: "Clear Failed".into(),
                                    body: e.to_string(),
                                    is_error: true,
                                });
                            }
                        }
                    });
                }
                UiCommand::ClearHistory => {
                    self.rt.spawn(async move {
                        match mgr.clear_finished_and_history().await {
                            Ok(count) => {
                                let _ = tx.send(AsyncResult::Toast {
                                    title: "History Cleared".into(),
                                    body: format!(
                                        "Cleared {count} finished task(s) and download history (kept active & queued)."
                                    ),
                                    is_error: false,
                                });
                            }
                            Err(e) => {
                                let _ = tx.send(AsyncResult::Toast {
                                    title: "Clear History Failed".into(),
                                    body: e.to_string(),
                                    is_error: true,
                                });
                            }
                        }
                    });
                }
                UiCommand::OpenAddHttpModal(url_opt) => {
                    self.add_http_modal.clear_inputs();
                    self.add_http_modal.save_dir =
                        self.snapshot.settings.general.default_download_dir.clone();
                    self.add_http_modal.torrent_save_dir =
                        self.snapshot.settings.torrent.download_dir.clone();
                    self.add_http_modal.connections =
                        self.snapshot.settings.downloads.default_connections;
                    self.add_http_modal
                        .apply_video_settings(&self.snapshot.settings.video);
                    self.add_http_modal.mode = AddUrlMode::Auto;
                    if let Some(u) = url_opt {
                        let clean = u.trim().trim_matches('"').to_string();
                        self.add_http_modal.analyze_playlist =
                            mdm_core::is_explicit_playlist_url(&clean);
                        self.add_http_modal.url = clean.clone();
                        self.add_http_modal.torrent_is_file = PathBuf::from(&clean).exists();
                    }
                    self.add_http_modal.open = true;
                }
                UiCommand::OpenAddDirectModal(url_opt) => {
                    self.add_http_modal.clear_inputs();
                    self.add_http_modal.save_dir =
                        self.snapshot.settings.general.default_download_dir.clone();
                    self.add_http_modal.torrent_save_dir =
                        self.snapshot.settings.torrent.download_dir.clone();
                    self.add_http_modal.connections =
                        self.snapshot.settings.downloads.default_connections;
                    self.add_http_modal.mode = AddUrlMode::Direct;
                    if let Some(u) = url_opt {
                        self.add_http_modal.url = u.trim().trim_matches('"').to_string();
                    }
                    self.add_http_modal.open = true;
                }
                UiCommand::OpenAddVideoModal(url_opt) => {
                    self.add_http_modal.clear_inputs();
                    self.add_http_modal.save_dir =
                        self.snapshot.settings.general.default_download_dir.clone();
                    self.add_http_modal.torrent_save_dir =
                        self.snapshot.settings.torrent.download_dir.clone();
                    self.add_http_modal.connections =
                        self.snapshot.settings.downloads.default_connections;
                    self.add_http_modal
                        .apply_video_settings(&self.snapshot.settings.video);
                    self.add_http_modal.mode = AddUrlMode::Video;
                    if let Some(u) = url_opt {
                        let clean = u.trim().trim_matches('"').to_string();
                        self.add_http_modal.analyze_playlist =
                            mdm_core::is_explicit_playlist_url(&clean);
                        self.add_http_modal.url = clean;
                    }
                    self.add_http_modal.open = true;
                }
                UiCommand::OpenAddTorrentModal(src_opt) => {
                    self.add_http_modal.clear_inputs();
                    self.add_http_modal.save_dir =
                        self.snapshot.settings.general.default_download_dir.clone();
                    self.add_http_modal.torrent_save_dir =
                        self.snapshot.settings.torrent.download_dir.clone();
                    self.add_http_modal.connections =
                        self.snapshot.settings.downloads.default_connections;
                    self.add_http_modal.mode = AddUrlMode::Torrent;
                    if let Some(s) = src_opt {
                        let clean = s.trim().trim_matches('"').to_string();
                        let is_file = PathBuf::from(&clean).exists();
                        self.add_http_modal.url = clean.clone();
                        self.add_http_modal.torrent_is_file = is_file;
                        self.add_http_modal.last_inspected_torrent = clean.clone();
                        self.add_http_modal.loading_torrent_preview = true;
                        let mgr2 = self.manager.clone();
                        let tx2 = self.async_tx.clone();
                        self.rt.spawn(async move {
                            let res = mgr2.preview_torrent(&clean, is_file).await;
                            let _ = tx2.send(AsyncResult::TorrentInspected(res));
                        });
                    }
                    self.add_http_modal.open = true;
                }
            }
        }
    }
}

impl eframe::App for MdmApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let now_time = ctx.input(|i| i.time);
        self.poll_background(&ctx, now_time);

        // Configurable UI refresh frequency when active, low-power polling when idle.
        let hz = self
            .snapshot
            .settings
            .appearance
            .ui_updates_per_sec
            .clamp(2, 15) as u64;
        let active_work = self.snapshot.stats.active_count > 0
            || self.snapshot.engines.iter().any(|e| e.active_op.is_some())
            || self.snapshot.auto_exit_countdown_secs.is_some()
            || !self.toasts.is_empty();
        let interval = if self.window_hidden {
            Duration::from_millis(1000)
        } else if active_work {
            Duration::from_millis(1000 / hz)
        } else {
            Duration::from_millis(1000)
        };
        if !self.window_hidden && self.last_snapshot_req.elapsed() >= interval {
            let latest_ver = self.manager.current_state_version();
            if active_work || latest_ver != self.snapshot.state_version {
                self.request_snapshot();
            } else {
                self.last_snapshot_req = Instant::now();
            }
        }
        ctx.request_repaint_after(interval);

        // Handle window close request (minimize to tray or confirm active downloads).
        if ctx.input(|i| i.viewport().close_requested()) && !self.force_exit {
            if self.snapshot.settings.general.minimize_to_tray {
                self.window_hidden = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            } else if self
                .snapshot
                .settings
                .general
                .confirm_before_exit_with_active
                && self.snapshot.stats.active_count > 0
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.confirm_exit_open = true;
            } else if !self.shutdown_started {
                self.shutdown_started = true;
                let mgr = self.manager.clone();
                self.rt.block_on(mgr.shutdown());
            }
        } else if self.force_exit && !self.shutdown_started {
            self.shutdown_started = true;
            let mgr = self.manager.clone();
            self.rt.block_on(mgr.shutdown());
        }

        // Handle drag-and-drop (.torrent / .txt URLs).
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        for file in dropped {
            let path = file.path();
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if ext == "torrent" {
                let p_str = path.to_string_lossy().to_string();
                self.execute_commands(&ctx, vec![UiCommand::OpenAddTorrentModal(Some(p_str))]);
            } else if ext == "txt"
                && let Ok(text) = std::fs::read_to_string(path)
            {
                self.add_http_modal.mode = AddUrlMode::Batch;
                self.add_http_modal.batch_urls = text;
                self.add_http_modal.open = true;
            }
        }

        // Keyboard shortcuts (ignore while a text field has focus; Escape closes modals first).
        let typing = ctx.egui_wants_keyboard_input();
        if !typing && ctx.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::N)) {
            self.execute_commands(&ctx, vec![UiCommand::OpenAddHttpModal(None)]);
        }
        if !typing && ctx.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::P)) {
            self.execute_commands(&ctx, vec![UiCommand::PauseAll]);
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if self.confirm_exit_open {
                self.confirm_exit_open = false;
            } else if self.duplicate_prompt.is_some() {
                self.duplicate_prompt = None;
            } else if self.clipboard_candidate.is_some() {
                self.clipboard_candidate = None;
            } else if self.refresh_url_modal.open {
                self.refresh_url_modal.open = false;
            } else if self.add_http_modal.open {
                self.add_http_modal.clear_inputs();
                self.add_http_modal.open = false;
            } else if !typing {
                self.selected_task_id = None;
            }
        }

        let os_dark = ctx
            .system_theme()
            .map(|t| t == egui::Theme::Dark)
            .unwrap_or(true);
        let app_cfg = &self.snapshot.settings.appearance;
        let palette_key = (app_cfg.theme, app_cfg.accent, os_dark, app_cfg.compact_mode);
        if self.last_palette_key != Some(palette_key) || self.cached_palette.is_none() {
            let pal = MdmPalette::from_settings(app_cfg, os_dark);
            pal.apply_to_ctx(&ctx, app_cfg.compact_mode);
            self.cached_palette = Some(pal);
            self.last_palette_key = Some(palette_key);
        }
        let palette = self.cached_palette.expect("cached palette initialized");
        if self.last_icon_dark != Some(palette.dark) {
            send_window_icon(&ctx, palette.dark);
            if let Some(ref tray) = self.tray
                && let Ok(icon) = build_tray_icon(palette.dark)
            {
                let _ = tray._tray.set_icon(Some(icon));
            }
            self.last_icon_dark = Some(palette.dark);
        }
        let brand_tex = if palette.dark {
            self.brand_texture_dark.clone()
        } else {
            self.brand_texture_light.clone()
        };

        let mut commands = Vec::new();
        let window_w = ctx.content_rect().width();
        let icon_only_sidebar = window_w < 960.0;
        let sidebar_w = if icon_only_sidebar { 52.0 } else { 182.0 };

        // Adaptive Minimal Sidebar Navigation (collapses to icon rail on narrow windows)
        egui::Panel::left("mdm_sidebar")
            .resizable(false)
            .exact_size(sidebar_w)
            .frame(
                Frame::new()
                    .fill(palette.bg_sidebar)
                    .stroke(Stroke::new(1.0, palette.border))
                    .inner_margin(Margin::symmetric(
                        if icon_only_sidebar { 6 } else { 10 },
                        12,
                    )),
            )
            .show(ui, |ui| {
                if icon_only_sidebar {
                    ui.vertical_centered(|ui| {
                        if let Some(ref tex) = brand_tex {
                            ui.add(
                                egui::Image::new((tex.id(), vec2(28.0, 28.0)))
                                    .corner_radius(CornerRadius::same(7)),
                            );
                        } else {
                            let (badge_r, _) =
                                ui.allocate_exact_size(vec2(28.0, 28.0), egui::Sense::hover());
                            ui.painter().rect_filled(
                                badge_r,
                                CornerRadius::same(7),
                                palette.accent,
                            );
                            Icon::new(IconName::Download)
                                .size(16.0)
                                .color(palette.accent_fg)
                                .paint_in(ui, badge_r);
                        }
                        ui.add_space(10.0);
                        if icon_action_button(
                            ui,
                            &palette,
                            IconName::Plus,
                            "New Download (Ctrl+N)",
                            palette.accent,
                        )
                        .clicked()
                        {
                            commands.push(UiCommand::OpenAddHttpModal(None));
                        }
                    });
                } else {
                    ui.horizontal(|ui| {
                        if let Some(ref tex) = brand_tex {
                            ui.add(
                                egui::Image::new((tex.id(), vec2(26.0, 26.0)))
                                    .corner_radius(CornerRadius::same(6)),
                            );
                        } else {
                            let (badge_r, _) =
                                ui.allocate_exact_size(vec2(26.0, 26.0), egui::Sense::hover());
                            ui.painter().rect_filled(
                                badge_r,
                                CornerRadius::same(6),
                                palette.accent,
                            );
                            Icon::new(IconName::Download)
                                .size(15.0)
                                .color(palette.accent_fg)
                                .paint_in(ui, badge_r);
                        }
                        ui.add_space(4.0);
                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new("MDM")
                                    .size(14.0)
                                    .strong()
                                    .color(palette.text_primary),
                            );
                            ui.label(
                                RichText::new("Download Manager")
                                    .size(9.5)
                                    .color(palette.text_muted),
                            );
                        });
                    });

                    ui.add_space(10.0);
                    ui.scope(|ui| {
                        ui.set_width(ui.available_width());
                        if primary_icon_button(ui, &palette, IconName::Plus, "New Download")
                            .clicked()
                        {
                            commands.push(UiCommand::OpenAddHttpModal(None));
                        }
                    });
                }
                ui.add_space(10.0);

                let nav_count = |page: NavPage| -> Option<(usize, Color32)> {
                    match page {
                        NavPage::AllDownloads if !self.snapshot.tasks.is_empty() => {
                            Some((self.snapshot.tasks.len(), palette.text_muted))
                        }
                        NavPage::Directs => {
                            let n = self
                                .snapshot
                                .tasks
                                .iter()
                                .filter(|t| t.engine == mdm_models::DownloadEngineKind::Http)
                                .count();
                            (n > 0).then_some((n, palette.text_muted))
                        }
                        NavPage::Websites => {
                            let n = self
                                .snapshot
                                .tasks
                                .iter()
                                .filter(|t| t.engine == mdm_models::DownloadEngineKind::Video)
                                .count();
                            (n > 0).then_some((n, palette.text_muted))
                        }
                        NavPage::Torrents => {
                            let n = self
                                .snapshot
                                .tasks
                                .iter()
                                .filter(|t| t.engine == mdm_models::DownloadEngineKind::Torrent)
                                .count();
                            (n > 0).then_some((n, palette.text_muted))
                        }
                        NavPage::Queue if self.snapshot.stats.queued_count > 0 => {
                            Some((self.snapshot.stats.queued_count, palette.warning))
                        }
                        NavPage::Failed if self.snapshot.stats.failed_count > 0 => {
                            Some((self.snapshot.stats.failed_count, palette.danger))
                        }
                        _ => None,
                    }
                };

                let mut draw_nav_item = |ui: &mut egui::Ui, page: NavPage| {
                    let selected = self.active_page == page;
                    let fill = if selected {
                        palette.accent_soft
                    } else {
                        Color32::TRANSPARENT
                    };
                    let text_col = if selected {
                        palette.accent
                    } else {
                        palette.text_secondary
                    };

                    let resp = if icon_only_sidebar {
                        let w = ui.available_width().max(32.0);
                        let (rect, resp) =
                            ui.allocate_exact_size(vec2(w, 32.0), egui::Sense::click());
                        let bg = if selected {
                            palette.accent_soft
                        } else if resp.hovered() {
                            palette.bg_card_hover
                        } else {
                            Color32::TRANSPARENT
                        };
                        ui.painter().rect_filled(rect, CornerRadius::same(6), bg);
                        if selected {
                            let bar = egui::Rect::from_min_max(
                                egui::pos2(rect.left() + 1.0, rect.top() + 6.0),
                                egui::pos2(rect.left() + 3.5, rect.bottom() - 6.0),
                            );
                            ui.painter()
                                .rect_filled(bar, CornerRadius::same(2), palette.accent);
                        }
                        Icon::new(page.icon())
                            .size(17.0)
                            .color(if selected {
                                palette.accent
                            } else if resp.hovered() {
                                palette.text_primary
                            } else {
                                text_col
                            })
                            .paint_in(ui, rect);
                        let count_opt = nav_count(page);
                        if let Some((_, badge_col)) = count_opt {
                            let dot_center = egui::pos2(rect.right() - 7.0, rect.top() + 7.0);
                            ui.painter().circle_filled(dot_center, 3.0, badge_col);
                        }
                        let tip = match count_opt {
                            Some((cnt, _)) => format!("{} ({cnt})", page.label()),
                            None => page.label().to_string(),
                        };
                        resp.on_hover_text(tip)
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                    } else {
                        let inner = Frame::new()
                            .fill(fill)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::symmetric(8, 6))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    Icon::new(page.icon()).size(16.0).color(text_col).paint(ui);
                                    ui.add_space(4.0);
                                    ui.label(
                                        egui::RichText::new(page.label())
                                            .size(12.5)
                                            .color(text_col),
                                    );
                                    if let Some((cnt, badge_col)) = nav_count(page) {
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.label(
                                                    RichText::new(cnt.to_string())
                                                        .size(10.5)
                                                        .strong()
                                                        .color(badge_col),
                                                );
                                            },
                                        );
                                    }
                                });
                            });
                        if selected {
                            let r = inner.response.rect;
                            let bar = egui::Rect::from_min_max(
                                egui::pos2(r.left() + 1.0, r.top() + 5.0),
                                egui::pos2(r.left() + 3.5, r.bottom() - 5.0),
                            );
                            ui.painter()
                                .rect_filled(bar, CornerRadius::same(2), palette.accent);
                        }
                        inner
                            .response
                            .interact(egui::Sense::click())
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                    };
                    if resp.clicked() {
                        self.active_page = page;
                    }
                    ui.add_space(2.0);
                };

                for &page in NavPage::all() {
                    if page != NavPage::Settings {
                        draw_nav_item(ui, page);
                    }
                }

                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    draw_nav_item(ui, NavPage::Settings);
                });
            });

        // Minimal Bottom Status Bar with Speedometer & Auto-Exit
        egui::Panel::bottom("mdm_status_bar")
            .exact_size(28.0)
            .frame(
                Frame::new()
                    .fill(palette.bg_sidebar)
                    .stroke(Stroke::new(1.0, palette.border))
                    .inner_margin(Margin::symmetric(10, 3)),
            )
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_centered(|ui| {
                    let s = &self.snapshot.stats;

                    mini_speedometer(
                        ui,
                        &palette,
                        s.current_download_bps,
                        s.session_peak_download_bps,
                    );
                    Icon::new(IconName::ArrowDown)
                        .size(13.5)
                        .color(palette.accent)
                        .paint(ui);
                    ui.label(
                        RichText::new(format_speed(s.current_download_bps))
                            .size(11.5)
                            .strong()
                            .color(if s.current_download_bps > 0 {
                                palette.accent
                            } else {
                                palette.text_primary
                            }),
                    );

                    ui.label(RichText::new("·").size(11.5).color(palette.text_muted));

                    Icon::new(IconName::ArrowUp)
                        .size(13.5)
                        .color(palette.info)
                        .paint(ui);
                    ui.label(
                        RichText::new(format_speed(s.current_upload_bps))
                            .size(11.5)
                            .color(palette.info),
                    );

                    ui.label(RichText::new("·").size(11.5).color(palette.text_muted));

                    if s.active_count > 0 {
                        Icon::new(IconName::LoaderCircle)
                            .size(13.5)
                            .color(palette.accent)
                            .paint_spinning(ui);
                    } else {
                        Icon::new(IconName::Download)
                            .size(13.5)
                            .color(palette.text_muted)
                            .paint(ui);
                    }
                    let queue_txt = if s.queued_count > 0 {
                        format!("{} active · {} queued", s.active_count, s.queued_count)
                    } else {
                        format!("{} active", s.active_count)
                    };
                    ui.label(
                        RichText::new(queue_txt)
                            .size(11.5)
                            .color(palette.text_secondary),
                    );

                    ui.label(RichText::new("·").size(11.5).color(palette.text_muted));

                    let net_col = if s.network_online {
                        palette.success
                    } else {
                        palette.danger
                    };
                    Icon::new(if s.network_online {
                        IconName::Wifi
                    } else {
                        IconName::WifiOff
                    })
                    .size(13.5)
                    .color(net_col)
                    .paint(ui);
                    ui.label(
                        RichText::new(if s.network_online { "Online" } else { "Offline" })
                            .size(11.5)
                            .color(net_col),
                    );

                    // Right: Minimal Auto Exit control (flush right, icon left of text)
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if let Some(cd) = self.snapshot.auto_exit_countdown_secs {
                            if secondary_icon_button(ui, &palette, IconName::X, "Cancel").clicked() {
                                let mgr = self.manager.clone();
                                self.rt.spawn(async move {
                                    mgr.arm_auto_exit_after_finish(false).await;
                                });
                            }
                            let cd_txt = format!("Exiting in {cd}s");
                            let galley = ui.painter().layout_no_wrap(
                                cd_txt.clone(),
                                egui::FontId::proportional(11.5),
                                palette.danger,
                            );
                            let w = 13.5 + 6.0 + galley.size().x + 16.0;
                            let (pill_rect, _) =
                                ui.allocate_exact_size(vec2(w, 20.0), egui::Sense::hover());
                            ui.painter().rect_filled(
                                pill_rect,
                                CornerRadius::same(6),
                                Color32::from_rgba_unmultiplied(
                                    palette.danger.r(),
                                    palette.danger.g(),
                                    palette.danger.b(),
                                    26,
                                ),
                            );
                            let ic_rect = egui::Rect::from_center_size(
                                egui::pos2(pill_rect.left() + 8.0 + 6.75, pill_rect.center().y),
                                vec2(13.5, 13.5),
                            );
                            Icon::new(IconName::Power)
                                .size(13.5)
                                .color(palette.danger)
                                .paint_in(ui, ic_rect);
                            ui.painter().galley(
                                egui::pos2(
                                    pill_rect.left() + 8.0 + 19.5,
                                    pill_rect.center().y - galley.size().y * 0.5,
                                ),
                                galley,
                                palette.danger,
                            );
                        } else {
                            let armed = self.snapshot.auto_exit_armed;
                            let lbl = if armed { "Auto Exit: On" } else { "Auto Exit" };
                            let resp = icon_label_button(
                                ui,
                                &palette,
                                Some(IconName::Power),
                                lbl,
                                armed,
                                20.0,
                            )
                            .on_hover_text(
                                "Auto Exit After Finish: automatically close MDM completely when all downloads complete",
                            );

                            if resp.clicked() {
                                let mgr = self.manager.clone();
                                self.rt.spawn(async move {
                                    mgr.arm_auto_exit_after_finish(!armed).await;
                                });
                            }
                        }
                    });
                });
            });

        // Right Details Inspector Panel on list views if a task is selected.
        let show_inspector = !matches!(
            self.active_page,
            NavPage::Dashboard | NavPage::Scheduler | NavPage::Settings
        );
        if show_inspector
            && let Some(sel_id) = self.selected_task_id.clone()
            && let Some(task) = self.snapshot.tasks.iter().find(|t| t.id == sel_id).cloned()
        {
            let segs = self
                .snapshot
                .segments
                .get(&sel_id)
                .cloned()
                .unwrap_or_default();
            let events = {
                let mut cache = self.cached_events.lock().expect("events cache lock");
                if cache.0 != sel_id || cache.1 != self.snapshot.state_version {
                    cache.0 = sel_id.clone();
                    cache.1 = self.snapshot.state_version;
                    cache.2 = self.manager.list_task_events(&sel_id);
                }
                cache.2.clone()
            };
            let mut close_req = false;
            egui::Panel::right("mdm_details_panel")
                .default_size(300.0)
                .min_size(240.0)
                .max_size(380.0)
                .resizable(true)
                .show(ui, |ui| {
                    task_details_panel(
                        ui,
                        &palette,
                        &task,
                        &segs,
                        &events,
                        &mut self.details_speed_input,
                        &mut self.torrent_selected_draft,
                        &mut commands,
                        &mut close_req,
                    );
                });
            if close_req {
                self.selected_task_id = None;
            }
        }

        // Main Content Area.
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(palette.bg_app)
                    .inner_margin(Margin::symmetric(16, 14)),
            )
            .show(ui, |ui| match self.active_page {
                NavPage::Dashboard => {
                    match render_dashboard_page(
                        ui,
                        &palette,
                        &self.snapshot,
                        self.selected_task_id.as_deref(),
                        &mut commands,
                    ) {
                        DashboardAction::None => {}
                        DashboardAction::OpenComponentsSettings => {
                            self.active_page = NavPage::Settings;
                            self.settings_state.section = SettingsSection::Components;
                        }
                        DashboardAction::GoToAllDownloads => {
                            self.active_page = NavPage::AllDownloads;
                        }
                    }
                }
                NavPage::AllDownloads => {
                    let page_ctx = PageRenderCtx {
                        palette: &palette,
                        snap: &self.snapshot,
                        selected_task: self.selected_task_id.as_deref(),
                        brand_tex: brand_tex.as_ref(),
                    };
                    render_downloads_list(
                        ui,
                        &page_ctx,
                        ListScope::All,
                        &mut self.list_filter,
                        &mut commands,
                    );
                }
                NavPage::Completed => {
                    let page_ctx = PageRenderCtx {
                        palette: &palette,
                        snap: &self.snapshot,
                        selected_task: self.selected_task_id.as_deref(),
                        brand_tex: brand_tex.as_ref(),
                    };
                    render_downloads_list(
                        ui,
                        &page_ctx,
                        ListScope::CompletedOnly,
                        &mut self.list_filter,
                        &mut commands,
                    );
                }
                NavPage::Failed => {
                    let page_ctx = PageRenderCtx {
                        palette: &palette,
                        snap: &self.snapshot,
                        selected_task: self.selected_task_id.as_deref(),
                        brand_tex: brand_tex.as_ref(),
                    };
                    render_downloads_list(
                        ui,
                        &page_ctx,
                        ListScope::FailedOnly,
                        &mut self.list_filter,
                        &mut commands,
                    );
                }
                NavPage::Directs => {
                    let page_ctx = PageRenderCtx {
                        palette: &palette,
                        snap: &self.snapshot,
                        selected_task: self.selected_task_id.as_deref(),
                        brand_tex: brand_tex.as_ref(),
                    };
                    render_engine_downloads_page(
                        ui,
                        &page_ctx,
                        mdm_models::DownloadEngineKind::Http,
                        &mut self.direct_tab,
                        &mut commands,
                    );
                }
                NavPage::Websites => {
                    let page_ctx = PageRenderCtx {
                        palette: &palette,
                        snap: &self.snapshot,
                        selected_task: self.selected_task_id.as_deref(),
                        brand_tex: brand_tex.as_ref(),
                    };
                    render_engine_downloads_page(
                        ui,
                        &page_ctx,
                        mdm_models::DownloadEngineKind::Video,
                        &mut self.video_tab,
                        &mut commands,
                    );
                }
                NavPage::Torrents => {
                    let page_ctx = PageRenderCtx {
                        palette: &palette,
                        snap: &self.snapshot,
                        selected_task: self.selected_task_id.as_deref(),
                        brand_tex: brand_tex.as_ref(),
                    };
                    render_engine_downloads_page(
                        ui,
                        &page_ctx,
                        mdm_models::DownloadEngineKind::Torrent,
                        &mut self.torrent_tab,
                        &mut commands,
                    );
                }
                NavPage::Queue => {
                    match render_queue_page(
                        ui,
                        &palette,
                        &self.snapshot,
                        &mut self.queue_kind,
                        &mut commands,
                    ) {
                        QueuePageAction::None => {}
                        QueuePageAction::SetQueueState(kind, st) => {
                            let mgr = self.manager.clone();
                            self.rt.spawn(async move {
                                mgr.queue_set_state(kind, st).await;
                            });
                        }
                        QueuePageAction::MoveUp(id) => {
                            let mgr = self.manager.clone();
                            self.rt.spawn(async move {
                                mgr.queue_move_up(&id).await;
                            });
                        }
                        QueuePageAction::MoveDown(id) => {
                            let mgr = self.manager.clone();
                            self.rt.spawn(async move {
                                mgr.queue_move_down(&id).await;
                            });
                        }
                        QueuePageAction::UpdateConfig(cfg) => {
                            let mgr = self.manager.clone();
                            self.rt.spawn(async move {
                                mgr.update_queue_config(cfg).await;
                            });
                        }
                    }
                }
                NavPage::Scheduler => {
                    match render_scheduler_page(
                        ui,
                        &palette,
                        &self.snapshot,
                        &mut self.scheduler_state,
                    ) {
                        SchedulerPageAction::None => {}
                        SchedulerPageAction::Upsert(rule) => {
                            let mgr = self.manager.clone();
                            let tx = self.async_tx.clone();
                            self.rt.spawn(async move {
                                if let Err(e) = mgr.upsert_schedule(rule).await {
                                    let _ = tx.send(AsyncResult::Toast {
                                        title: "Schedule Error".into(),
                                        body: e.to_string(),
                                        is_error: true,
                                    });
                                }
                            });
                        }
                        SchedulerPageAction::Delete(id) => {
                            let mgr = self.manager.clone();
                            self.rt.spawn(async move {
                                let _ = mgr.delete_schedule(&id).await;
                            });
                        }
                    }
                }
                NavPage::Tools => {
                    match render_tools_page(
                        ui,
                        &palette,
                        &self.snapshot,
                        &mut self.tools_state,
                    ) {
                        ToolsPageAction::None => {}
                        ToolsPageAction::QueueBatchUrls { urls, save_dir } => {
                            let mgr = self.manager.clone();
                            let tx = self.async_tx.clone();
                            self.rt.spawn(async move {
                                let (added, errs) =
                                    mgr.add_batch_downloads(urls, save_dir, true).await;
                                let body = if errs.is_empty() {
                                    format!("Queued {} download(s).", added.len())
                                } else {
                                    format!("Queued {} ({} failed).", added.len(), errs.len())
                                };
                                let _ = tx.send(AsyncResult::Toast {
                                    title: "Batch Queued".into(),
                                    body,
                                    is_error: !errs.is_empty() && added.is_empty(),
                                });
                            });
                        }
                        ToolsPageAction::StartGrab(cfg) => {
                            self.tools_state.grab_busy = true;
                            self.tools_state.grab_error = None;
                            let tx = self.async_tx.clone();
                            self.rt.spawn(async move {
                                let cancel = tokio_util::sync::CancellationToken::new();
                                let res = mdm_core::grabber::crawl_site(&cfg, cancel).await;
                                let _ = tx.send(AsyncResult::GrabFinished(res));
                            });
                        }
                        ToolsPageAction::FetchHfModel(repo_input) => {
                            self.tools_state.hf_busy = true;
                            self.tools_state.hf_error = None;
                            let endpoint = self.snapshot.settings.hugging_face.endpoint.clone();
                            let token = self
                                .snapshot
                                .settings
                                .hugging_face
                                .token_protected
                                .as_deref()
                                .and_then(|enc| mdm_core::unprotect_secret(enc).ok());
                            let tx = self.async_tx.clone();
                            self.rt.spawn(async move {
                                let res = mdm_core::huggingface::fetch_model_files(
                                    &repo_input,
                                    &endpoint,
                                    token.as_deref(),
                                )
                                .await;
                                let _ = tx.send(AsyncResult::HfRepoLoaded(res));
                            });
                        }
                        ToolsPageAction::InspectRemoteZip(url) => {
                            self.tools_state.zip_busy = true;
                            self.tools_state.zip_error = None;
                            let tx = self.async_tx.clone();
                            self.rt.spawn(async move {
                                let res = mdm_core::zip_peek::list_remote_zip(&url, false).await;
                                let _ = tx.send(AsyncResult::ZipPeekLoaded(res));
                            });
                        }
                        ToolsPageAction::ExtractRemoteZipEntry { url, entry } => {
                            let dest = self.snapshot.settings.general.default_download_dir.clone();
                            let tx = self.async_tx.clone();
                            self.rt.spawn(async move {
                                let res = mdm_core::zip_peek::extract_remote_zip_entry(
                                    &url, &entry, &dest, false,
                                )
                                .await;
                                match res {
                                    Ok(path) => {
                                        let _ = tx.send(AsyncResult::Toast {
                                            title: "Extracted File".into(),
                                            body: path.display().to_string(),
                                            is_error: false,
                                        });
                                    }
                                    Err(e) => {
                                        let _ = tx.send(AsyncResult::Toast {
                                            title: "Extract Failed".into(),
                                            body: e,
                                            is_error: true,
                                        });
                                    }
                                }
                            });
                        }
                        ToolsPageAction::RefreshStats => {
                            if let Ok(stats) = self.manager.load_statistics() {
                                self.tools_state.stats = stats;
                                self.tools_state.stats_loaded = true;
                            }
                        }
                        ToolsPageAction::ClearStats => {
                            let _ = self.manager.clear_statistics();
                            self.tools_state.stats = Default::default();
                            self.tools_state.stats_loaded = true;
                        }
                        ToolsPageAction::RestoreTask(id) => {
                            let mgr = self.manager.clone();
                            self.rt.spawn(async move {
                                let _ = mgr.set_task_trashed(&id, false).await;
                            });
                        }
                        ToolsPageAction::EmptyTrash => {
                            let mgr = self.manager.clone();
                            self.rt.spawn(async move {
                                let _ = mgr.empty_trash().await;
                            });
                        }
                    }
                }
                NavPage::Settings => {
                    let logs = if self.settings_state.section
                        == crate::pages::settings_page::SettingsSection::Advanced
                    {
                        self.manager.recent_logs()
                    } else {
                        Vec::new()
                    };
                    match render_settings_page(
                        ui,
                        &palette,
                        &self.snapshot,
                        &mut self.settings_state,
                        &logs,
                        brand_tex.as_ref(),
                    ) {
                        SettingsPageAction::None => {}
                        SettingsPageAction::Save(new_settings) => {
                            let mgr = self.manager.clone();
                            let tx = self.async_tx.clone();
                            self.rt.spawn(async move {
                                match mgr.update_settings(*new_settings).await {
                                    Ok(_) => {
                                        let _ = tx.send(AsyncResult::SettingsSaved);
                                    }
                                    Err(e) => {
                                        let _ = tx.send(AsyncResult::Toast {
                                            title: "Save Failed".into(),
                                            body: e.to_string(),
                                            is_error: true,
                                        });
                                    }
                                }
                            });
                        }
                        SettingsPageAction::ResetDefaults => {
                            let mgr = self.manager.clone();
                            let tx = self.async_tx.clone();
                            self.rt.spawn(async move {
                                let _ = mgr.reset_settings().await;
                                let _ = tx.send(AsyncResult::SettingsSaved);
                            });
                        }
                        SettingsPageAction::RefreshComponents(remote) => {
                            let mgr = self.manager.clone();
                            self.rt.spawn(async move {
                                mgr.refresh_engines(remote).await;
                            });
                        }
                        SettingsPageAction::InstallOrUpdateComponent(kind) => {
                            self.spawn_install_component(kind);
                        }
                        SettingsPageAction::InstallAllMissingComponents => {
                            self.spawn_install_all_missing();
                        }
                        SettingsPageAction::RepairComponent(kind) => {
                            let mgr = self.manager.clone();
                            let tx = self.async_tx.clone();
                            self.rt.spawn(async move {
                                match mgr.repair_component(kind).await {
                                    Ok(info) => {
                                        let ver =
                                            info.version.unwrap_or_else(|| "healthy".to_string());
                                        let _ = tx.send(AsyncResult::Toast {
                                            title: format!("{} Repaired", kind.label()),
                                            body: format!("Verified & healthy ({ver})"),
                                            is_error: false,
                                        });
                                    }
                                    Err(e) => {
                                        let msg = e.to_string();
                                        let is_cancelled = msg.contains("cancelled by user");
                                        let _ = tx.send(AsyncResult::Toast {
                                            title: if is_cancelled {
                                                format!("{} Repair Cancelled", kind.label())
                                            } else {
                                                format!("{} Repair Failed", kind.label())
                                            },
                                            body: msg,
                                            is_error: !is_cancelled,
                                        });
                                    }
                                }
                            });
                        }
                        SettingsPageAction::CancelComponentOp(kind) => {
                            if self.manager.cancel_component_op(kind) {
                                let _ = self.async_tx.send(AsyncResult::Toast {
                                    title: format!("Cancelling {}", kind.label()),
                                    body: "Stopping component operation...".into(),
                                    is_error: false,
                                });
                            }
                        }
                        SettingsPageAction::RollbackComponent(kind) => {
                            let mgr = self.manager.clone();
                            let tx = self.async_tx.clone();
                            self.rt.spawn(async move {
                                match mgr.rollback_component(kind).await {
                                    Ok(info) => {
                                        let ver =
                                            info.version.unwrap_or_else(|| "previous".to_string());
                                        let _ = tx.send(AsyncResult::Toast {
                                            title: "Rollback Complete".into(),
                                            body: format!("{} rolled back to {ver}", kind.label()),
                                            is_error: false,
                                        });
                                    }
                                    Err(e) => {
                                        let _ = tx.send(AsyncResult::Toast {
                                            title: "Rollback Failed".into(),
                                            body: e.to_string(),
                                            is_error: true,
                                        });
                                    }
                                }
                            });
                        }
                        SettingsPageAction::UninstallComponent(kind) => {
                            let mgr = self.manager.clone();
                            let tx = self.async_tx.clone();
                            self.rt.spawn(async move {
                                match mgr.uninstall_component(kind).await {
                                    Ok(_) => {
                                        let _ = tx.send(AsyncResult::Toast {
                                            title: format!("{} Uninstalled", kind.label()),
                                            body: "Managed component files removed.".into(),
                                            is_error: false,
                                        });
                                    }
                                    Err(e) => {
                                        let _ = tx.send(AsyncResult::Toast {
                                            title: "Uninstall Failed".into(),
                                            body: e.to_string(),
                                            is_error: true,
                                        });
                                    }
                                }
                            });
                        }
                        SettingsPageAction::BackupDatabase(dest) => {
                            match self.manager.backup_database(&dest) {
                                Ok(_) => self.push_toast(
                                    now_time,
                                    "Database Backed Up",
                                    dest.to_string_lossy(),
                                    false,
                                ),
                                Err(e) => {
                                    self.push_toast(now_time, "Backup Failed", e.to_string(), true)
                                }
                            }
                        }
                        SettingsPageAction::RestoreDatabase(src) => {
                            let mgr = self.manager.clone();
                            let tx = self.async_tx.clone();
                            self.rt.spawn(async move {
                                match mgr.restore_database(&src).await {
                                    Ok(_) => {
                                        let _ = tx.send(AsyncResult::DatabaseRestored);
                                    }
                                    Err(e) => {
                                        let _ = tx.send(AsyncResult::Toast {
                                            title: "Restore Failed".into(),
                                            body: e.to_string(),
                                            is_error: true,
                                        });
                                    }
                                }
                            });
                        }
                        SettingsPageAction::ExportJsonConfig(dest) => {
                            let mgr = self.manager.clone();
                            let tx = self.async_tx.clone();
                            self.rt.spawn(async move {
                                match mgr.export_settings_and_history_json(&dest).await {
                                    Ok(_) => {
                                        let _ = tx.send(AsyncResult::Toast {
                                            title: "Backup Exported".into(),
                                            body: dest.to_string_lossy().to_string(),
                                            is_error: false,
                                        });
                                    }
                                    Err(e) => {
                                        let _ = tx.send(AsyncResult::Toast {
                                            title: "Export Failed".into(),
                                            body: e.to_string(),
                                            is_error: true,
                                        });
                                    }
                                }
                            });
                        }
                        SettingsPageAction::ExportDiagnostics(dest) => {
                            let mgr = self.manager.clone();
                            let tx = self.async_tx.clone();
                            self.rt.spawn(async move {
                                match mgr.export_diagnostics(&dest).await {
                                    Ok(_) => {
                                        let _ = tx.send(AsyncResult::Toast {
                                            title: "Diagnostics Exported".into(),
                                            body: dest.to_string_lossy().to_string(),
                                            is_error: false,
                                        });
                                    }
                                    Err(e) => {
                                        let _ = tx.send(AsyncResult::Toast {
                                            title: "Diagnostics Failed".into(),
                                            body: e.to_string(),
                                            is_error: true,
                                        });
                                    }
                                }
                            });
                        }
                        SettingsPageAction::OpenDataDir(dir) => {
                            #[cfg(windows)]
                            let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
                        }
                        SettingsPageAction::CheckAppUpdate => {
                            if !self.settings_state.app_update.checking {
                                self.settings_state.app_update.checking = true;
                                self.settings_state.app_update.error = None;
                                self.settings_state.app_update.downloaded_path = None;
                                let tx = self.async_tx.clone();
                                self.rt.spawn(async move {
                                    let res =
                                        mdm_core::check_for_app_update(env!("CARGO_PKG_VERSION"))
                                            .await
                                            .map_err(|e| format!("{e:#}"));
                                    let _ = tx.send(AsyncResult::AppUpdateChecked(res));
                                });
                            }
                        }
                        SettingsPageAction::DownloadAppUpdate {
                            asset,
                            is_installer,
                        } => {
                            if !self.settings_state.app_update.downloading {
                                let cancel = mdm_core::AppUpdateCancelHandle::new();
                                self.app_update_cancel = Some(cancel.clone());
                                self.settings_state.app_update.downloading = true;
                                self.settings_state.app_update.download_progress = 0.0;
                                self.settings_state.app_update.download_status =
                                    format!("Starting {}...", asset.name);
                                self.settings_state.app_update.error = None;
                                self.settings_state.app_update.downloaded_path = None;
                                let tx = self.async_tx.clone();
                                let dest_dir = std::env::temp_dir().join("mdm-updates");
                                let name = asset.name.clone();
                                self.rt.spawn(async move {
                                    let tx_prog = tx.clone();
                                    let res = mdm_core::download_app_update_asset(
                                        &asset,
                                        &dest_dir,
                                        cancel,
                                        move |frac, dl, tot| {
                                            let dl_mb = dl as f64 / (1024.0 * 1024.0);
                                            let status = if tot > 0 {
                                                let tot_mb = tot as f64 / (1024.0 * 1024.0);
                                                format!(
                                                    "Downloading {name} ({dl_mb:.1} / {tot_mb:.1} MB · {:.0}%)",
                                                    frac * 100.0
                                                )
                                            } else {
                                                format!("Downloading {name} ({dl_mb:.1} MB)")
                                            };
                                            let _ = tx_prog.send(AsyncResult::AppUpdateProgress {
                                                progress: frac,
                                                status,
                                            });
                                        },
                                    )
                                    .await
                                    .map_err(|e| format!("{e:#}"));
                                    let _ = tx.send(AsyncResult::AppUpdateDownloaded {
                                        result: res,
                                        is_installer,
                                    });
                                });
                            }
                        }
                        SettingsPageAction::CancelAppUpdate => {
                            if let Some(ref handle) = self.app_update_cancel {
                                handle.cancel();
                            }
                        }
                        SettingsPageAction::LaunchAppUpdate { path, is_installer } => {
                            if is_installer {
                                match mdm_core::launch_update_installer(&path) {
                                    Ok(()) => {
                                        self.force_exit = true;
                                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                    }
                                    Err(e) => {
                                        let t = ctx.input(|i| i.time);
                                        self.push_toast(t, "Launch Failed", e.to_string(), true);
                                    }
                                }
                            } else if let Err(e) = mdm_core::reveal_file_in_explorer(&path) {
                                let t = ctx.input(|i| i.time);
                                self.push_toast(
                                    t,
                                    "Could Not Open Folder",
                                    e.to_string(),
                                    true,
                                );
                            }
                        }
                        SettingsPageAction::OpenUrl(url) => {
                            if let Err(e) = mdm_core::open_external_url(&url) {
                                let t = ctx.input(|i| i.time);
                                self.push_toast(t, "Could Not Open Link", e.to_string(), true);
                            }
                        }
                    }
                }
            });

        // Modals & Overlays.
        match show_add_http_modal(&ctx, &palette, &mut self.add_http_modal) {
            AddHttpModalAction::None => {}
            AddHttpModalAction::AnalyzeVideo {
                request_id,
                url,
                analyze_playlist,
                cookies_from_browser,
                cookies_file,
                headers,
            } => {
                let mgr = self.manager.clone();
                let tx = self.async_tx.clone();
                self.rt.spawn(async move {
                    let result = mgr
                        .analyze_video(
                            &url,
                            analyze_playlist,
                            cookies_from_browser,
                            cookies_file,
                            headers,
                        )
                        .await;
                    let _ = tx.send(AsyncResult::VideoAnalyzed { request_id, result });
                });
            }
            AddHttpModalAction::InspectTorrent { source, is_file } => {
                let mgr = self.manager.clone();
                let tx = self.async_tx.clone();
                self.rt.spawn(async move {
                    let res = mgr.preview_torrent(&source, is_file).await;
                    let _ = tx.send(AsyncResult::TorrentInspected(res));
                });
            }
            AddHttpModalAction::SubmitSingle(req) => {
                self.active_page = NavPage::AllDownloads;
                self.submit_http_request(req);
            }
            AddHttpModalAction::SubmitVideo(req) => {
                self.active_page = NavPage::AllDownloads;
                let mgr = self.manager.clone();
                let tx = self.async_tx.clone();
                self.rt.spawn(async move {
                    match mgr.add_video_downloads(req).await {
                        Ok(ids) if ids.len() > 1 => {
                            let _ = tx.send(AsyncResult::Toast {
                                title: "Playlist Queued".into(),
                                body: format!("Queued {} videos from the playlist.", ids.len()),
                                is_error: false,
                            });
                        }
                        Ok(_) => {}
                        Err(e) => {
                            let _ = tx.send(AsyncResult::Toast {
                                title: "Video Download Error".into(),
                                body: if e.suggested_action.is_empty() {
                                    e.message
                                } else {
                                    format!("{}\n{}", e.message, e.suggested_action)
                                },
                                is_error: true,
                            });
                        }
                    }
                });
            }
            AddHttpModalAction::SubmitTorrent(req) => {
                self.active_page = NavPage::AllDownloads;
                let mgr = self.manager.clone();
                let tx = self.async_tx.clone();
                self.rt.spawn(async move {
                    if let Err(e) = mgr.add_torrent_download(req).await {
                        let _ = tx.send(AsyncResult::Toast {
                            title: "Torrent Error".into(),
                            body: e.message,
                            is_error: true,
                        });
                    }
                });
            }
            AddHttpModalAction::SubmitBatch {
                urls,
                save_dir,
                torrent_dir,
                connections,
                auto_start,
            } => {
                self.active_page = NavPage::AllDownloads;
                let mgr = self.manager.clone();
                let tx = self.async_tx.clone();
                self.rt.spawn(async move {
                    let mut http_urls = Vec::new();
                    for raw in urls {
                        let clean = raw.trim().trim_matches('"').to_string();
                        if clean.is_empty() || clean.starts_with('#') {
                            continue;
                        }
                        match mdm_core::clipboard::classify_url(&clean) {
                            Some(mdm_models::DownloadEngineKind::Video) => {
                                let req = mdm_models::NewVideoDownloadRequest {
                                    url: clean,
                                    title: None,
                                    save_dir: Some(save_dir.clone()),
                                    quality: mdm_models::VideoQualityPreset::Fhd1080p,
                                    custom_format_id: None,
                                    output_format: mdm_models::VideoOutputFormat::Mp4,
                                    audio_only: false,
                                    audio_format: mdm_models::AudioOutputFormat::Mp3,
                                    audio_bitrate_kbps: Some(192),
                                    embed_subtitles: false,
                                    external_subtitles: false,
                                    auto_subtitles: false,
                                    subtitle_lang: "en".to_string(),
                                    embed_thumbnail: true,
                                    embed_metadata: true,
                                    embed_chapters: true,
                                    playlist_selected_indices: Vec::new(),
                                    playlist_entries: Vec::new(),
                                    playlist_title: None,
                                    organize_playlist_folder: true,
                                    uploader: None,
                                    duration_secs: None,
                                    thumbnail_url: None,
                                    cookies_from_browser: None,
                                    cookies_file_path: None,
                                    custom_headers: Default::default(),
                                    auto_start,
                                };
                                if let Err(e) = mgr.add_video_download(req).await {
                                    let _ = tx.send(AsyncResult::Toast {
                                        title: "Batch Video Error".into(),
                                        body: e.message,
                                        is_error: true,
                                    });
                                }
                            }
                            Some(mdm_models::DownloadEngineKind::Torrent) => {
                                let is_file = PathBuf::from(&clean).exists();
                                let req = mdm_models::NewTorrentDownloadRequest {
                                    source: clean,
                                    is_torrent_file: is_file,
                                    name: None,
                                    save_dir: Some(torrent_dir.clone()),
                                    selected_file_indices: Vec::new(),
                                    files: Vec::new(),
                                    max_download_bps: None,
                                    max_upload_bps: None,
                                    seed_ratio_limit: None,
                                    seed_time_limit_mins: None,
                                    auto_start,
                                };
                                if let Err(e) = mgr.add_torrent_download(req).await {
                                    let _ = tx.send(AsyncResult::Toast {
                                        title: "Batch Torrent Error".into(),
                                        body: e.message,
                                        is_error: true,
                                    });
                                }
                            }
                            _ => http_urls.push(clean),
                        }
                    }
                    if !http_urls.is_empty() {
                        mgr.import_http_urls(
                            http_urls,
                            Some(save_dir),
                            Some(connections),
                            auto_start,
                        )
                        .await;
                    }
                });
            }
        }

        show_clipboard_prompt_modal(&ctx, &palette, &mut self.clipboard_candidate, &mut commands);

        match show_refresh_url_modal(&ctx, &palette, &mut self.refresh_url_modal) {
            RefreshUrlAction::None => {}
            RefreshUrlAction::Submit {
                task_id,
                new_url,
                cookies,
                referer,
                auth_header,
            } => {
                let mgr = self.manager.clone();
                let tx = self.async_tx.clone();
                self.rt.spawn(async move {
                    match mgr
                        .refresh_task_url(&task_id, new_url, cookies, referer, auth_header)
                        .await
                    {
                        Ok(_) => {
                            let _ = tx.send(AsyncResult::Toast {
                                title: "Download URL Refreshed".into(),
                                body: "Press Resume / Retry to continue with the updated address."
                                    .into(),
                                is_error: false,
                            });
                        }
                        Err(e) => {
                            let _ = tx.send(AsyncResult::Toast {
                                title: "Refresh URL Failed".into(),
                                body: e.message,
                                is_error: true,
                            });
                        }
                    }
                });
            }
        }

        match show_duplicate_prompt_modal(&ctx, &palette, &mut self.duplicate_prompt) {
            DuplicateResolution::None => {}
            DuplicateResolution::AutoRename(req) | DuplicateResolution::Overwrite(req) => {
                self.submit_http_request(req);
            }
        }

        match show_first_launch_engine_modal(
            &ctx,
            &palette,
            &mut self.first_launch_modal_open,
            &self.snapshot.engines,
        ) {
            FirstLaunchModalAction::None => {}
            FirstLaunchModalAction::InstallOne(kind) => {
                self.spawn_install_component(kind);
            }
            FirstLaunchModalAction::InstallAllMissing => {
                self.spawn_install_all_missing();
            }
            FirstLaunchModalAction::Recheck => {
                let mgr = self.manager.clone();
                self.rt.spawn(async move {
                    mgr.refresh_engines(false).await;
                });
            }
            FirstLaunchModalAction::OpenComponentsSettings => {
                self.active_page = NavPage::Settings;
                self.settings_state.section = SettingsSection::Components;
            }
        }

        if self.confirm_exit_open {
            egui::Window::new("Confirm Exit")
                .collapsible(false)
                .resizable(false)
                .show(&ctx, |ui| {
                    ui.label("Downloads are currently active. Pause them safely and exit Mask Download Manager?");
                    ui.horizontal(|ui| {
                        if ui.button("Pause & Exit").clicked() {
                            self.force_exit = true;
                            self.tray = None;
                            self.confirm_exit_open = false;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        if ui.button("Keep Running").clicked() {
                            self.confirm_exit_open = false;
                        }
                    });
                });
        }

        self.execute_commands(&ctx, commands);
        render_toasts(&ctx, &palette, &self.toasts);
    }
}

fn create_system_tray(dark: bool) -> anyhow::Result<TrayBundle> {
    let menu = Menu::new();
    let open_item = MenuItem::new("Open Mask Download Manager", true, None);
    let pause_item = MenuItem::new("Pause All", true, None);
    let resume_item = MenuItem::new("Resume All", true, None);
    let cancel_item = MenuItem::new("Cancel All Active", true, None);
    let exit_item = MenuItem::new("Exit", true, None);

    let open_id = open_item.id().clone();
    let pause_all_id = pause_item.id().clone();
    let resume_all_id = resume_item.id().clone();
    let cancel_all_id = cancel_item.id().clone();
    let exit_id = exit_item.id().clone();

    menu.append_items(&[
        &open_item,
        &pause_item,
        &resume_item,
        &cancel_item,
        &exit_item,
    ])?;

    let icon = build_tray_icon(dark)?;
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("Mask Download Manager (MDM)")
        .with_icon(icon)
        .build()?;

    Ok(TrayBundle {
        _tray: tray,
        open_id,
        pause_all_id,
        resume_all_id,
        cancel_all_id,
        exit_id,
    })
}

fn build_tray_icon(dark: bool) -> anyhow::Result<tray_icon::Icon> {
    let size = 32_u32;
    let rgba = crate::branding::render_brand_icon_rgba_for_theme(size, dark);
    Ok(tray_icon::Icon::from_rgba(rgba, size, size)?)
}

fn send_window_icon(ctx: &egui::Context, dark: bool) {
    let size = 64_u32;
    let icon = egui::IconData {
        rgba: crate::branding::render_brand_icon_rgba_for_theme(size, dark),
        width: size,
        height: size,
    };
    ctx.send_viewport_cmd(egui::ViewportCommand::Icon(Some(Arc::new(icon))));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_meter_sampler_commits_once_per_second_and_resets_when_idle() {
        let t0 = Instant::now();
        let mut s = SpeedMeterSampler::new(t0);

        // First active sample displays immediately.
        assert_eq!(s.ingest(1_000, 100, 1, t0), (1_000, 100));

        // Sub-second samples are averaged and held until 1 second elapses.
        assert_eq!(
            s.ingest(2_000, 200, 1, t0 + Duration::from_millis(200)),
            (1_000, 100)
        );
        assert_eq!(
            s.ingest(4_000, 400, 1, t0 + Duration::from_millis(600)),
            (1_000, 100)
        );

        // At 1s, commits average of (2000, 4000, 6000) = 4000 and (200, 400, 600) = 400.
        assert_eq!(
            s.ingest(6_000, 600, 1, t0 + Duration::from_millis(1000)),
            (4_000, 400)
        );

        // Idle snaps immediately to zero.
        assert_eq!(
            s.ingest(5_000, 500, 0, t0 + Duration::from_millis(1200)),
            (0, 0)
        );
    }
}
