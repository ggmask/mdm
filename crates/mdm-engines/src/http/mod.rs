pub mod hostlimits;
pub mod work_steal;
pub use hostlimits::HostLimits;
pub use work_steal::WorkStealTable;

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use futures_util::StreamExt;
use mdm_database::Database;
use mdm_database::credentials::unprotect_secret;
use mdm_models::{
    DownloadId, DownloadSegment, DownloadState, DownloadTask, EngineMetadata, HttpTaskMetadata,
    SegmentState, StructuredError,
};
use reqwest::header::{
    AUTHORIZATION, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, COOKIE, ETAG,
    HeaderMap, HeaderName, HeaderValue, IF_RANGE, LAST_MODIFIED, RANGE, REFERER, USER_AGENT,
};
use reqwest::{Client, Proxy, StatusCode, redirect};
use tokio::sync::{Mutex, RwLock};
use tokio_util::sync::CancellationToken;

use crate::security::{
    SafeDnsResolver, infer_filename_from_url, parse_content_disposition_filename,
    redact_url_for_logs, validate_redirect_url, validate_url,
};
use crate::throttle::BandwidthLimiter;
use crate::traits::{DownloadEngine, EngineCapabilities, EngineUpdate, EngineUpdateTx};

const MIN_SEGMENT_SIZE: u64 = 256 * 1024; // 256 KiB
const WRITE_BUFFER_BYTES: usize = 512 * 1024; // 512 KiB positional write batching

#[derive(Debug, Clone, PartialEq, Eq)]
struct ClientCacheKey {
    connect_timeout_secs: u64,
    read_timeout_secs: u64,
    verify_tls: bool,
    allow_local_targets: bool,
    http1_only: bool,
    proxy_url: Option<String>,
    proxy_username: Option<String>,
    proxy_password: Option<String>,
}

impl ClientCacheKey {
    fn from_cfg_and_meta(cfg: &HttpEngineConfig, meta: &HttpTaskMetadata) -> Self {
        let task_proxy = meta.proxy_url.as_deref().filter(|s| !s.trim().is_empty());
        let global_proxy = cfg.proxy_url.as_deref().filter(|s| !s.trim().is_empty());
        let using_global_proxy = task_proxy.is_none() && global_proxy.is_some();
        let eff_http = meta.http_version.unwrap_or(cfg.http_version);
        Self {
            connect_timeout_secs: meta
                .connect_timeout_secs
                .unwrap_or(cfg.connect_timeout_secs),
            read_timeout_secs: meta.read_timeout_secs.unwrap_or(cfg.read_timeout_secs),
            verify_tls: cfg.verify_tls,
            allow_local_targets: cfg.allow_local_targets,
            http1_only: eff_http == mdm_models::HttpVersionMode::Http1PerWorker,
            proxy_url: task_proxy.or(global_proxy).map(|s| s.trim().to_string()),
            proxy_username: if using_global_proxy {
                cfg.proxy_username.clone()
            } else {
                None
            },
            proxy_password: if using_global_proxy {
                cfg.proxy_password.clone()
            } else {
                None
            },
        }
    }
}

type ClientCache = Arc<RwLock<Option<(ClientCacheKey, Client)>>>;

