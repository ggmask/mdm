use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use mdm_models::{NewHttpDownloadRequest, QueueKind, QueueRunState};

use crate::manager::DownloadManager;

const MAX_REQ_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcEndpointInfo {
    pub host: String,
    pub port: u16,
    pub token: String,
    pub version: String,
}

impl IpcEndpointInfo {
    pub fn file_path(data_dir: &Path) -> PathBuf {
        data_dir.join("ipc.json")
    }
}

/// Generates a random 256-bit hex bearer token using two UUID v4 values.
pub fn generate_bearer_token() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

/// Constant-time string comparison to avoid timing side channels on bearer token verification.
pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0_u8;
    for (x, y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Spawns the opt-in pure-Rust `127.0.0.1` loopback HTTP/1.1 control server.
/// Only accepts requests bearing the per-session 256-bit token stored in `<data_dir>/ipc.json`.
pub async fn spawn_ipc_server(
    manager: Arc<DownloadManager>,
    data_dir: PathBuf,
    cancel: CancellationToken,
) -> std::io::Result<IpcEndpointInfo> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let info = IpcEndpointInfo {
        host: "127.0.0.1".to_string(),
        port,
        token: generate_bearer_token(),
        version: env!("CARGO_PKG_VERSION").to_string(),
    };

    let ipc_file = IpcEndpointInfo::file_path(&data_dir);
    let _ = std::fs::create_dir_all(&data_dir);
    if let Ok(json_str) = serde_json::to_string_pretty(&info) {
        let _ = std::fs::write(&ipc_file, json_str);
    }

    let token = info.token.clone();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = cancel.cancelled() => break,
                accepted = listener.accept() => {
                    match accepted {
                        Ok((stream, _addr)) => {
                            let mgr = manager.clone();
                            let tok = token.clone();
                            tokio::spawn(async move {
                                let _ = handle_connection(stream, mgr, tok).await;
                            });
                        }
                        Err(_) => {
                            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                        }
                    }
                }
            }
        }
        let _ = std::fs::remove_file(&ipc_file);
    });

    Ok(info)
}

async fn handle_connection(
    mut stream: TcpStream,
    manager: Arc<DownloadManager>,
    expected_token: String,
) -> std::io::Result<()> {
    let mut buf = vec![0_u8; MAX_REQ_BYTES];
    let mut total = 0_usize;
    let header_end = loop {
        if total >= MAX_REQ_BYTES {
            return write_json_response(
                &mut stream,
                413,
                "Payload Too Large",
                &json!({"error": "request too large"}),
            )
            .await;
        }
        let n = stream.read(&mut buf[total..]).await?;
        if n == 0 {
            return Ok(());
        }
        total += n;
        if let Some(pos) = find_subslice(&buf[..total], b"\r\n\r\n") {
            break pos;
        }
    };

    let (method, path, auth_header, content_length) = {
        let header_text = String::from_utf8_lossy(&buf[..header_end]);
        let mut lines = header_text.lines();
        let request_line = lines.next().unwrap_or_default();
        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap_or("").to_string();
        let path = parts.next().unwrap_or("").to_string();

        let mut auth_header = None;
        let mut content_length = 0_usize;
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                let kl = k.trim().to_ascii_lowercase();
                if kl == "authorization" {
                    auth_header = Some(v.trim().to_string());
                } else if kl == "content-length" {
                    content_length = v.trim().parse().unwrap_or(0);
                }
            }
        }
        (method, path, auth_header, content_length)
    };

    let provided_token = auth_header
        .as_deref()
        .and_then(|h| h.strip_prefix("Bearer "))
        .unwrap_or("");
    if !constant_time_eq(provided_token, &expected_token) {
        return write_json_response(
            &mut stream,
            401,
            "Unauthorized",
            &json!({"error": "missing or invalid bearer token"}),
        )
        .await;
    }

    if content_length > MAX_REQ_BYTES {
        return write_json_response(
            &mut stream,
            413,
            "Payload Too Large",
            &json!({"error": "body too large"}),
        )
        .await;
    }
    let body_start = header_end + 4;
    while total < body_start + content_length {
        let n = stream.read(&mut buf[total..]).await?;
        if n == 0 {
            break;
        }
        total += n;
    }
    let body = if content_length > 0 && total >= body_start {
        let end = (body_start + content_length).min(total);
        &buf[body_start..end]
    } else {
        &[]
    };

    let (status, reason, payload) = route_request(manager, &method, &path, body).await;
    write_json_response(&mut stream, status, reason, &payload).await
}

