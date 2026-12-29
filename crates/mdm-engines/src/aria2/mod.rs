use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;
use mdm_models::{
    DownloadId, DownloadState, DownloadTask, EngineMetadata, ErrorCategory, StructuredError,
    TorrentFileEntry, TorrentPreview, TorrentTaskMetadata,
};
use reqwest::Client;
use serde_json::{Value, json};
use tokio::process::Child;
use tokio::sync::{Mutex, RwLock};
use tokio_util::sync::CancellationToken;

use crate::bencode::{parse_magnet_preview, parse_torrent_file};
use crate::traits::{DownloadEngine, EngineCapabilities, EngineUpdate, EngineUpdateTx};

#[derive(Debug, Clone)]
pub struct Aria2Config {
    pub aria2_path: Option<PathBuf>,
    pub rpc_port: u16,
    pub enable_dht: bool,
    pub enable_pex: bool,
    pub max_peers: u32,
    pub global_download_limit_bps: Option<u64>,
    pub global_upload_limit_bps: Option<u64>,
    pub seed_after_completion: bool,
    pub default_seed_ratio: Option<f64>,
    pub proxy_url: Option<String>,
    pub proxy_username: Option<String>,
    pub proxy_password: Option<String>,
    pub extra_trackers: Vec<String>,
    pub no_wrapper_folder: bool,
}

impl Default for Aria2Config {
    fn default() -> Self {
        Self {
            aria2_path: None,
            rpc_port: 16800,
            enable_dht: true,
            enable_pex: true,
            max_peers: 60,
            global_download_limit_bps: None,
            global_upload_limit_bps: None,
            seed_after_completion: true,
            default_seed_ratio: Some(1.0),
            proxy_url: None,
            proxy_username: None,
            proxy_password: None,
            extra_trackers: Vec::new(),
            no_wrapper_folder: false,
        }
    }
}

struct DaemonState {
    child: Option<Child>,
    port: u16,
    rpc_secret: String,
}

struct ActiveTorrent {
    gid: String,
    cancel_token: CancellationToken,
    mode: TorrentCancelMode,
    state: DownloadState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TorrentCancelMode {
    None,
    Pause,
    Cancel,
    FinishSeeding,
}

pub struct Aria2Engine {
    config: Arc<RwLock<Aria2Config>>,
    daemon: Arc<Mutex<DaemonState>>,
    http: OnceLock<Client>,
    active: Arc<Mutex<HashMap<DownloadId, Arc<Mutex<ActiveTorrent>>>>>,
}

impl Aria2Engine {
    pub fn new(config: Aria2Config) -> Self {
        let port = config.rpc_port;
        let rpc_secret = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );

        Self {
            config: Arc::new(RwLock::new(config)),
            daemon: Arc::new(Mutex::new(DaemonState {
                child: None,
                port,
                rpc_secret,
            })),
            http: OnceLock::new(),
            active: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    fn http_client(&self) -> &Client {
        self.http.get_or_init(|| {
            Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(10))
                .build()
                .unwrap_or_else(|_| Client::new())
        })
    }

    pub async fn update_config(&self, config: Aria2Config) {
        let dl_limit = config.global_download_limit_bps;
        let ul_limit = config.global_upload_limit_bps;
        *self.config.write().await = config;

        // If daemon is already running, push updated global speed limits immediately.
        let running = self.daemon.lock().await.child.is_some();
        if running {
            let _ = self
                .rpc_call(
                    "aria2.changeGlobalOption",
                    vec![json!({
                        "max-overall-download-limit": dl_limit.unwrap_or(0).to_string(),
                        "max-overall-upload-limit": ul_limit.unwrap_or(0).to_string(),
                    })],
                )
                .await;
        }
    }