/// Sleeps with exponential backoff and deterministic jitter, returning `false`
/// immediately if `cancel` or `fallback` fires so pause/cancel never stalls 16s.
async fn retry_backoff(
    attempt: u32,
    cancel: &CancellationToken,
    fallback: Option<&CancellationToken>,
) -> bool {
    let base_ms = 1000_u64.saturating_mul(1_u64 << attempt.min(4));
    let jitter_ms = (std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_millis() as u64)
        % 250;
    let delay = Duration::from_millis(base_ms + jitter_ms);
    if let Some(fb) = fallback {
        tokio::select! {
            _ = cancel.cancelled() => false,
            _ = fb.cancelled() => false,
            _ = tokio::time::sleep(delay) => true,
        }
    } else {
        tokio::select! {
            _ = cancel.cancelled() => false,
            _ = tokio::time::sleep(delay) => true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct HttpEngineConfig {
    pub user_agent: String,
    pub proxy_url: Option<String>,
    pub proxy_username: Option<String>,
    pub proxy_password: Option<String>,
    pub connect_timeout_secs: u64,
    pub read_timeout_secs: u64,
    pub default_max_retries: u32,
    pub verify_tls: bool,
    pub allow_ftp: bool,
    pub allow_local_targets: bool,
    pub http_version: mdm_models::HttpVersionMode,
    pub mark_of_the_web: bool,
    pub use_server_timestamp: bool,
    pub max_connections_per_host: u32,
}

impl Default for HttpEngineConfig {
    fn default() -> Self {
        Self {
            user_agent: "MaskDownloadManager/1.0".to_string(),
            proxy_url: None,
            proxy_username: None,
            proxy_password: None,
            connect_timeout_secs: 20,
            read_timeout_secs: 60,
            default_max_retries: 3,
            verify_tls: true,
            allow_ftp: true,
            allow_local_targets: false,
            http_version: mdm_models::HttpVersionMode::Http1PerWorker,
            mark_of_the_web: true,
            use_server_timestamp: false,
            max_connections_per_host: 0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProbeResult {
    pub final_url: String,
    pub filename: String,
    pub total_size: Option<u64>,
    pub accept_ranges: bool,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub content_type: Option<String>,
}

struct ActiveHandle {
    cancel_token: CancellationToken,
    mode: CancelMode,
    state: DownloadState,
    task_limiter: BandwidthLimiter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CancelMode {
    Pause,
    Cancel,
}

pub struct HttpEngine {
    db: Database,
    config: Arc<RwLock<HttpEngineConfig>>,
    global_limiter: BandwidthLimiter,
    active: Arc<Mutex<HashMap<DownloadId, Arc<Mutex<ActiveHandle>>>>>,
    client_cache: ClientCache,
    host_limits: HostLimits,
}

impl HttpEngine {
    pub fn new(db: Database, config: HttpEngineConfig, global_limiter: BandwidthLimiter) -> Self {
        Self {
            db,
            config: Arc::new(RwLock::new(config)),
            global_limiter,
            active: Arc::new(Mutex::new(HashMap::new())),
            client_cache: Arc::new(RwLock::new(None)),
            host_limits: HostLimits::new(),
        }
    }

    pub fn host_limits(&self) -> HostLimits {
        self.host_limits.clone()
    }

    pub async fn update_config(&self, config: HttpEngineConfig) {
        *self.config.write().await = config;
        *self.client_cache.write().await = None;
    }

    pub async fn set_task_speed_limit(&self, id: &str, limit_bps: Option<u64>) {
        let map = self.active.lock().await;
        if let Some(handle) = map.get(id) {
            handle.lock().await.task_limiter.set_limit(limit_bps);
        }
    }

    pub async fn probe_url(
        &self,
        raw_url: &str,
        meta: &HttpTaskMetadata,
    ) -> Result<ProbeResult, StructuredError> {
        let cfg = self.config.read().await.clone();
        let (parsed_url, _kind) = validate_url(raw_url, cfg.allow_ftp, cfg.allow_local_targets)?;
        let client = get_or_build_client(&self.client_cache, &cfg, meta).await?;
        let headers = build_request_headers(&cfg, meta)?;

        // Try HEAD first; fall back to GET with Range: bytes=0-0 if HEAD is unsupported.
        let head_resp = send_with_safe_redirects(
            &client,
            reqwest::Method::HEAD,
            &parsed_url,
            &headers,
            cfg.allow_local_targets,
            None,
        )
        .await;
        if let Ok(resp) = head_resp {
            let status = resp.status();
            if status.is_success() {
                return Ok(extract_probe_from_response(&parsed_url, &resp, false));
            }
            if status == StatusCode::UNAUTHORIZED
                || status == StatusCode::FORBIDDEN
                || status == StatusCode::NOT_FOUND
            {
                return Err(StructuredError::http_status(
                    status.as_u16(),
                    format!("HEAD {} -> {status}", redact_url_for_logs(raw_url)),
                ));
            }
        }

        let mut get_headers = headers;
        get_headers.insert(RANGE, HeaderValue::from_static("bytes=0-0"));
        let resp = send_with_safe_redirects(
            &client,
            reqwest::Method::GET,
            &parsed_url,
            &get_headers,
            cfg.allow_local_targets,
            None,
        )
        .await?;

        let status = resp.status();
        if !status.is_success() && status != StatusCode::PARTIAL_CONTENT {
            return Err(StructuredError::http_status(
                status.as_u16(),
                format!("GET probe {} -> {status}", redact_url_for_logs(raw_url)),
            ));
        }
        Ok(extract_probe_from_response(
            &parsed_url,
            &resp,
            status == StatusCode::PARTIAL_CONTENT,
        ))
    }

    async fn launch_task(
        &self,
        task: DownloadTask,
        tx: EngineUpdateTx,
        is_resume: bool,
    ) -> Result<(), StructuredError> {
        let task_id = task.id.clone();
        let cancel_token = CancellationToken::new();
        let task_limiter = BandwidthLimiter::new(task.max_speed_bps);

        let handle = Arc::new(Mutex::new(ActiveHandle {
            cancel_token: cancel_token.clone(),
            mode: CancelMode::Pause,
            state: if is_resume {
                DownloadState::Resuming
            } else {
                DownloadState::Preparing
            },
            task_limiter: task_limiter.clone(),
        }));

        {
            let mut active = self.active.lock().await;
            if let Some(prev) = active.insert(task_id.clone(), handle.clone()) {
                prev.lock().await.cancel_token.cancel();
            }
        }

        let db = self.db.clone();
        let config_lock = self.config.clone();
        let global_limiter = self.global_limiter.clone();
        let active_map = self.active.clone();
        let client_cache = self.client_cache.clone();
        let host_limits = self.host_limits.clone();
        let is_ftp = task.url.trim().to_ascii_lowercase().starts_with("ftp://");

        tokio::spawn(async move {
            if is_ftp {
                let cfg = config_lock.read().await.clone();
                let res = crate::ftp::execute_ftp_download(
                    task,
                    tx.clone(),
                    cancel_token.clone(),
                    cfg.allow_local_targets,
                    global_limiter,
                    task_limiter,
                    cfg.mark_of_the_web,
                    cfg.use_server_timestamp,
                )
                .await;
                let mode = handle.lock().await.mode;
                active_map.lock().await.remove(&task_id);
                if cancel_token.is_cancelled() {
                    match mode {
                        CancelMode::Pause => {
                            let _ = tx.send(EngineUpdate::StateChanged {
                                task_id,
                                state: DownloadState::Paused,
                            });
                        }
                        CancelMode::Cancel => {
                            let _ = tx.send(EngineUpdate::Cancelled { task_id });
                        }
                    }
                } else if let Err(error) = res {
                    let _ = tx.send(EngineUpdate::Failed { task_id, error });
                }
                return;
            }

            let result = execute_http_download(
                task,
                is_resume,
                db,
                config_lock,
                global_limiter,
                task_limiter,
                cancel_token.clone(),
                handle.clone(),
                client_cache,
                host_limits,
                tx.clone(),
            )
            .await;

            let mode = handle.lock().await.mode;
            {
                let mut active = active_map.lock().await;
                active.remove(&task_id);
            }

            match result {
                Ok(outcome) => match outcome {
                    RunOutcome::Completed {
                        final_path,
                        total_size,
                        checksum_verified,
                    } => {
                        let _ = tx.send(EngineUpdate::Completed {
                            task_id,
                            final_path,
                            total_size,
                            checksum_verified,
                        });
                    }
                    RunOutcome::Paused => {
                        let _ = tx.send(EngineUpdate::StateChanged {
                            task_id,
                            state: DownloadState::Paused,
                        });
                    }
                    RunOutcome::Cancelled => {
                        let _ = tx.send(EngineUpdate::Cancelled { task_id });
                    }
                },
                Err(err) => {
                    if cancel_token.is_cancelled() {
                        match mode {
                            CancelMode::Pause => {
                                let _ = tx.send(EngineUpdate::StateChanged {
                                    task_id,
                                    state: DownloadState::Paused,
                                });
                            }
                            CancelMode::Cancel => {
                                let _ = tx.send(EngineUpdate::Cancelled { task_id });
                            }
                        }
                    } else {
                        let _ = tx.send(EngineUpdate::Failed {
                            task_id,
                            error: err,
                        });
                    }
                }
            }
        });

        Ok(())
    }
}

#[async_trait]
impl DownloadEngine for HttpEngine {
    fn capabilities(&self) -> EngineCapabilities {
        EngineCapabilities {
            supports_pause_resume: true,
            supports_multi_connection: true,
            supports_speed_limit: true,
            supports_upload_limit: false,
            supports_selective_files: false,
        }
    }

    async fn start(&self, task: DownloadTask, tx: EngineUpdateTx) -> Result<(), StructuredError> {
        self.launch_task(task, tx, false).await
    }

    async fn pause(&self, id: &str) -> Result<(), StructuredError> {
        let map = self.active.lock().await;
        if let Some(handle) = map.get(id) {
            let mut guard = handle.lock().await;
            guard.mode = CancelMode::Pause;
            guard.state = DownloadState::Pausing;
            guard.cancel_token.cancel();
        }
        Ok(())
    }

    async fn resume(&self, task: DownloadTask, tx: EngineUpdateTx) -> Result<(), StructuredError> {
        self.launch_task(task, tx, true).await
    }

    async fn cancel(&self, id: &str) -> Result<(), StructuredError> {
        let map = self.active.lock().await;
        if let Some(handle) = map.get(id) {
            let mut guard = handle.lock().await;
            guard.mode = CancelMode::Cancel;
            guard.state = DownloadState::Cancelled;
            guard.cancel_token.cancel();
        }
        Ok(())
    }

    async fn status(&self, id: &str) -> Result<DownloadState, StructuredError> {
        let map = self.active.lock().await;
        if let Some(handle) = map.get(id) {
            Ok(handle.lock().await.state)
        } else {
            Ok(DownloadState::Paused)
        }
    }
}

enum RunOutcome {
    Completed {
        final_path: PathBuf,
        total_size: u64,
        checksum_verified: Option<bool>,
    },
    Paused,
    Cancelled,
}

#[allow(clippy::too_many_arguments)]
async fn execute_http_download(
    mut task: DownloadTask,
    is_resume: bool,
    db: Database,
    config_lock: Arc<RwLock<HttpEngineConfig>>,
    global_limiter: BandwidthLimiter,
    task_limiter: BandwidthLimiter,
    cancel_token: CancellationToken,
    handle: Arc<Mutex<ActiveHandle>>,
    client_cache: ClientCache,
    host_limits: HostLimits,
    tx: EngineUpdateTx,
) -> Result<RunOutcome, StructuredError> {
    let cfg = config_lock.read().await.clone();
    let EngineMetadata::Http(mut meta) = task.metadata.clone() else {
        return Err(StructuredError::new(
            mdm_models::ErrorCategory::Internal,
            "Invalid metadata type for HTTP engine.",
            "Expected HttpTaskMetadata",
            "Recreate task.",
            false,
        ));
    };

    let _ = tx.send(EngineUpdate::StateChanged {
        task_id: task.id.clone(),
        state: if is_resume {
            DownloadState::Resuming
        } else {
            DownloadState::Preparing
        },
    });

    let (parsed_url, _) = validate_url(&task.url, cfg.allow_ftp, cfg.allow_local_targets)?;
    let client = get_or_build_client(&client_cache, &cfg, &meta).await?;
    let mut headers = build_request_headers(&cfg, &meta)?;

    // Probe server metadata so we know total_size, Accept-Ranges, ETag, Last-Modified.
    let probe = probe_with_client(&client, &parsed_url, &headers, cfg.allow_local_targets).await?;
    if let Ok(final_parsed) = url::Url::parse(&probe.final_url)
        && !same_origin(&parsed_url, &final_parsed)
    {
        headers.remove(AUTHORIZATION);
        headers.remove(COOKIE);
    }
    let partial_path = task.partial_path();

    if let Some(parent) = task.file_path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| map_io_error(&e, parent))?;
    }

    let mut segments = if is_resume {
        db.list_segments(&task.id).unwrap_or_default()
    } else {
        Vec::new()
    };

    // Validate resume compatibility using ETag / Last-Modified / Content-Length.
    let resume_compatible = is_resume
        && !segments.is_empty()
        && partial_path.exists()
        && match (task.total_size, probe.total_size) {
            (Some(old_len), Some(new_len)) => old_len == new_len,
            _ => false,
        }
        && validators_match(&meta, &probe);

    if !resume_compatible {
        segments.clear();
        if partial_path.exists() {
            let _ = tokio::fs::remove_file(&partial_path).await;
        }
        task.downloaded_size = 0;
    }

    meta.etag = probe.etag.clone();
    meta.last_modified = probe.last_modified.clone();
    meta.accept_ranges = probe.accept_ranges;
    meta.content_type = probe.content_type.clone();
    task.total_size = probe.total_size;
    task.metadata = EngineMetadata::Http(meta.clone());

    let _ = tx.send(EngineUpdate::MetadataUpdated {
        task_id: task.id.clone(),
        name: None,
        file_path: None,
        metadata: Box::new(task.metadata.clone()),
    });

    // Determine segment plan (honor existing multi-segment resume even if user lowered `connections`).
    let host_key = url::Url::parse(&probe.final_url)
        .ok()
        .and_then(|u| u.host_str().map(String::from))
        .unwrap_or_default();
    let requested_conns = host_limits
        .effective_limit(
            &host_key,
            task.connections.clamp(1, 32),
            cfg.max_connections_per_host,
        )
        .clamp(1, 32);
    let can_multi = probe.accept_ranges
        && probe
            .total_size
            .is_some_and(|sz| sz >= MIN_SEGMENT_SIZE * 2)
        && (requested_conns > 1 || segments.len() > 1);

    if segments.is_empty() {
        if can_multi {
            let total = probe.total_size.unwrap_or(0);
            segments = build_segments(&task.id, total, requested_conns);
        } else {
            let end_byte = probe.total_size.map(|s| s.saturating_sub(1)).unwrap_or(0);
            segments = vec![DownloadSegment {
                id: 0,
                task_id: task.id.clone(),
                segment_index: 0,
                start_byte: 0,
                end_byte,
                downloaded_bytes: 0,
                state: SegmentState::Pending,
            }];
        }
        let _ = db.replace_segments(&task.id, &segments);
    }

    // Prepare partial file.
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&partial_path)
        .map_err(|e| map_io_error(&e, &partial_path))?;

    if let Some(total) = probe.total_size
        && !resume_compatible
    {
        try_enable_sparse_file(&file);
        file.set_len(total)
            .map_err(|e| map_io_error(&e, &partial_path))?;
    }
    let shared_file = Arc::new(file);

    {
        let mut h = handle.lock().await;
        h.state = DownloadState::Downloading;
    }
    let _ = tx.send(EngineUpdate::StateChanged {
        task_id: task.id.clone(),
        state: DownloadState::Downloading,
    });

    let total_downloaded = Arc::new(AtomicU64::new(
        segments.iter().map(|s| s.downloaded_bytes).sum(),
    ));

    let work_table = WorkStealTable::new(
        segments
            .iter()
            .map(|s| (s.start_byte, s.end_byte, s.downloaded_bytes))
            .collect(),
    );
    let seg_states: Arc<Mutex<Vec<DownloadSegment>>> = Arc::new(Mutex::new(segments.clone()));

    let active_connections = if can_multi { segments.len() as u16 } else { 1 };
    let live_worker_count = Arc::new(AtomicU64::new(if can_multi {
        segments.len() as u64
    } else {
        1
    }));

    // Progress reporter task.
    let reporter_cancel = CancellationToken::new();
    let reporter_handle = {
        let task_id = task.id.clone();
        let total_size = probe.total_size;
        let total_downloaded = total_downloaded.clone();
        let work_table = work_table.clone();
        let seg_states = seg_states.clone();
        let tx = tx.clone();
        let db = db.clone();
        let rep_cancel = reporter_cancel.clone();
        let live_worker_count = live_worker_count.clone();
        tokio::spawn(async move {
            let mut last_bytes = total_downloaded.load(Ordering::Relaxed);
            let mut last_tick = Instant::now();
            let mut last_db_flush = Instant::now();
            let mut tick_count: u64 = 0;

            loop {
                tokio::select! {
                    _ = rep_cancel.cancelled() => break,
                    _ = tokio::time::sleep(Duration::from_millis(200)) => {}
                }
                tick_count += 1;
                let now = Instant::now();
                let dt = now.duration_since(last_tick).as_secs_f64().max(0.05);
                let current_bytes = total_downloaded.load(Ordering::Relaxed);
                let delta = current_bytes.saturating_sub(last_bytes);
                let speed_bps = (delta as f64 / dt) as u64;
                last_bytes = current_bytes;
                last_tick = now;

                let eta_seconds = total_size.and_then(|tot| {
                    if speed_bps > 0 && tot > current_bytes {
                        Some((tot - current_bytes) / speed_bps)
                    } else {
                        None
                    }
                });

                let _ = tx.send(EngineUpdate::Progress {
                    task_id: task_id.clone(),
                    downloaded_size: current_bytes,
                    total_size,
                    speed_bps,
                    upload_speed_bps: 0,
                    uploaded_size: 0,
                    eta_seconds,
                    connections: live_worker_count.load(Ordering::Relaxed).max(1) as u16,
                });

                if tick_count.is_multiple_of(3)
                    || now.duration_since(last_db_flush) >= Duration::from_secs(2)
                {
                    let mut snapshot = seg_states.lock().await;
                    work_table.sync_to_segments(&mut snapshot, &task_id, false);
                    let cloned = snapshot.clone();
                    drop(snapshot);
                    let _ = tx.send(EngineUpdate::SegmentsUpdated {
                        task_id: task_id.clone(),
                        segments: cloned.clone(),
                    });
                    if now.duration_since(last_db_flush) >= Duration::from_secs(2) {
                        let _ = db.replace_segments(&task_id, &cloned);
                        last_db_flush = now;
                    }
                }
            }
        })
    };

    // Execute segmented download (with live midpoint work-stealing) OR single-connection fallback.
    let download_res = if can_multi {
        let mut join_set = tokio::task::JoinSet::new();
        let fallback_trigger = CancellationToken::new();

        for (idx, seg) in segments.iter().cloned().enumerate() {
            if seg.downloaded_bytes >= seg.total_bytes() {
                continue;
            }
            let Some(initial_dyn) = work_table.get(idx) else {
                continue;
            };
            let client = client.clone();
            let url = probe.final_url.clone();
            let headers = headers.clone();
            let shared_file = shared_file.clone();
            let partial_path = partial_path.clone();
            let total_downloaded = total_downloaded.clone();
            let work_table = work_table.clone();
            let seg_states = seg_states.clone();
            let task_id_w = task.id.clone();
            let global_limiter = global_limiter.clone();
            let task_limiter = task_limiter.clone();
            let cancel = cancel_token.clone();
            let fallback = fallback_trigger.clone();
            let max_retries = task.max_retries.max(cfg.default_max_retries);
            let etag = meta.etag.clone();
            let allow_local = cfg.allow_local_targets;
            let host_limits = host_limits.clone();
            let host_key = host_key.clone();
            let live_worker_count = live_worker_count.clone();

            join_set.spawn(async move {
                let mut cur_dyn = initial_dyn;
                loop {
                    let res = download_segment_with_retries(
                        cur_dyn.clone(),
                        &client,
                        &url,
                        &headers,
                        etag.as_deref(),
                        shared_file.clone(),
                        &partial_path,
                        total_downloaded.clone(),
                        seg_states.clone(),
                        global_limiter.clone(),
                        task_limiter.clone(),
                        cancel.clone(),
                        fallback.clone(),
                        max_retries,
                        allow_local,
                        &host_limits,
                        &host_key,
                        active_connections,
                    )
                    .await;
                    match res {
                        Ok(SegmentResult::Done)
                            if !cancel.is_cancelled() && !fallback.is_cancelled() =>
                        {
                            // Work-stealing: split largest remaining active segment at midpoint!
                            if let Some(stolen) = work_table.steal_largest() {
                                let mut guard = seg_states.lock().await;
                                work_table.sync_to_segments(&mut guard, &task_id_w, false);
                                drop(guard);
                                cur_dyn = stolen;
                                continue;
                            }
                            live_worker_count.fetch_sub(1, Ordering::Relaxed);
                            return Ok(SegmentResult::Done);
                        }
                        other => {
                            live_worker_count.fetch_sub(1, Ordering::Relaxed);
                            return other;
                        }
                    }
                }
            });
        }

        let mut need_single_fallback = false;
        let mut first_err: Option<StructuredError> = None;

        while let Some(res) = join_set.join_next().await {
            match res {
                Ok(Ok(SegmentResult::Done)) => {}
                Ok(Ok(SegmentResult::FallbackToSingle)) => {
                    need_single_fallback = true;
                    fallback_trigger.cancel();
                }
                Ok(Err(e)) => {
                    if first_err.is_none() {
                        first_err = Some(e);
                    }
                    fallback_trigger.cancel();
                }
                Err(join_err) => {
                    if first_err.is_none() {
                        first_err = Some(StructuredError::new(
                            mdm_models::ErrorCategory::Internal,
                            "Segment worker panicked.",
                            join_err.to_string(),
                            "Retry download.",
                            true,
                        ));
                    }
                    fallback_trigger.cancel();
                }
            }
        }

        if need_single_fallback && first_err.is_none() && !cancel_token.is_cancelled() {
            // Stop the multi-segment reporter BEFORE switching to single-stream so
            // stale segment rows cannot overwrite the single-stream record.
            reporter_cancel.cancel();
            let _ = tx.send(EngineUpdate::LogEvent {
                task_id: task.id.clone(),
                event_type: "fallback".to_string(),
                message: "Server ignored Range request; falling back to single-connection stream."
                    .to_string(),
            });
            total_downloaded.store(0, Ordering::Relaxed);
            let _ = shared_file.set_len(0);
            let single_seg = vec![DownloadSegment {
                id: 0,
                task_id: task.id.clone(),
                segment_index: 0,
                start_byte: 0,
                end_byte: probe.total_size.map(|s| s.saturating_sub(1)).unwrap_or(0),
                downloaded_bytes: 0,
                state: SegmentState::Downloading,
            }];
            {
                let mut guard = seg_states.lock().await;
                *guard = single_seg.clone();
            }
            let _ = db.replace_segments(&task.id, &single_seg);
            download_single_stream(
                &client,
                &probe.final_url,
                &headers,
                shared_file.clone(),
                &partial_path,
                probe.total_size,
                total_downloaded.clone(),
                global_limiter.clone(),
                task_limiter.clone(),
                cancel_token.clone(),
                task.max_retries.max(cfg.default_max_retries),
                cfg.allow_local_targets,
            )
            .await
        } else if let Some(err) = first_err {
            Err(err)
        } else {
            Ok(())
        }
    } else {
        download_single_stream(
            &client,
            &probe.final_url,
            &headers,
            shared_file.clone(),
            &partial_path,
            probe.total_size,
            total_downloaded.clone(),
            global_limiter.clone(),
            task_limiter.clone(),
            cancel_token.clone(),
            task.max_retries.max(cfg.default_max_retries),
            cfg.allow_local_targets,
        )
        .await
    };

    reporter_cancel.cancel();
    let _ = reporter_handle.await;

    // Persist final segment progress (including dynamically stolen segments) on exit/pause.
    {
        let mut snapshot = seg_states.lock().await;
        if can_multi {
            work_table.sync_to_segments(&mut snapshot, &task.id, cancel_token.is_cancelled());
        } else if cancel_token.is_cancelled() {
            for seg in snapshot.iter_mut() {
                if seg.state == SegmentState::Downloading {
                    seg.state = SegmentState::Paused;
                }
            }
        }
        let cloned = snapshot.clone();
        drop(snapshot);
        let _ = db.replace_segments(&task.id, &cloned);
        let _ = tx.send(EngineUpdate::SegmentsUpdated {
            task_id: task.id.clone(),
            segments: cloned,
        });
    }

    drop(shared_file);

    if cancel_token.is_cancelled() {
        let mode = handle.lock().await.mode;
        if mode == CancelMode::Cancel {
            let _ = tokio::fs::remove_file(&partial_path).await;
            return Ok(RunOutcome::Cancelled);
        }
        return Ok(RunOutcome::Paused);
    }

    download_res?;

    // Verification phase (PRD Section 6.6).
    let _ = tx.send(EngineUpdate::StateChanged {
        task_id: task.id.clone(),
        state: DownloadState::Verifying,
    });

    let actual_size = tokio::fs::metadata(&partial_path)
        .await
        .map_err(|e| map_io_error(&e, &partial_path))?
        .len();

    if let Some(expected) = probe.total_size
        && actual_size != expected
    {
        return Err(StructuredError::integrity_failure(format!(
            "Downloaded size ({actual_size} bytes) does not match expected size ({expected} bytes)."
        )));
    }

    let checksum_verified = if let Some(expected_hex) = task.checksum_sha256.as_deref() {
        let expected_clean = expected_hex.trim();
        if !expected_clean.is_empty() {
            let verify_path = partial_path.clone();
            let expected_owned = expected_clean.to_string();
            let res = tokio::task::spawn_blocking(move || {
                crate::checksum::verify_file_checksum(&verify_path, &expected_owned)
            })
            .await
            .map_err(|e| StructuredError::integrity_failure(format!("Checksum worker error: {e}")))?
            .map_err(|e| StructuredError::integrity_failure(format!("Checksum failed: {e}")))?;
            let (ok, actual_hex, algo) = res;
            if !ok {
                return Err(StructuredError::integrity_failure(format!(
                    "{} mismatch: expected {expected_clean}, got {actual_hex}.",
                    algo.label()
                )));
            }
            Some(true)
        } else {
            None
        }
    } else {
        None
    };

    // Atomic replace from .mdm-partial to final destination (with brief retry for Windows AV scanners).
    if partial_path != task.file_path {
        let mut rename_err = None;
        for attempt in 0..5 {
            match crate::process::atomic_replace_file(&partial_path, &task.file_path) {
                Ok(()) => {
                    rename_err = None;
                    break;
                }
                Err(e) => {
                    rename_err = Some(e);
                    if attempt < 4 {
                        tokio::time::sleep(Duration::from_millis(80)).await;
                    }
                }
            }
        }
        if let Some(e) = rename_err {
            return Err(map_io_error(&e, &task.file_path));
        }
    }

    // Apply Windows Mark of the Web (`Zone.Identifier` ADS) if enabled.
    if cfg.mark_of_the_web {
        crate::postprocess::write_mark_of_the_web(
            &task.file_path,
            &probe.final_url,
            meta.referer.as_deref(),
        );
    }

    // Preserve server Last-Modified timestamp if requested.
    let preserve_ts = meta
        .preserve_server_timestamp
        .unwrap_or(cfg.use_server_timestamp);
    if preserve_ts && let Some(ref lm) = meta.last_modified {
        crate::postprocess::apply_server_timestamp(&task.file_path, lm);
    }

    Ok(RunOutcome::Completed {
        final_path: task.file_path,
        total_size: actual_size,
        checksum_verified,
    })
}

enum SegmentResult {
    Done,
    FallbackToSingle,
}

#[allow(clippy::too_many_arguments)]
async fn download_segment_with_retries(
    dyn_seg: Arc<work_steal::DynamicSegment>,
    client: &Client,
    url: &str,
    base_headers: &HeaderMap,
    etag: Option<&str>,
    shared_file: Arc<File>,
    partial_path: &Path,
    total_downloaded: Arc<AtomicU64>,
    seg_states: Arc<Mutex<Vec<DownloadSegment>>>,
    global_limiter: BandwidthLimiter,
    task_limiter: BandwidthLimiter,
    cancel: CancellationToken,
    fallback: CancellationToken,
    max_retries: u32,
    allow_local: bool,
    host_limits: &HostLimits,
    host_key: &str,
    active_conns: u16,
) -> Result<SegmentResult, StructuredError> {
    let idx = dyn_seg.index as usize;
    let parsed_url =
        url::Url::parse(url).map_err(|e| StructuredError::invalid_url(e.to_string()))?;
    let mut attempt = 0_u32;
    loop {
        if cancel.is_cancelled() || fallback.is_cancelled() {
            return Ok(SegmentResult::Done);
        }
        let already = dyn_seg.downloaded.load(Ordering::Relaxed);
        let cur_start = dyn_seg.start.saturating_add(already);
        let seg_end = dyn_seg.end.load(Ordering::Relaxed);
        if cur_start > seg_end {
            set_segment_state(&seg_states, idx, SegmentState::Completed).await;
            return Ok(SegmentResult::Done);
        }

        set_segment_state(&seg_states, idx, SegmentState::Downloading).await;

        let mut req_headers = base_headers.clone();
        let range_val = format!("bytes={cur_start}-{seg_end}");
        if let Ok(hv) = HeaderValue::from_str(&range_val) {
            req_headers.insert(RANGE, hv);
        }
        if let Some(tag) = etag
            && !is_weak_etag(tag)
            && let Ok(hv) = HeaderValue::from_str(tag)
        {
            req_headers.insert(IF_RANGE, hv);
        }

        let resp_res = tokio::select! {
            _ = cancel.cancelled() => return Ok(SegmentResult::Done),
            _ = fallback.cancelled() => return Ok(SegmentResult::Done),
            r = send_with_safe_redirects(
                client,
                reqwest::Method::GET,
                &parsed_url,
                &req_headers,
                allow_local,
                Some(&cancel),
            ) => r,
        };

        let resp = match resp_res {
            Ok(r) => r,
            Err(err) => {
                if err.retryable && attempt < max_retries {
                    attempt += 1;
                    if !retry_backoff(attempt, &cancel, Some(&fallback)).await {
                        return Ok(SegmentResult::Done);
                    }
                    continue;
                }
                set_segment_state(&seg_states, idx, SegmentState::Failed).await;
                return Err(err);
            }
        };

        let status = resp.status();
        if status == StatusCode::OK {
            // Server ignored Range header! Fall back cleanly to single-connection streaming.
            return Ok(SegmentResult::FallbackToSingle);
        }
        if status != StatusCode::PARTIAL_CONTENT {
            // Record adaptive per-host connection limit on throttling/rejection responses.
            if matches!(
                status,
                StatusCode::TOO_MANY_REQUESTS
                    | StatusCode::SERVICE_UNAVAILABLE
                    | StatusCode::FORBIDDEN
            ) {
                host_limits.record_rejection(host_key, active_conns.saturating_sub(1).max(1));
            }
            let err = StructuredError::http_status(
                status.as_u16(),
                format!("Segment {idx} received HTTP {status}"),
            );
            if err.retryable && attempt < max_retries {
                attempt += 1;
                if !retry_backoff(attempt, &cancel, Some(&fallback)).await {
                    return Ok(SegmentResult::Done);
                }
                continue;
            }
            set_segment_state(&seg_states, idx, SegmentState::Failed).await;
            return Err(err);
        }

        // Validate Content-Range matches requested start offset!
        if let Some(cr) = resp
            .headers()
            .get(CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
        {
            if !validate_content_range(cr, cur_start) {
                return Ok(SegmentResult::FallbackToSingle);
            }
        } else {
            return Ok(SegmentResult::FallbackToSingle);
        }

        let mut stream = resp.bytes_stream();
        let mut write_offset = cur_start;
        let mut stream_err: Option<StructuredError> = None;
        let mut write_buf: Vec<u8> = Vec::with_capacity(WRITE_BUFFER_BYTES);
        let mut buf_start_offset = write_offset;

        loop {
            let next_chunk = tokio::select! {
                _ = cancel.cancelled() => {
                    let _ = flush_write_buf(&shared_file, partial_path, &mut buf_start_offset, &mut write_buf, Some(&dyn_seg.downloaded), &total_downloaded).await;
                    return Ok(SegmentResult::Done);
                }
                _ = fallback.cancelled() => {
                    return Ok(SegmentResult::Done);
                }
                c = stream.next() => c,
            };
            let Some(chunk_res) = next_chunk else {
                break;
            };
            let chunk = match chunk_res {
                Ok(b) => b,
                Err(e) => {
                    stream_err = Some(map_reqwest_error(e));
                    break;
                }
            };
            // Re-read live atomic end bound so work-stealing shrinks stop cleanly!
            let max_end = dyn_seg.end.load(Ordering::Relaxed);
            if write_offset > max_end {
                break;
            }
            let remaining = (max_end - write_offset + 1) as usize;
            let to_write = chunk.len().min(remaining);
            if to_write == 0 {
                break;
            }

            tokio::select! {
                _ = cancel.cancelled() => {
                    let _ = flush_write_buf(&shared_file, partial_path, &mut buf_start_offset, &mut write_buf, Some(&dyn_seg.downloaded), &total_downloaded).await;
                    return Ok(SegmentResult::Done);
                }
                _ = fallback.cancelled() => return Ok(SegmentResult::Done),
                _ = async {
                    task_limiter.acquire(to_write).await;
                    global_limiter.acquire(to_write).await;
                } => {}
            }

            write_buf.extend_from_slice(&chunk[..to_write]);
            write_offset += to_write as u64;

            if write_buf.len() >= WRITE_BUFFER_BYTES
                && let Err(err) = flush_write_buf(
                    &shared_file,
                    partial_path,
                    &mut buf_start_offset,
                    &mut write_buf,
                    Some(&dyn_seg.downloaded),
                    &total_downloaded,
                )
                .await
            {
                set_segment_state(&seg_states, idx, SegmentState::Failed).await;
                return Err(err);
            }
        }

        if let Err(err) = flush_write_buf(
            &shared_file,
            partial_path,
            &mut buf_start_offset,
            &mut write_buf,
            Some(&dyn_seg.downloaded),
            &total_downloaded,
        )
        .await
        {
            set_segment_state(&seg_states, idx, SegmentState::Failed).await;
            return Err(err);
        }

        if let Some(err) = stream_err {
            if err.retryable && attempt < max_retries {
                attempt += 1;
                if !retry_backoff(attempt, &cancel, Some(&fallback)).await {
                    return Ok(SegmentResult::Done);
                }
                continue;
            }
            set_segment_state(&seg_states, idx, SegmentState::Failed).await;
            return Err(err);
        }

        let live_end = dyn_seg.end.load(Ordering::Relaxed);
        let live_total = if live_end >= dyn_seg.start {
            live_end.saturating_sub(dyn_seg.start).saturating_add(1)
        } else {
            0
        };
        let downloaded_so_far = dyn_seg.downloaded.load(Ordering::Relaxed);
        if downloaded_so_far >= live_total {
            set_segment_state(&seg_states, idx, SegmentState::Completed).await;
            return Ok(SegmentResult::Done);
        }
        if attempt < max_retries {
            attempt += 1;
            if !retry_backoff(attempt, &cancel, Some(&fallback)).await {
                return Ok(SegmentResult::Done);
            }
            continue;
        }
        set_segment_state(&seg_states, idx, SegmentState::Failed).await;
        return Err(StructuredError::network_unavailable(format!(
            "Segment {idx} ended prematurely ({downloaded_so_far}/{live_total} bytes).",
        )));
    }
}

#[allow(clippy::too_many_arguments)]
async fn download_single_stream(
    client: &Client,
    url: &str,
    base_headers: &HeaderMap,
    shared_file: Arc<File>,
    partial_path: &Path,
    expected_size: Option<u64>,
    total_downloaded: Arc<AtomicU64>,
    global_limiter: BandwidthLimiter,
    task_limiter: BandwidthLimiter,
    cancel: CancellationToken,
    max_retries: u32,
    allow_local: bool,
) -> Result<(), StructuredError> {
    let parsed_url =
        url::Url::parse(url).map_err(|e| StructuredError::invalid_url(e.to_string()))?;
    let mut attempt = 0_u32;
    loop {
        if cancel.is_cancelled() {
            return Ok(());
        }
        let resp_res = tokio::select! {
            _ = cancel.cancelled() => return Ok(()),
            r = send_with_safe_redirects(
                client,
                reqwest::Method::GET,
                &parsed_url,
                base_headers,
                allow_local,
                Some(&cancel),
            ) => r,
        };
        let resp = match resp_res {
            Ok(r) => r,
            Err(err) => {
                if err.retryable && attempt < max_retries {
                    attempt += 1;
                    if !retry_backoff(attempt, &cancel, None).await {
                        return Ok(());
                    }
                    continue;
                }
                return Err(err);
            }
        };
        let status = resp.status();
        if !status.is_success() {
            let err = StructuredError::http_status(
                status.as_u16(),
                format!("HTTP {status} from {}", redact_url_for_logs(url)),
            );
            if err.retryable && attempt < max_retries {
                attempt += 1;
                if !retry_backoff(attempt, &cancel, None).await {
                    return Ok(());
                }
                continue;
            }
            return Err(err);
        }

        total_downloaded.store(0, Ordering::Relaxed);
        let _ = shared_file.set_len(0);
        let mut offset = 0_u64;
        let mut stream = resp.bytes_stream();
        let mut stream_err: Option<StructuredError> = None;
        let mut write_buf: Vec<u8> = Vec::with_capacity(WRITE_BUFFER_BYTES);
        let mut buf_start_offset = 0_u64;

        loop {
            let next_chunk = tokio::select! {
                _ = cancel.cancelled() => {
                    let _ = flush_write_buf(&shared_file, partial_path, &mut buf_start_offset, &mut write_buf, None, &total_downloaded).await;
                    return Ok(());
                }
                c = stream.next() => c,
            };
            let Some(chunk_res) = next_chunk else {
                break;
            };
            let chunk = match chunk_res {
                Ok(b) => b,
                Err(e) => {
                    stream_err = Some(map_reqwest_error(e));
                    break;
                }
            };

            let len = chunk.len();
            tokio::select! {
                _ = cancel.cancelled() => {
                    let _ = flush_write_buf(&shared_file, partial_path, &mut buf_start_offset, &mut write_buf, None, &total_downloaded).await;
                    return Ok(());
                }
                _ = async {
                    task_limiter.acquire(len).await;
                    global_limiter.acquire(len).await;
                } => {}
            }

            write_buf.extend_from_slice(&chunk);
            offset += len as u64;

            if write_buf.len() >= WRITE_BUFFER_BYTES {
                flush_write_buf(
                    &shared_file,
                    partial_path,
                    &mut buf_start_offset,
                    &mut write_buf,
                    None,
                    &total_downloaded,
                )
                .await?;
            }
        }

        flush_write_buf(
            &shared_file,
            partial_path,
            &mut buf_start_offset,
            &mut write_buf,
            None,
            &total_downloaded,
        )
        .await?;

        if let Some(err) = stream_err {
            if err.retryable && attempt < max_retries {
                attempt += 1;
                if !retry_backoff(attempt, &cancel, None).await {
                    return Ok(());
                }
                continue;
            }
            return Err(err);
        }
        if let Some(exp) = expected_size
            && offset < exp
        {
            if attempt < max_retries {
                attempt += 1;
                if !retry_backoff(attempt, &cancel, None).await {
                    return Ok(());
                }
                continue;
            }
            return Err(StructuredError::network_unavailable(format!(
                "Download stream ended prematurely at {offset}/{exp} bytes."
            )));
        }
        return Ok(());
    }
}

async fn flush_write_buf(
    shared_file: &Arc<File>,
    partial_path: &Path,
    buf_start_offset: &mut u64,
    write_buf: &mut Vec<u8>,
    seg_atom: Option<&Arc<AtomicU64>>,
    total_downloaded: &Arc<AtomicU64>,
) -> Result<(), StructuredError> {
    if write_buf.is_empty() {
        return Ok(());
    }
    let len = write_buf.len() as u64;
    let data = std::mem::take(write_buf);
    let file_clone = shared_file.clone();
    let offset = *buf_start_offset;
    let (write_res, mut reused) = tokio::task::spawn_blocking(move || {
        let res = write_at(&file_clone, offset, &data);
        (res, data)
    })
    .await
    .map_err(|e| {
        StructuredError::new(
            mdm_models::ErrorCategory::Internal,
            "Disk write task failed.",
            e.to_string(),
            "Retry download.",
            true,
        )
    })?;
    reused.clear();
    *write_buf = reused;
    if let Err(io_err) = write_res {
        return Err(map_io_error(&io_err, partial_path));
    }
    *buf_start_offset += len;
    if let Some(atom) = seg_atom {
        atom.fetch_add(len, Ordering::Relaxed);
    }
    total_downloaded.fetch_add(len, Ordering::Relaxed);
    Ok(())
}

async fn set_segment_state(
    seg_states: &Arc<Mutex<Vec<DownloadSegment>>>,
    idx: usize,
    state: SegmentState,
) {
    let mut guard = seg_states.lock().await;
    if let Some(s) = guard.get_mut(idx) {
        s.state = state;
    }
}

fn write_at(file: &File, mut offset: u64, mut data: &[u8]) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        while !data.is_empty() {
            let written = file.seek_write(data, offset)?;
            if written == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "seek_write wrote 0 bytes",
                ));
            }
            offset += written as u64;
            data = &data[written..];
        }
        Ok(())
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        while !data.is_empty() {
            let written = file.write_at(data, offset)?;
            if written == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "write_at wrote 0 bytes",
                ));
            }
            offset += written as u64;
            data = &data[written..];
        }
        Ok(())
    }
}