async fn route_request(
    manager: Arc<DownloadManager>,
    method: &str,
    path: &str,
    body: &[u8],
) -> (u16, &'static str, Value) {
    let settings = manager.snapshot().await.settings;
    if !settings.automation.ipc_enabled && !settings.automation.mcp_enabled {
        return (
            403,
            "Forbidden",
            json!({"error": "Automation / IPC is disabled in MDM Settings."}),
        );
    }

    if method == "GET" && (path == "/v1/status" || path == "/v1/browser/hello") {
        return (
            200,
            "OK",
            json!({
                "ok": true,
                "app": "mdm",
                "version": env!("CARGO_PKG_VERSION"),
                "ipc_enabled": settings.automation.ipc_enabled,
                "mcp_enabled": settings.automation.mcp_enabled,
                "default_connections": settings.downloads.default_connections,
                "capture_extensions": [
                    "7z", "aac", "apk", "appimage", "avi", "bin", "bz2", "deb", "dmg",
                    "exe", "flac", "gz", "img", "iso", "m4a", "m4v", "mkv", "mov", "mp3",
                    "mp4", "msi", "msix", "ogg", "opus", "pdf", "pkg", "rar", "rpm", "tar",
                    "tgz", "torrent", "wav", "webm", "xz", "zip", "zst"
                ],
                "capture_mimes": [
                    "application/octet-stream",
                    "application/zip",
                    "application/x-msdownload",
                    "application/x-rar-compressed",
                    "application/x-7z-compressed",
                    "application/vnd.rar",
                    "application/x-iso9660-image",
                    "application/x-bittorrent"
                ],
            }),
        );
    }

    if method == "POST" && path == "/v1/browser/download" {
        let req: Value = match serde_json::from_slice(body) {
            Ok(v) => v,
            Err(e) => {
                return (
                    400,
                    "Bad Request",
                    json!({"error": format!("invalid json: {e}")}),
                );
            }
        };
        return handle_browser_download(manager, &req).await;
    }

    if method == "POST" && path == "/v1/control" {
        let req: Value = match serde_json::from_slice(body) {
            Ok(v) => v,
            Err(e) => {
                return (
                    400,
                    "Bad Request",
                    json!({"error": format!("invalid json: {e}")}),
                );
            }
        };
        let cmd = req.get("cmd").and_then(Value::as_str).unwrap_or("");
        return dispatch_control(manager, cmd, &req).await;
    }

    (
        404,
        "Not Found",
        json!({"error": format!("unknown route {method} {path}")}),
    )
}