    pub async fn ensure_daemon(&self) -> Result<(), StructuredError> {
        let mut daemon = self.daemon.lock().await;
        if let Some(ref mut child) = daemon.child {
            match child.try_wait() {
                Ok(None) => return Ok(()),
                _ => {
                    daemon.child = None;
                }
            }
        }

        let cfg = self.config.read().await.clone();
        let bin = cfg.aria2_path.ok_or_else(|| {
            StructuredError::engine_unavailable(
                "aria2c",
                "aria2c executable is not installed or configured.",
            )
        })?;

        let port = find_available_port(cfg.rpc_port);
        daemon.port = port;

        let mut cmd = crate::process::silent_command(&bin);

        // Security: bind strictly to localhost and supply RPC/proxy secrets via a
        // short-lived temp config file (deleted right after startup) because aria2c
        // does not support `--conf-path=-` on Windows; secrets never appear on argv.
        let sanitize_val = |s: &str| s.replace(['\r', '\n'], "");
        let mut conf = format!(
            "enable-rpc=true\n\
rpc-listen-all=false\n\
rpc-listen-port={port}\n\
rpc-secret={}\n\
enable-dht={}\n\
enable-peer-exchange={}\n\
bt-max-peers={}\n\
max-overall-download-limit={}\n\
max-overall-upload-limit={}\n\
continue=true\n\
bt-save-metadata=true\n\
bt-load-saved-metadata=true\n\
bt-remove-unselected-file=true\n\
rpc-save-upload-metadata=true\n\
quiet=true\n",
            daemon.rpc_secret,
            cfg.enable_dht,
            cfg.enable_pex,
            cfg.max_peers,
            cfg.global_download_limit_bps.unwrap_or(0),
            cfg.global_upload_limit_bps.unwrap_or(0),
        );
        if let Some(ref proxy) = cfg.proxy_url
            && !proxy.trim().is_empty()
        {
            conf.push_str(&format!("all-proxy={}\n", sanitize_val(proxy.trim())));
            if let Some(ref user) = cfg.proxy_username
                && !user.is_empty()
            {
                conf.push_str(&format!("all-proxy-user={}\n", sanitize_val(user)));
            }
            if let Some(ref pass) = cfg.proxy_password
                && !pass.is_empty()
            {
                conf.push_str(&format!("all-proxy-passwd={}\n", sanitize_val(pass)));
            }
        }
        let valid_trackers: Vec<String> = cfg
            .extra_trackers
            .iter()
            .map(|t| sanitize_val(t.trim()))
            .filter(|t| {
                !t.is_empty()
                    && (t.starts_with("udp://")
                        || t.starts_with("http://")
                        || t.starts_with("https://")
                        || t.starts_with("ws://")
                        || t.starts_with("wss://"))
            })
            .collect();
        if !valid_trackers.is_empty() {
            conf.push_str(&format!("bt-tracker={}\n", valid_trackers.join(",")));
        }

        let conf_path =
            std::env::temp_dir().join(format!("mdm-aria2-{}-{port}.conf", std::process::id()));
        struct TempConfGuard(PathBuf);
        impl Drop for TempConfGuard {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let _conf_guard = TempConfGuard(conf_path.clone());
        std::fs::write(&conf_path, conf.as_bytes()).map_err(|e| {
            StructuredError::engine_unavailable(
                "aria2c",
                format!("Failed to write aria2c config file: {e}"),
            )
        })?;

        cmd.arg("--conf-path")
            .arg(&conf_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        let child = cmd.spawn().map_err(|e| {
            StructuredError::engine_unavailable(
                "aria2c",
                format!("Failed to start aria2c RPC daemon: {e}"),
            )
        })?;
        daemon.child = Some(child);
        drop(daemon);

        // Wait up to 6s for RPC endpoint readiness (accounts for Windows Defender cold scans),
        // failing immediately if aria2c exits prematurely.
        for _ in 0..60 {
            if self.rpc_call("aria2.getVersion", vec![]).await.is_ok() {
                return Ok(());
            }
            let exited_status = {
                let mut daemon = self.daemon.lock().await;
                if let Some(ref mut child) = daemon.child {
                    match child.try_wait() {
                        Ok(Some(status)) => {
                            daemon.child = None;
                            Some(status)
                        }
                        _ => None,
                    }
                } else {
                    None
                }
            };
            if let Some(status) = exited_status {
                return Err(StructuredError::engine_unavailable(
                    "aria2c",
                    format!("aria2c exited unexpectedly during startup ({status})."),
                ));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }

        // Clean up the unresponsive child process so no zombie aria2c.exe leaks.
        let mut daemon = self.daemon.lock().await;
        if let Some(mut child) = daemon.child.take() {
            let _ = child.kill().await;
            let _ = child.wait().await;
        }

        Err(StructuredError::engine_unavailable(
            "aria2c",
            "aria2c started but did not respond on local JSON-RPC port.",
        ))
    }

    pub async fn is_daemon_running(&self) -> bool {
        let mut daemon = self.daemon.lock().await;
        if let Some(ref mut child) = daemon.child {
            match child.try_wait() {
                Ok(None) => return true,
                _ => {
                    daemon.child = None;
                }
            }
        }
        false
    }

    pub async fn shutdown(&self) {
        let running = self.daemon.lock().await.child.is_some();
        if running {
            let _ = self.rpc_call("aria2.forceShutdown", vec![]).await;
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        let mut daemon = self.daemon.lock().await;
        if let Some(mut child) = daemon.child.take() {
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
        self.active.lock().await.clear();
    }

    pub async fn preview_torrent(
        &self,
        source: &str,
        is_file: bool,
    ) -> Result<TorrentPreview, StructuredError> {
        let trimmed = source.trim();
        if is_file {
            let bytes = tokio::fs::read(trimmed).await.map_err(|e| {
                StructuredError::new(
                    ErrorCategory::InvalidTorrent,
                    "Could not read .torrent file.",
                    e.to_string(),
                    "Verify the .torrent file exists and is readable.",
                    false,
                )
            })?;
            return parse_torrent_file(&bytes, trimmed).map_err(|e| {
                StructuredError::new(
                    ErrorCategory::InvalidTorrent,
                    "Invalid or corrupted .torrent file.",
                    e.to_string(),
                    "Ensure you selected a valid BitTorrent file.",
                    false,
                )
            });
        }

        if trimmed.to_ascii_lowercase().starts_with("magnet:?") {
            return Ok(parse_magnet_preview(trimmed));
        }

        if trimmed.to_ascii_lowercase().starts_with("http://")
            || trimmed.to_ascii_lowercase().starts_with("https://")
        {
            crate::security::validate_url(trimmed, false, false)?;
            let preview_http = Client::builder()
                .dns_resolver(Arc::new(crate::security::SafeDnsResolver))
                .redirect(reqwest::redirect::Policy::custom(|attempt| {
                    if attempt.previous().len() >= 5 {
                        return attempt.error("Too many redirects");
                    }
                    if let Err(err) = crate::security::validate_redirect_url(attempt.url(), false) {
                        return attempt.error(err.message);
                    }
                    attempt.follow()
                }))
                .timeout(Duration::from_secs(15))
                .build()
                .map_err(|e| {
                    StructuredError::network_unavailable(format!(
                        "Failed to build HTTP client: {e}"
                    ))
                })?;
            let resp = preview_http.get(trimmed).send().await.map_err(|e| {
                StructuredError::network_unavailable(format!("Failed to fetch torrent URL: {e}"))
            })?;
            if !resp.status().is_success() {
                return Err(StructuredError::http_status(
                    resp.status().as_u16(),
                    format!("Torrent URL returned HTTP {}", resp.status()),
                ));
            }
            const MAX_TORRENT_BYTES: u64 = 20 * 1024 * 1024;
            if let Some(len) = resp.content_length()
                && len > MAX_TORRENT_BYTES
            {
                return Err(StructuredError::new(
                    ErrorCategory::InvalidTorrent,
                    "Torrent file exceeds maximum allowed size (20 MiB).",
                    format!("Content-Length: {len}"),
                    "Verify the URL points to a .torrent metadata file.",
                    false,
                ));
            }
            let bytes = resp.bytes().await.map_err(|e| {
                StructuredError::network_unavailable(format!("Failed reading torrent bytes: {e}"))
            })?;
            if bytes.len() as u64 > MAX_TORRENT_BYTES {
                return Err(StructuredError::new(
                    ErrorCategory::InvalidTorrent,
                    "Torrent file exceeds maximum allowed size (20 MiB).",
                    format!("Downloaded {} bytes", bytes.len()),
                    "Verify the URL points to a .torrent metadata file.",
                    false,
                ));
            }
            return parse_torrent_file(&bytes, trimmed).map_err(|e| {
                StructuredError::new(
                    ErrorCategory::InvalidTorrent,
                    "Downloaded resource is not a valid .torrent file.",
                    e.to_string(),
                    "Verify the URL points directly to a .torrent file.",
                    false,
                )
            });
        }

        Err(StructuredError::new(
            ErrorCategory::InvalidTorrent,
            "Unsupported torrent input.",
            format!("Input: {trimmed}"),
            "Provide a magnet:? URI, an HTTP(S) .torrent URL, or a local .torrent file.",
            false,
        ))
    }

    pub async fn set_task_limits(
        &self,
        task_id: &str,
        max_download_bps: Option<u64>,
        max_upload_bps: Option<u64>,
    ) -> Result<(), StructuredError> {
        let gid = {
            let map = self.active.lock().await;
            let Some(h) = map.get(task_id) else {
                return Ok(());
            };
            h.lock().await.gid.clone()
        };
        let opts = json!({
            "max-download-limit": max_download_bps.unwrap_or(0).to_string(),
            "max-upload-limit": max_upload_bps.unwrap_or(0).to_string(),
        });
        self.rpc_call("aria2.changeOption", vec![json!(gid), opts])
            .await?;
        Ok(())
    }

    pub async fn update_torrent_files(
        &self,
        task_id: &str,
        selected_indices: &[usize],
    ) -> Result<(), StructuredError> {
        let gid = {
            let map = self.active.lock().await;
            let Some(h) = map.get(task_id) else {
                return Ok(());
            };
            h.lock().await.gid.clone()
        };
        let sel = selected_indices
            .iter()
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join(",");
        self.rpc_call(
            "aria2.changeOption",
            vec![json!(gid), json!({ "select-file": sel })],
        )
        .await?;
        Ok(())
    }

    pub async fn stop_seeding(&self, task_id: &str) -> Result<(), StructuredError> {
        let entry = {
            let map = self.active.lock().await;
            map.get(task_id).cloned()
        };
        if let Some(h) = entry {
            let gid = {
                let mut guard = h.lock().await;
                guard.mode = TorrentCancelMode::FinishSeeding;
                guard.state = DownloadState::Completed;
                guard.cancel_token.cancel();
                guard.gid.clone()
            };
            let _ = self.rpc_call("aria2.forceRemove", vec![json!(gid)]).await;
        }
        Ok(())
    }

    async fn rpc_call(
        &self,
        method: &str,
        mut params: Vec<Value>,
    ) -> Result<Value, StructuredError> {
        let (port, secret) = {
            let d = self.daemon.lock().await;
            (d.port, d.rpc_secret.clone())
        };
        let mut full_params = Vec::with_capacity(params.len() + 1);
        full_params.push(json!(format!("token:{secret}")));
        full_params.append(&mut params);

        let body = json!({
            "jsonrpc": "2.0",
            "id": uuid::Uuid::new_v4().to_string(),
            "method": method,
            "params": full_params,
        });

        let endpoint = format!("http://127.0.0.1:{port}/jsonrpc");
        let resp = self
            .http_client()
            .post(endpoint)
            .json(&body)
            .send()
            .await
            .map_err(|e| {
                StructuredError::engine_unavailable(
                    "aria2c",
                    format!("aria2 RPC request failed: {e}"),
                )
            })?;

        let val: Value = resp.json().await.map_err(|e| {
            StructuredError::engine_unavailable(
                "aria2c",
                format!("Invalid aria2 JSON-RPC response: {e}"),
            )
        })?;

        if let Some(err) = val.get("error") {
            let msg = err
                .get("message")
                .and_then(|m| m.as_str())
                .unwrap_or("aria2 RPC error");
            return Err(StructuredError::new(
                ErrorCategory::InvalidTorrent,
                format!("Torrent engine error: {msg}"),
                err.to_string(),
                "Check torrent link/file and aria2 settings.",
                true,
            ));
        }

        Ok(val.get("result").cloned().unwrap_or(Value::Null))
    }

    async fn launch_torrent(
        &self,
        task: DownloadTask,
        tx: EngineUpdateTx,
    ) -> Result<(), StructuredError> {
        self.ensure_daemon().await?;
        let EngineMetadata::Torrent(mut meta) = task.metadata.clone() else {
            return Err(StructuredError::new(
                ErrorCategory::Internal,
                "Invalid metadata for torrent engine.",
                "Expected TorrentTaskMetadata",
                "Recreate task.",
                false,
            ));
        };

        tokio::fs::create_dir_all(&task.save_dir)
            .await
            .map_err(|e| StructuredError::permission_denied(e.to_string()))?;

        let cfg = self.config.read().await.clone();
        let mut options = serde_json::Map::new();
        options.insert(
            "dir".into(),
            json!(task.save_dir.to_string_lossy().to_string()),
        );
        if !meta.selected_file_indices.is_empty() {
            let sel = meta
                .selected_file_indices
                .iter()
                .map(|i| i.to_string())
                .collect::<Vec<_>>()
                .join(",");
            options.insert("select-file".into(), json!(sel));
        }
        if let Some(dl) = task.max_speed_bps {
            options.insert("max-download-limit".into(), json!(dl.to_string()));
        }
        if let Some(ul) = meta.max_upload_bps {
            options.insert("max-upload-limit".into(), json!(ul.to_string()));
        }
        if !meta.seeding_enabled || !cfg.seed_after_completion {
            options.insert("seed-time".into(), json!("0"));
        } else if let Some(ratio) = meta.seed_ratio_limit.or(cfg.default_seed_ratio) {
            options.insert("seed-ratio".into(), json!(format!("{ratio:.2}")));
        }
        if let Some(mins) = meta.seed_time_limit_mins {
            options.insert("seed-time".into(), json!(mins.to_string()));
        }

        // If we already have a paused GID inside aria2, unpause it; otherwise add anew.
        let gid = if let Some(existing_gid) = meta.aria2_gid.clone() {
            if self
                .rpc_call("aria2.unpause", vec![json!(existing_gid)])
                .await
                .is_ok()
            {
                existing_gid
            } else {
                self.add_to_aria2(&task, &meta, Value::Object(options))
                    .await?
            }
        } else {
            self.add_to_aria2(&task, &meta, Value::Object(options))
                .await?
        };

        meta.aria2_gid = Some(gid.clone());
        let _ = tx.send(EngineUpdate::MetadataUpdated {
            task_id: task.id.clone(),
            name: None,
            file_path: None,
            metadata: Box::new(EngineMetadata::Torrent(meta.clone())),
        });
        let _ = tx.send(EngineUpdate::StateChanged {
            task_id: task.id.clone(),
            state: DownloadState::Downloading,
        });

        let cancel_token = CancellationToken::new();
        let active_entry = Arc::new(Mutex::new(ActiveTorrent {
            gid: gid.clone(),
            cancel_token: cancel_token.clone(),
            mode: TorrentCancelMode::None,
            state: DownloadState::Downloading,
        }));
        {
            let mut map = self.active.lock().await;
            if let Some(prev) = map.insert(task.id.clone(), active_entry.clone()) {
                prev.lock().await.cancel_token.cancel();
            }
        }

        let engine_http = self.http_client().clone();
        let daemon = self.daemon.clone();
        let active_map = self.active.clone();
        let task_id = task.id.clone();
        let save_dir = task.save_dir.clone();

        tokio::spawn(async move {
            poll_aria2_loop(
                task_id.clone(),
                gid,
                meta,
                save_dir,
                engine_http,
                daemon,
                active_entry,
                cancel_token,
                tx,
            )
            .await;

            let mut map = active_map.lock().await;
            map.remove(&task_id);
        });

        Ok(())
    }

    async fn add_to_aria2(
        &self,
        task: &DownloadTask,
        meta: &TorrentTaskMetadata,
        options: Value,
    ) -> Result<String, StructuredError> {
        if let Some(ref file_path) = meta.torrent_file_path {
            let bytes = tokio::fs::read(file_path).await.map_err(|e| {
                StructuredError::new(
                    ErrorCategory::InvalidTorrent,
                    "Failed to read .torrent file.",
                    e.to_string(),
                    "Ensure the .torrent file still exists.",
                    false,
                )
            })?;
            let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
            let res = self
                .rpc_call("aria2.addTorrent", vec![json!(b64), json!([]), options])
                .await?;
            return res.as_str().map(String::from).ok_or_else(|| {
                StructuredError::engine_unavailable("aria2c", "Missing GID from addTorrent")
            });
        }

        // Validate URI scheme & SSRF safety before forwarding to aria2 daemon.
        crate::security::validate_url(&task.url, false, false)?;
        let res = self
            .rpc_call("aria2.addUri", vec![json!([task.url]), options])
            .await?;
        res.as_str()
            .map(String::from)
            .ok_or_else(|| StructuredError::engine_unavailable("aria2c", "Missing GID from addUri"))
    }
}

impl Drop for Aria2Engine {
    fn drop(&mut self) {
        if let Ok(mut d) = self.daemon.try_lock()
            && let Some(mut child) = d.child.take()
        {
            let _ = child.start_kill();
        }
    }
}

#[async_trait]
impl DownloadEngine for Aria2Engine {
    fn capabilities(&self) -> EngineCapabilities {
        EngineCapabilities {
            supports_pause_resume: true,
            supports_multi_connection: true,
            supports_speed_limit: true,
            supports_upload_limit: true,
            supports_selective_files: true,
        }
    }

    async fn start(&self, task: DownloadTask, tx: EngineUpdateTx) -> Result<(), StructuredError> {
        self.launch_torrent(task, tx).await
    }

    async fn pause(&self, id: &str) -> Result<(), StructuredError> {
        let entry = {
            let map = self.active.lock().await;
            map.get(id).cloned()
        };
        if let Some(h) = entry {
            let gid = {
                let mut guard = h.lock().await;
                guard.mode = TorrentCancelMode::Pause;
                guard.state = DownloadState::Paused;
                guard.cancel_token.cancel();
                guard.gid.clone()
            };
            let _ = self.rpc_call("aria2.pause", vec![json!(gid)]).await;
        }
        Ok(())
    }

    async fn resume(&self, task: DownloadTask, tx: EngineUpdateTx) -> Result<(), StructuredError> {
        self.launch_torrent(task, tx).await
    }

    async fn cancel(&self, id: &str) -> Result<(), StructuredError> {
        let entry = {
            let map = self.active.lock().await;
            map.get(id).cloned()
        };
        if let Some(h) = entry {
            let gid = {
                let mut guard = h.lock().await;
                guard.mode = TorrentCancelMode::Cancel;
                guard.state = DownloadState::Cancelled;
                guard.cancel_token.cancel();
                guard.gid.clone()
            };
            let _ = self.rpc_call("aria2.forceRemove", vec![json!(gid)]).await;
        }
        Ok(())
    }

    async fn status(&self, id: &str) -> Result<DownloadState, StructuredError> {
        let map = self.active.lock().await;
        if let Some(h) = map.get(id) {
            Ok(h.lock().await.state)
        } else {
            Ok(DownloadState::Paused)
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn poll_aria2_loop(
    task_id: DownloadId,
    mut gid: String,
    mut meta: TorrentTaskMetadata,
    save_dir: PathBuf,
    http: Client,
    daemon: Arc<Mutex<DaemonState>>,
    active_entry: Arc<Mutex<ActiveTorrent>>,
    cancel_token: CancellationToken,
    tx: EngineUpdateTx,
) {
    let mut last_total: u64 = 0;
    let mut last_completed: u64 = 0;
    let mut last_torrent_name: Option<String> = None;
    let mut consecutive_rpc_errors: u32 = 0;
    let mut completed_emitted = false;

    loop {
        tokio::select! {
            _ = cancel_token.cancelled() => {
                let mode = active_entry.lock().await.mode;
                match mode {
                    TorrentCancelMode::Pause => {
                        let _ = tx.send(EngineUpdate::StateChanged {
                            task_id: task_id.clone(),
                            state: DownloadState::Paused,
                        });
                    }
                    TorrentCancelMode::Cancel => {
                        let _ = tx.send(EngineUpdate::Cancelled {
                            task_id: task_id.clone(),
                        });
                    }
                    TorrentCancelMode::FinishSeeding => {
                        meta.is_seeding = false;
                        let _ = tx.send(EngineUpdate::MetadataUpdated {
                            task_id: task_id.clone(),
                            name: last_torrent_name.clone(),
                            file_path: None,
                            metadata: Box::new(EngineMetadata::Torrent(meta.clone())),
                        });
                        let final_path = resolve_torrent_final_path(
                            &save_dir,
                            last_torrent_name.as_deref(),
                            &meta.files,
                            &task_id,
                        );
                        let _ = tx.send(EngineUpdate::Completed {
                            task_id: task_id.clone(),
                            final_path,
                            total_size: last_total.max(last_completed),
                            checksum_verified: None,
                        });
                    }
                    TorrentCancelMode::None => {}
                }
                break;
            }
            _ = tokio::time::sleep(Duration::from_millis(500)) => {}
        }

        let (port, secret) = {
            let d = daemon.lock().await;
            (d.port, d.rpc_secret.clone())
        };
        let body = json!({
            "jsonrpc": "2.0",
            "id": "poll",
            "method": "aria2.tellStatus",
            "params": [format!("token:{secret}"), gid],
        });

        let resp = match http
            .post(format!("http://127.0.0.1:{port}/jsonrpc"))
            .json(&body)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                consecutive_rpc_errors += 1;
                if consecutive_rpc_errors >= 12 {
                    let _ = tx.send(EngineUpdate::Failed {
                        task_id: task_id.clone(),
                        error: StructuredError::engine_unavailable(
                            "aria2c",
                            format!("Lost connection to aria2c daemon: {e}"),
                        ),
                    });
                    break;
                }
                continue;
            }
        };
        let Ok(val) = resp.json::<Value>().await else {
            consecutive_rpc_errors += 1;
            if consecutive_rpc_errors >= 12 {
                let _ = tx.send(EngineUpdate::Failed {
                    task_id: task_id.clone(),
                    error: StructuredError::engine_unavailable(
                        "aria2c",
                        "aria2c returned invalid JSON-RPC responses repeatedly.",
                    ),
                });
                break;
            }
            continue;
        };
        if let Some(err) = val.get("error") {
            let msg = err
                .get("message")
                .and_then(|m| m.as_str())
                .unwrap_or("aria2 RPC error");
            let _ = tx.send(EngineUpdate::Failed {
                task_id: task_id.clone(),
                error: StructuredError::new(
                    ErrorCategory::InvalidTorrent,
                    format!("Torrent engine error: {msg}"),
                    "aria2.tellStatus returned an error".to_string(),
                    "Restart the torrent task or check aria2 daemon health.",
                    true,
                ),
            });
            break;
        }
        let Some(res) = val.get("result") else {
            consecutive_rpc_errors += 1;
            continue;
        };
        consecutive_rpc_errors = 0;

        // Magnet metadata downloads spawn a child GID in `followedBy`.
        if let Some(followed) = res
            .get("followedBy")
            .and_then(|v| v.as_array())
            .and_then(|arr| arr.first())
            .and_then(|v| v.as_str())
        {
            gid = followed.to_string();
            meta.aria2_gid = Some(gid.clone());
            active_entry.lock().await.gid = gid.clone();
            let _ = tx.send(EngineUpdate::MetadataUpdated {
                task_id: task_id.clone(),
                name: None,
                file_path: None,
                metadata: Box::new(EngineMetadata::Torrent(meta.clone())),
            });
            continue;
        }

        let status = res.get("status").and_then(|v| v.as_str()).unwrap_or("");
        let parse_u64 = |key: &str| -> u64 {
            res.get(key)
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0)
        };
        let total = parse_u64("totalLength");
        let completed = parse_u64("completedLength");
        let uploaded = parse_u64("uploadLength");
        let dl_speed = parse_u64("downloadSpeed");
        let ul_speed = parse_u64("uploadSpeed");
        let peers = parse_u64("connections") as u32;
        let seeds = parse_u64("numSeeders") as u32;

        let torrent_name = res
            .get("bittorrent")
            .and_then(|b| b.get("info"))
            .and_then(|i| i.get("name"))
            .and_then(|n| n.as_str())
            .map(String::from);
        if torrent_name.is_some() {
            last_torrent_name = torrent_name.clone();
        }
        last_total = total;
        last_completed = completed;

        let prev_meta_snapshot = (
            meta.info_hash.clone(),
            meta.peers,
            meta.seeds,
            meta.is_seeding,
            meta.files.len(),
            meta.files
                .iter()
                .map(|f| (f.completed_bytes, f.selected))
                .collect::<Vec<_>>(),
        );
        if let Some(hash) = res.get("infoHash").and_then(|v| v.as_str()) {
            meta.info_hash = Some(hash.to_string());
        }
        meta.peers = peers;
        meta.seeds = seeds;
        meta.ratio = if completed > 0 {
            uploaded as f64 / completed as f64
        } else {
            0.0
        };
        meta.is_seeding = res
            .get("seeder")
            .and_then(|v| v.as_str())
            .is_some_and(|s| s == "true");

        if let Some(files_arr) = res.get("files").and_then(|v| v.as_array()) {
            meta.files = files_arr
                .iter()
                .enumerate()
                .map(|(i, f)| {
                    let p = f
                        .get("path")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let sz = f
                        .get("length")
                        .and_then(|v| v.as_str())
                        .and_then(|s| s.parse::<u64>().ok())
                        .unwrap_or(0);
                    let comp = f
                        .get("completedLength")
                        .and_then(|v| v.as_str())
                        .and_then(|s| s.parse::<u64>().ok())
                        .unwrap_or(0);
                    let sel = f
                        .get("selected")
                        .and_then(|v| v.as_str())
                        .is_some_and(|s| s == "true");
                    TorrentFileEntry {
                        index: i + 1,
                        path: p.clone(),
                        size_bytes: sz,
                        selected: sel,
                        priority: 1,
                        is_executable: TorrentPreview::is_executable_name(&p),
                        completed_bytes: comp,
                    }
                })
                .collect();
        }

        let meta_changed = prev_meta_snapshot.0 != meta.info_hash
            || prev_meta_snapshot.1 != meta.peers
            || prev_meta_snapshot.2 != meta.seeds
            || prev_meta_snapshot.3 != meta.is_seeding
            || prev_meta_snapshot.4 != meta.files.len()
            || prev_meta_snapshot.5
                != meta
                    .files
                    .iter()
                    .map(|f| (f.completed_bytes, f.selected))
                    .collect::<Vec<_>>();
        if meta_changed || torrent_name.is_some() {
            let safe_path = torrent_name
                .as_ref()
                .map(|n| save_dir.join(crate::security::sanitize_filename(n)));
            let _ = tx.send(EngineUpdate::MetadataUpdated {
                task_id: task_id.clone(),
                name: torrent_name.clone(),
                file_path: safe_path,
                metadata: Box::new(EngineMetadata::Torrent(meta.clone())),
            });
        }

        let eta = if dl_speed > 0 && total > completed {
            Some((total - completed) / dl_speed)
        } else {
            None
        };

        let _ = tx.send(EngineUpdate::Progress {
            task_id: task_id.clone(),
            downloaded_size: completed,
            total_size: if total > 0 { Some(total) } else { None },
            speed_bps: dl_speed,
            upload_speed_bps: ul_speed,
            uploaded_size: uploaded,
            eta_seconds: eta,
            connections: peers.min(u16::MAX as u32) as u16,
        });

        match status {
            "complete" => {
                if !completed_emitted {
                    completed_emitted = true;
                    let final_path = resolve_torrent_final_path(
                        &save_dir,
                        torrent_name.as_deref().or(last_torrent_name.as_deref()),
                        &meta.files,
                        &task_id,
                    );
                    let _ = tx.send(EngineUpdate::Completed {
                        task_id: task_id.clone(),
                        final_path,
                        total_size: total.max(completed),
                        checksum_verified: None,
                    });
                }
                // Keep polling while actively seeding so upload ratio & Stop Seeding work.
                if !meta.is_seeding || !meta.seeding_enabled {
                    break;
                }
            }
            "error" => {
                let err_msg = res
                    .get("errorMessage")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Torrent download failed");
                let _ = tx.send(EngineUpdate::Failed {
                    task_id: task_id.clone(),
                    error: StructuredError::new(
                        ErrorCategory::InvalidTorrent,
                        err_msg,
                        res.to_string(),
                        "Check tracker availability, magnet link, and disk space.",
                        true,
                    ),
                });
                break;
            }
            "removed" => {
                let _ = tx.send(EngineUpdate::Cancelled {
                    task_id: task_id.clone(),
                });
                break;
            }
            "paused" => {
                let _ = tx.send(EngineUpdate::StateChanged {
                    task_id: task_id.clone(),
                    state: DownloadState::Paused,
                });
                break;
            }
            _ => {}
        }
    }
}

fn resolve_torrent_final_path(
    save_dir: &std::path::Path,
    torrent_name: Option<&str>,
    files: &[TorrentFileEntry],
    task_id: &str,
) -> PathBuf {
    if let Some(name) = torrent_name
        && !name.trim().is_empty()
    {
        return save_dir.join(crate::security::sanitize_filename(name));
    }
    if files.len() == 1 {
        let p = std::path::Path::new(&files[0].path);
        if let Some(fname) = p.file_name() {
            return save_dir.join(fname);
        }
    }
    if let Some(first) = files.first()
        && let Some(first_comp) = first.path.split(['/', '\\']).next()
        && !first_comp.trim().is_empty()
    {
        return save_dir.join(crate::security::sanitize_filename(first_comp));
    }
    save_dir.join(format!("torrent-{task_id}"))
}

fn find_available_port(preferred: u16) -> u16 {
    if std::net::TcpListener::bind(("127.0.0.1", preferred)).is_ok() {
        return preferred;
    }
    std::net::TcpListener::bind(("127.0.0.1", 0))
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .unwrap_or(preferred)
}