fn build_segments(task_id: &str, total_size: u64, requested_conns: u16) -> Vec<DownloadSegment> {
    let max_by_size = (total_size / MIN_SEGMENT_SIZE).max(1) as u16;
    let count = requested_conns.min(max_by_size).max(1);
    let chunk = total_size / count as u64;
    let mut out = Vec::with_capacity(count as usize);

    for i in 0..count {
        let start = i as u64 * chunk;
        let end = if i == count - 1 {
            total_size - 1
        } else {
            (i as u64 + 1) * chunk - 1
        };
        out.push(DownloadSegment {
            id: 0,
            task_id: task_id.to_string(),
            segment_index: i,
            start_byte: start,
            end_byte: end,
            downloaded_bytes: 0,
            state: SegmentState::Pending,
        });
    }
    out
}

fn validate_content_range(header: &str, expected_start: u64) -> bool {
    let trimmed = header.trim();
    let Some(rest) = trimmed.strip_prefix("bytes ") else {
        return false;
    };
    let Some((range_part, total_str)) = rest.split_once('/') else {
        return false;
    };
    let Some((start_str, end_str)) = range_part.split_once('-') else {
        return false;
    };
    let Ok(start) = start_str.trim().parse::<u64>() else {
        return false;
    };
    let Ok(end) = end_str.trim().parse::<u64>() else {
        return false;
    };
    if start != expected_start || end < start {
        return false;
    }
    if total_str.trim() != "*"
        && let Ok(total) = total_str.trim().parse::<u64>()
        && end >= total
    {
        return false;
    }
    true
}