async fn handle_browser_download(
    manager: Arc<DownloadManager>,
    req: &Value,
) -> (u16, &'static str, Value) {
    let url = req
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if url.is_empty() {
        return (400, "Bad Request", json!({"error": "url is required"}));
    }
    let kind = req.get("kind").and_then(Value::as_str).unwrap_or("direct");
    if kind == "video" {
        let v_settings = manager.snapshot().await.settings.video;
        let vreq = mdm_models::NewVideoDownloadRequest {
            url: url.to_string(),
            title: req
                .get("filename")
                .and_then(Value::as_str)
                .map(String::from),
            save_dir: None,
            quality: v_settings.default_quality,
            custom_format_id: None,
            output_format: v_settings.default_video_format,
            audio_only: false,
            audio_format: v_settings.default_audio_format,
            audio_bitrate_kbps: Some(v_settings.default_audio_bitrate_kbps),
            embed_subtitles: v_settings.download_subtitles_by_default,
            external_subtitles: v_settings.write_subtitles_file,
            auto_subtitles: v_settings.auto_subtitles,
            subtitle_lang: v_settings.subtitle_language,
            embed_thumbnail: v_settings.embed_thumbnail,
            embed_metadata: v_settings.embed_metadata,
            embed_chapters: v_settings.embed_chapters,
            playlist_selected_indices: Vec::new(),
            playlist_entries: Vec::new(),
            playlist_title: None,
            organize_playlist_folder: v_settings.organize_playlists_in_folders,
            uploader: None,
            duration_secs: None,
            thumbnail_url: None,
            cookies_from_browser: None,
            cookies_file_path: None,
            custom_headers: Default::default(),
            auto_start: true,
        };
        return match manager.add_video_download(vreq).await {
            Ok(ids) => (200, "OK", json!({"ok": true, "ids": ids, "kind": "video"})),
            Err(e) => (
                500,
                "Internal Server Error",
                json!({"error": e.to_string()}),
            ),
        };
    }

    let mut dreq = NewHttpDownloadRequest::simple(url.to_string());
    dreq.filename = req
        .get("filename")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(String::from);
    dreq.referer = req
        .get("referrer")
        .or_else(|| req.get("referer"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(String::from);
    dreq.user_agent = req
        .get("userAgent")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(String::from);
    dreq.cookies = req
        .get("cookies")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(String::from);
    dreq.auto_start = req
        .get("autoStart")
        .and_then(Value::as_bool)
        .unwrap_or(true);

    match manager.add_http_download(dreq).await {
        Ok(id) => (200, "OK", json!({"ok": true, "id": id, "kind": "direct"})),
        Err(e) => (
            500,
            "Internal Server Error",
            json!({"error": e.to_string()}),
        ),
    }
}

pub fn read_ipc_info(data_dir: &Path) -> Option<IpcEndpointInfo> {
    let raw = std::fs::read_to_string(IpcEndpointInfo::file_path(data_dir)).ok()?;
    serde_json::from_str(&raw).ok()
}

async fn dispatch_control(
    manager: Arc<DownloadManager>,
    cmd: &str,
    req: &Value,
) -> (u16, &'static str, Value) {
    match cmd {
        "add" => {
            let urls: Vec<String> = req
                .get("urls")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            if urls.is_empty() {
                return (
                    400,
                    "Bad Request",
                    json!({"error": "urls array is required"}),
                );
            }
            let auto_start = req.get("start").and_then(Value::as_str) != Some("later");
            let save_dir = req.get("folder").and_then(Value::as_str).map(PathBuf::from);
            let filename = req
                .get("file_name")
                .and_then(Value::as_str)
                .map(String::from);

            let mut added = Vec::new();
            let mut errors = Vec::new();
            for url in urls {
                let mut r = NewHttpDownloadRequest::simple(url.clone());
                r.auto_start = auto_start;
                r.save_dir = save_dir.clone();
                if added.is_empty() && errors.is_empty() {
                    r.filename = filename.clone();
                }
                match manager.add_http_download(r).await {
                    Ok(id) => added.push(json!({"id": id, "url": url})),
                    Err(e) => errors.push(json!({"url": url, "error": e.to_string()})),
                }
            }
            (200, "OK", json!({"added": added, "errors": errors}))
        }
        "list" => {
            let snap = manager.snapshot().await;
            let status_filter = req.get("status").and_then(Value::as_str).unwrap_or("all");
            let search = req
                .get("search")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            let limit = req.get("limit").and_then(Value::as_u64).unwrap_or(50) as usize;
            let items: Vec<Value> = snap
                .tasks
                .iter()
                .filter(|t| match status_filter {
                    "trash" => t.trashed,
                    "active" => !t.trashed && t.status.is_active(),
                    "finished" | "completed" => {
                        !t.trashed && t.status == mdm_models::DownloadState::Completed
                    }
                    "failed" => !t.trashed && t.status == mdm_models::DownloadState::Failed,
                    "paused" => !t.trashed && t.status == mdm_models::DownloadState::Paused,
                    "queued" => !t.trashed && t.status == mdm_models::DownloadState::Queued,
                    _ => !t.trashed,
                })
                .filter(|t| {
                    search.is_empty()
                        || t.name.to_ascii_lowercase().contains(&search)
                        || t.url.to_ascii_lowercase().contains(&search)
                })
                .take(limit)
                .map(task_to_json)
                .collect();
            (200, "OK", json!({"downloads": items, "count": items.len()}))
        }
        "get" => {
            let id = req.get("id").and_then(Value::as_str).unwrap_or("");
            let snap = manager.snapshot().await;
            match snap.tasks.iter().find(|t| t.id == id) {
                Some(t) => (200, "OK", task_to_json(t)),
                None => (404, "Not Found", json!({"error": "download not found"})),
            }
        }
        "pause" => {
            let all = req.get("all").and_then(Value::as_bool).unwrap_or(false);
            if all {
                let ids: Vec<String> = manager
                    .snapshot()
                    .await
                    .tasks
                    .into_iter()
                    .filter(|t| t.status.can_pause())
                    .map(|t| t.id)
                    .collect();
                for id in &ids {
                    let _ = manager.pause_task(id).await;
                }
                return (200, "OK", json!({"paused": ids.len()}));
            }
            let ids = string_list(req, "ids");
            for id in &ids {
                let _ = manager.pause_task(id).await;
            }
            (200, "OK", json!({"paused": ids.len()}))
        }
        "resume" => {
            let all = req.get("all").and_then(Value::as_bool).unwrap_or(false);
            if all {
                let ids: Vec<String> = manager
                    .snapshot()
                    .await
                    .tasks
                    .into_iter()
                    .filter(|t| t.status.can_resume())
                    .map(|t| t.id)
                    .collect();
                for id in &ids {
                    let _ = manager.resume_task(id).await;
                }
                return (200, "OK", json!({"resumed": ids.len()}));
            }
            let ids = string_list(req, "ids");
            for id in &ids {
                let _ = manager.resume_task(id).await;
            }
            (200, "OK", json!({"resumed": ids.len()}))
        }
        "remove" => {
            let ids = string_list(req, "ids");
            for id in &ids {
                let _ = manager.remove_task(id, false).await;
            }
            (200, "OK", json!({"removed": ids.len()}))
        }
        "stats" => {
            let stats = manager.load_statistics().unwrap_or_default();
            (
                200,
                "OK",
                serde_json::to_value(stats).unwrap_or_else(|_| json!({})),
            )
        }
        "queues" => {
            let snap = manager.snapshot().await;
            (
                200,
                "OK",
                json!({"config": snap.queue_config, "items": snap.queue_items.len()}),
            )
        }
        "queue_start" | "queue_stop" => {
            let q = req
                .get("queue")
                .and_then(Value::as_str)
                .unwrap_or("general");
            let kind = QueueKind::from_str_lossy(q);
            let run = cmd == "queue_start";
            let target = if run {
                QueueRunState::Running
            } else {
                QueueRunState::Paused
            };
            manager.queue_set_state(kind, target).await;
            (
                200,
                "OK",
                json!({"ok": true, "queue": kind.as_str(), "running": run}),
            )
        }
        "limit" => {
            let mbps = req
                .get("megabytes_per_second")
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            if mbps < 0.0 {
                return (
                    400,
                    "Bad Request",
                    json!({"error": "limit cannot be negative"}),
                );
            }
            let bps = if mbps == 0.0 {
                None
            } else {
                Some((mbps * 1024.0 * 1024.0) as u64)
            };
            let mut settings = manager.snapshot().await.settings;
            settings.network.global_download_limit_bps = bps;
            match manager.update_settings(settings).await {
                Ok(()) => (200, "OK", json!({"ok": true, "limit_bps": bps})),
                Err(e) => (
                    500,
                    "Internal Server Error",
                    json!({"error": e.to_string()}),
                ),
            }
        }
        other => (
            400,
            "Bad Request",
            json!({"error": format!("unknown cmd '{other}'")}),
        ),
    }
}

fn task_to_json(t: &mdm_models::DownloadTask) -> Value {
    json!({
        "id": t.id,
        "name": t.name,
        "url": t.url,
        "engine": t.engine.as_str(),
        "status": t.status.as_str(),
        "category": t.category.label(),
        "path": t.file_path.to_string_lossy(),
        "downloaded_bytes": t.downloaded_size,
        "total_bytes": t.total_size,
        "speed_bps": t.speed_bps,
        "eta_seconds": t.eta_seconds,
        "progress": t.progress_fraction(),
        "pinned": t.pinned,
        "trashed": t.trashed,
    })
}

fn string_list(req: &Value, key: &str) -> Vec<String> {
    req.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

async fn write_json_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    payload: &Value,
) -> std::io::Result<()> {
    let body = serde_json::to_string(payload).unwrap_or_else(|_| "{}".to_string());
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(body.as_bytes()).await?;
    stream.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_time_eq_works() {
        assert!(constant_time_eq("abc123", "abc123"));
        assert!(!constant_time_eq("abc123", "abc124"));
        assert!(!constant_time_eq("short", "longer"));
    }
}