#[cfg(windows)]
fn try_enable_sparse_file(file: &File) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::FSCTL_SET_SPARSE;

    let mut bytes_returned: u32 = 0;
    // SAFETY: `file.as_raw_handle()` is a valid open file handle for the duration of this call;
    // FSCTL_SET_SPARSE takes no input or output buffers.
    unsafe {
        let _ = DeviceIoControl(
            file.as_raw_handle(),
            FSCTL_SET_SPARSE,
            std::ptr::null(),
            0,
            std::ptr::null_mut(),
            0,
            &mut bytes_returned,
            std::ptr::null_mut(),
        );
    }
}

#[cfg(not(windows))]
fn try_enable_sparse_file(_file: &File) {}

fn is_weak_etag(tag: &str) -> bool {
    let t = tag.trim();
    t.starts_with("W/") || t.starts_with("w/")
}

fn validators_match(old: &HttpTaskMetadata, probe: &ProbeResult) -> bool {
    if old.etag.is_some() || probe.etag.is_some() {
        return match (&old.etag, &probe.etag) {
            (Some(a), Some(b)) => !is_weak_etag(a) && !is_weak_etag(b) && a == b,
            _ => false,
        };
    }
    if old.last_modified.is_some() || probe.last_modified.is_some() {
        return match (&old.last_modified, &probe.last_modified) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        };
    }
    false
}

async fn probe_with_client(
    client: &Client,
    url: &url::Url,
    headers: &HeaderMap,
    allow_local: bool,
) -> Result<ProbeResult, StructuredError> {
    if let Ok(resp) = send_with_safe_redirects(
        client,
        reqwest::Method::HEAD,
        url,
        headers,
        allow_local,
        None,
    )
    .await
        && resp.status().is_success()
    {
        let probe = extract_probe_from_response(url, &resp, false);
        // Many dynamic servers (e.g. HTML pages) return `Content-Length: 0` on HEAD.
        // Only trust HEAD directly if it reports a positive size or explicit Accept-Ranges.
        if probe.total_size.is_some_and(|sz| sz > 0) {
            return Ok(probe);
        }
    }

    let mut range_headers = headers.clone();
    range_headers.insert(RANGE, HeaderValue::from_static("bytes=0-0"));
    let resp = send_with_safe_redirects(
        client,
        reqwest::Method::GET,
        url,
        &range_headers,
        allow_local,
        None,
    )
    .await?;
    let status = resp.status();
    if !status.is_success() && status != StatusCode::PARTIAL_CONTENT {
        return Err(StructuredError::http_status(
            status.as_u16(),
            format!(
                "HTTP {status} probing {}",
                redact_url_for_logs(url.as_str())
            ),
        ));
    }
    Ok(extract_probe_from_response(
        url,
        &resp,
        status == StatusCode::PARTIAL_CONTENT,
    ))
}

fn extract_probe_from_response(
    requested_url: &url::Url,
    resp: &reqwest::Response,
    is_partial: bool,
) -> ProbeResult {
    let headers = resp.headers();
    let final_url = resp.url().clone();

    let content_type = headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());

    let total_size = if is_partial {
        headers
            .get(CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .and_then(|cr| {
                cr.rsplit_once('/')
                    .and_then(|(_, tot)| tot.trim().parse::<u64>().ok())
            })
    } else {
        // Preserve `Content-Length: 0` so legitimate empty files do not fail with HTTP 416.
        headers
            .get(CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok())
    };

    let accept_ranges = (is_partial && total_size.is_some())
        || headers
            .get("accept-ranges")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|s| s.to_ascii_lowercase().contains("bytes"));

    let etag = headers
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let last_modified = headers
        .get(LAST_MODIFIED)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());

    let filename = headers
        .get(CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .and_then(parse_content_disposition_filename)
        .unwrap_or_else(|| infer_filename_from_url(&final_url, content_type.as_deref()));

    let _ = requested_url;

    ProbeResult {
        final_url: final_url.to_string(),
        filename,
        total_size,
        accept_ranges,
        etag,
        last_modified,
        content_type,
    }
}

fn same_origin(a: &url::Url, b: &url::Url) -> bool {
    a.scheme().eq_ignore_ascii_case(b.scheme())
        && a.host_str()
            .zip(b.host_str())
            .is_some_and(|(ha, hb)| ha.eq_ignore_ascii_case(hb))
        && a.port_or_known_default() == b.port_or_known_default()
}

/// Sends an HTTP request while manually handling redirects up to 10 hops, validating each
/// redirect target against SSRF rules and stripping sensitive `Cookie`/`Authorization` headers
/// if a redirect crosses origins.
async fn send_with_safe_redirects(
    client: &Client,
    initial_method: reqwest::Method,
    initial_url: &url::Url,
    base_headers: &HeaderMap,
    allow_local: bool,
    cancel: Option<&CancellationToken>,
) -> Result<reqwest::Response, StructuredError> {
    let mut current_url = initial_url.clone();
    let mut current_method = initial_method;
    let mut current_headers = base_headers.clone();

    for hop in 0..=10 {
        let send_fut = client
            .request(current_method.clone(), current_url.clone())
            .headers(current_headers.clone())
            .send();

        let resp = if let Some(tok) = cancel {
            tokio::select! {
                _ = tok.cancelled() => return Err(StructuredError::new(
                    mdm_models::ErrorCategory::Cancelled,
                    "Download cancelled.",
                    "Cancelled during request.",
                    "Resume or retry download.",
                    false,
                )),
                r = send_fut => r.map_err(map_reqwest_error)?,
            }
        } else {
            send_fut.await.map_err(map_reqwest_error)?
        };

        let status = resp.status();
        if !status.is_redirection() {
            return Ok(resp);
        }
        if hop == 10 {
            return Err(StructuredError::security_violation(
                "Too many HTTP redirects (exceeded 10 hops).",
            ));
        }
        let Some(loc) = resp
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
        else {
            return Ok(resp);
        };
        let next_url = current_url.join(loc).map_err(|e| {
            StructuredError::security_violation(format!("Invalid redirect Location URL: {e}"))
        })?;
        validate_redirect_url(&next_url, allow_local)?;

        if !same_origin(initial_url, &next_url) {
            current_headers.remove(AUTHORIZATION);
            current_headers.remove(COOKIE);
        }
        if status == StatusCode::SEE_OTHER
            || ((status == StatusCode::MOVED_PERMANENTLY || status == StatusCode::FOUND)
                && current_method != reqwest::Method::HEAD)
        {
            current_method = reqwest::Method::GET;
        }
        current_url = next_url;
    }

    Err(StructuredError::security_violation(
        "Too many HTTP redirects",
    ))
}

async fn get_or_build_client(
    cache: &ClientCache,
    cfg: &HttpEngineConfig,
    meta: &HttpTaskMetadata,
) -> Result<Client, StructuredError> {
    let key = ClientCacheKey::from_cfg_and_meta(cfg, meta);
    {
        let guard = cache.read().await;
        if let Some((cached_key, client)) = guard.as_ref()
            && *cached_key == key
        {
            return Ok(client.clone());
        }
    }
    let client = build_client(cfg, meta)?;
    // Cache the default/global-config client without letting one-off per-task overrides churn it.
    let is_task_override = meta
        .proxy_url
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());
    if !is_task_override {
        *cache.write().await = Some((key, client.clone()));
    }
    Ok(client)
}

fn build_client(
    cfg: &HttpEngineConfig,
    meta: &HttpTaskMetadata,
) -> Result<Client, StructuredError> {
    let allow_local = cfg.allow_local_targets;

    let mut builder = Client::builder()
        .connect_timeout(Duration::from_secs(
            meta.connect_timeout_secs
                .unwrap_or(cfg.connect_timeout_secs),
        ))
        .read_timeout(Duration::from_secs(
            meta.read_timeout_secs.unwrap_or(cfg.read_timeout_secs),
        ))
        .redirect(redirect::Policy::none())
        // Always enforce TLS validation per PRD Section 6.5 unless explicitly overridden.
        .danger_accept_invalid_certs(!cfg.verify_tls);

    let eff_http = meta.http_version.unwrap_or(cfg.http_version);
    if eff_http == mdm_models::HttpVersionMode::Http1PerWorker {
        builder = builder.http1_only();
    }

    let task_proxy = meta.proxy_url.as_deref().filter(|s| !s.trim().is_empty());
    let global_proxy = cfg.proxy_url.as_deref().filter(|s| !s.trim().is_empty());
    let using_global_proxy = task_proxy.is_none() && global_proxy.is_some();
    let effective_proxy = task_proxy.or(global_proxy);

    if let Some(proxy_str) = effective_proxy {
        let parsed_proxy = url::Url::parse(proxy_str.trim()).map_err(|e| {
            StructuredError::invalid_url(format!(
                "Invalid proxy URL '{}': {e}",
                redact_url_for_logs(proxy_str)
            ))
        })?;
        let scheme = parsed_proxy.scheme().to_ascii_lowercase();
        if !matches!(scheme.as_str(), "http" | "https" | "socks5" | "socks5h") {
            return Err(StructuredError::invalid_url(format!(
                "Unsupported proxy scheme '{scheme}'."
            )));
        }
        let mut proxy = Proxy::all(proxy_str.trim()).map_err(|e| {
            StructuredError::invalid_url(format!(
                "Invalid proxy URL '{}': {e}",
                redact_url_for_logs(proxy_str)
            ))
        })?;
        // Never leak global proxy credentials to a per-task override proxy URL.
        if using_global_proxy
            && let (Some(u), Some(p)) = (&cfg.proxy_username, &cfg.proxy_password)
            && !u.is_empty()
        {
            proxy = proxy.basic_auth(u, p);
        }
        builder = builder.proxy(proxy);
    } else {
        if allow_local {
            builder = builder.no_proxy();
        } else {
            builder = builder.dns_resolver(Arc::new(SafeDnsResolver));
        }
    }

    builder.build().map_err(|e| {
        StructuredError::new(
            mdm_models::ErrorCategory::Internal,
            "Failed to initialize HTTP client.",
            e.to_string(),
            "Check proxy and network settings.",
            false,
        )
    })
}

fn build_request_headers(
    cfg: &HttpEngineConfig,
    meta: &HttpTaskMetadata,
) -> Result<HeaderMap, StructuredError> {
    let mut headers = HeaderMap::new();
    let ua = meta
        .user_agent
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&cfg.user_agent);
    if let Ok(hv) = HeaderValue::from_str(ua) {
        headers.insert(USER_AGENT, hv);
    }
    if let Some(ref referer) = meta.referer
        && !referer.trim().is_empty()
        && let Ok(hv) = HeaderValue::from_str(referer)
    {
        headers.insert(REFERER, hv);
    }
    if let Some(ref protected_cookie) = meta.cookies_protected
        && !protected_cookie.is_empty()
    {
        let plain = unprotect_secret(protected_cookie).map_err(|e| {
            StructuredError::new(
                mdm_models::ErrorCategory::AuthenticationFailure,
                "Failed to decrypt stored cookies for this download.",
                e.to_string(),
                "Re-enter the cookies or refresh the download link.",
                false,
            )
        })?;
        if let Ok(hv) = HeaderValue::from_str(&plain) {
            headers.insert(COOKIE, hv);
        }
    }
    if let Some(ref protected_auth) = meta.auth_header_protected
        && !protected_auth.is_empty()
    {
        let plain = unprotect_secret(protected_auth).map_err(|e| {
            StructuredError::new(
                mdm_models::ErrorCategory::AuthenticationFailure,
                "Failed to decrypt stored authorization header.",
                e.to_string(),
                "Re-enter credentials or refresh the download link.",
                false,
            )
        })?;
        if let Ok(hv) = HeaderValue::from_str(&plain) {
            headers.insert(AUTHORIZATION, hv);
        }
    } else if let Some(ref user) = meta.auth_username
        && !user.is_empty()
    {
        let pass = match meta.auth_password_protected.as_deref() {
            Some(p) if !p.is_empty() => unprotect_secret(p).map_err(|e| {
                StructuredError::new(
                    mdm_models::ErrorCategory::AuthenticationFailure,
                    "Failed to decrypt stored password.",
                    e.to_string(),
                    "Re-enter authentication password and retry.",
                    false,
                )
            })?,
            _ => String::new(),
        };
        use base64::Engine;
        let encoded = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pass}"));
        if let Ok(hv) = HeaderValue::from_str(&format!("Basic {encoded}")) {
            headers.insert(AUTHORIZATION, hv);
        }
    }

    for (k, v) in &meta.custom_headers {
        if k.contains(['\r', '\n']) || v.contains(['\r', '\n']) {
            return Err(StructuredError::invalid_url(
                "Custom HTTP header contains invalid newline characters.",
            ));
        }
        let name = HeaderName::from_bytes(k.as_bytes()).map_err(|e| {
            StructuredError::invalid_url(format!("Invalid custom header name '{k}': {e}"))
        })?;
        // Never allow custom_headers to silently overwrite decrypted Authorization/Cookie headers.
        if (name == AUTHORIZATION || name == COOKIE) && headers.contains_key(&name) {
            tracing::warn!(header = %name, "Skipped custom header that would override stored credentials");
            continue;
        }
        let val = HeaderValue::from_str(v).map_err(|e| {
            StructuredError::invalid_url(format!("Invalid value for custom header '{k}': {e}"))
        })?;
        headers.insert(name, val);
    }
    Ok(headers)
}

#[allow(dead_code)]
async fn compute_sha256(path: &Path) -> Result<String, StructuredError> {
    let p = path.to_path_buf();
    tokio::task::spawn_blocking(move || crate::process::sha256_file(&p))
        .await
        .map_err(|e| StructuredError::integrity_failure(e.to_string()))?
        .map_err(|e| StructuredError::integrity_failure(e.to_string()))
}

fn map_reqwest_error(err: reqwest::Error) -> StructuredError {
    if err.is_timeout() {
        StructuredError::timeout(err.to_string())
    } else if err.is_redirect() {
        StructuredError::security_violation(err.to_string())
    } else {
        StructuredError::network_unavailable(err.to_string())
    }
}

fn map_io_error(err: &io::Error, path: &Path) -> StructuredError {
    let msg = format!("{}: {err}", path.display());
    if err.kind() == io::ErrorKind::PermissionDenied {
        StructuredError::permission_denied(msg)
    } else if err.raw_os_error() == Some(112) // ERROR_DISK_FULL on Windows
        || err.kind() == io::ErrorKind::StorageFull
    {
        StructuredError::disk_full(msg)
    } else {
        StructuredError::new(
            mdm_models::ErrorCategory::Internal,
            format!("File system error: {err}"),
            msg,
            "Check disk space and folder permissions, then retry.",
            false,
        )
    }
}
