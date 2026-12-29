use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use mdm_models::{
    DownloadId, DownloadState, DownloadTask, DuplicatePolicy, EngineMetadata, ErrorCategory,
    PlaylistEntry, StructuredError, VideoAnalysis, VideoFormatInfo, VideoQualityPreset,
    VideoTaskMetadata,
};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::{Mutex, RwLock};
use tokio_util::sync::CancellationToken;

use crate::security::{
    redact_sensitive_text, redact_url_for_logs, sanitize_filename, validate_url,
};
use crate::traits::{DownloadEngine, EngineCapabilities, EngineUpdate, EngineUpdateTx};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

#[derive(Debug, Clone)]
pub struct YtDlpConfig {
    pub ytdlp_path: Option<PathBuf>,
    pub ffmpeg_path: Option<PathBuf>,
    pub deno_path: Option<PathBuf>,
    pub extra_args: Vec<String>,
    pub global_download_limit_bps: Option<u64>,
    pub proxy_url: Option<String>,
}

struct ActiveVideoProcess {
    cancel_token: CancellationToken,
    cancel_delete_parts: bool,
    state: DownloadState,
    pid: Option<u32>,
}

pub struct YtDlpEngine {
    config: Arc<RwLock<YtDlpConfig>>,
    active: Arc<Mutex<HashMap<DownloadId, Arc<Mutex<ActiveVideoProcess>>>>>,
}

impl YtDlpEngine {
    pub fn new(config: YtDlpConfig) -> Self {
        Self {
            config: Arc::new(RwLock::new(config)),
            active: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub async fn update_config(&self, config: YtDlpConfig) {
        *self.config.write().await = config;
    }

    /// Asynchronously extracts metadata, formats, resolutions, subtitles, and playlist entries.
    pub async fn analyze_url(
        &self,
        raw_url: &str,
        analyze_playlist: bool,
        cookies_from_browser: Option<&str>,
        cookies_file: Option<&str>,
        custom_headers: &std::collections::BTreeMap<String, String>,
    ) -> Result<VideoAnalysis, StructuredError> {
        validate_url(raw_url, false, false)?;
        let cfg = self.config.read().await.clone();
        let ytdlp_bin = cfg.ytdlp_path.ok_or_else(|| {
            StructuredError::engine_unavailable(
                "yt-dlp",
                "yt-dlp executable path is not configured or missing.",
            )
        })?;

        let mut cmd = Command::new(&ytdlp_bin);
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd.kill_on_drop(true);

        cmd.arg("--dump-single-json")
            .arg("--no-warnings")
            .arg("--skip-download")
            .arg("--no-check-formats")
            .arg("--socket-timeout")
            .arg("15");

        if analyze_playlist || is_explicit_playlist_url(raw_url) {
            cmd.arg("--flat-playlist")
                .arg("--yes-playlist")
                .arg("--playlist-end")
                .arg("200");
        } else {
            cmd.arg("--no-playlist");
        }

        if let Some(deno_path) = cfg.deno_path.clone().or_else(discover_deno_binary) {
            cmd.arg("--js-runtimes")
                .arg(format!("deno:{}", deno_path.display()));
        }

        if let Some(ref proxy) = cfg.proxy_url
            && !proxy.trim().is_empty()
        {
            cmd.arg("--proxy").arg(proxy.trim());
        }
        if let Some(browser) = sanitize_browser_cookie_source(cookies_from_browser) {
            cmd.arg("--cookies-from-browser").arg(browser);
        }
        if let Some(cfile) = cookies_file.filter(|s| !s.trim().is_empty()) {
            cmd.arg("--cookies").arg(cfile);
        }
        for (k, v) in custom_headers {
            cmd.arg("--add-header").arg(format!("{k}:{v}"));
        }
        cmd.arg("--").arg(raw_url);

        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

        let output = tokio::time::timeout(Duration::from_secs(45), cmd.output())
            .await
            .map_err(|_| {
                StructuredError::new(
                    ErrorCategory::ConnectionTimeout,
                    "Video analysis timed out after 45 seconds.",
                    format!("URL: {}", redact_url_for_logs(raw_url)),
                    "The site or network took too long to respond. Retry analysis, or check your connection and yt-dlp version.",
                    true,
                )
            })?
            .map_err(|e| {
                StructuredError::engine_unavailable("yt-dlp", format!("Failed to spawn yt-dlp: {e}"))
            })?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).to_string();
            let redacted_tail = tail_redacted_stderr(&stderr, 600);
            tracing::warn!(
                url = %redact_url_for_logs(raw_url),
                stderr = %redacted_tail,
                "yt-dlp URL analysis failed"
            );
            return Err(classify_ytdlp_error(&stderr));
        }

        let json_str = String::from_utf8_lossy(&output.stdout);
        parse_ytdlp_analysis_json(&json_str, raw_url)
    }

    async fn spawn_download(
        &self,
        task: DownloadTask,
        tx: EngineUpdateTx,
        is_resume: bool,
    ) -> Result<(), StructuredError> {
        let cfg = self.config.read().await.clone();
        let ytdlp_bin = cfg.ytdlp_path.clone().ok_or_else(|| {
            StructuredError::engine_unavailable(
                "yt-dlp",
                "yt-dlp executable is missing. Open Settings -> Components to install or locate it.",
            )
        })?;

        let EngineMetadata::Video(meta) = task.metadata.clone() else {
            return Err(StructuredError::new(
                ErrorCategory::Internal,
                "Invalid metadata for video engine.",
                "Expected VideoTaskMetadata",
                "Recreate download task.",
                false,
            ));
        };

        let task_id = task.id.clone();
        let cancel_token = CancellationToken::new();
        let handle = Arc::new(Mutex::new(ActiveVideoProcess {
            cancel_token: cancel_token.clone(),
            cancel_delete_parts: false,
            state: if is_resume {
                DownloadState::Resuming
            } else {
                DownloadState::Preparing
            },
            pid: None,
        }));

        {
            let mut active = self.active.lock().await;
            if let Some(prev) = active.insert(task_id.clone(), handle.clone()) {
                prev.lock().await.cancel_token.cancel();
            }
        }

        let active_map = self.active.clone();
        tokio::spawn(async move {
            let res = run_ytdlp_process(
                task,
                meta,
                ytdlp_bin,
                cfg,
                cancel_token.clone(),
                handle.clone(),
                tx.clone(),
            )
            .await;

            let delete_parts = handle.lock().await.cancel_delete_parts;
            {
                let mut active = active_map.lock().await;
                active.remove(&task_id);
            }

            match res {
                Ok(Some(final_path)) => {
                    let size = tokio::fs::metadata(&final_path)
                        .await
                        .map(|m| m.len())
                        .unwrap_or(0);
                    let _ = tx.send(EngineUpdate::Completed {
                        task_id,
                        final_path,
                        total_size: size,
                        checksum_verified: None,
                    });
                }
                Ok(None) => {
                    if delete_parts {
                        let _ = tx.send(EngineUpdate::Cancelled { task_id });
                    } else {
                        let _ = tx.send(EngineUpdate::StateChanged {
                            task_id,
                            state: DownloadState::Paused,
                        });
                    }
                }
                Err(err) => {
                    if cancel_token.is_cancelled() {
                        if delete_parts {
                            let _ = tx.send(EngineUpdate::Cancelled { task_id });
                        } else {
                            let _ = tx.send(EngineUpdate::StateChanged {
                                task_id,
                                state: DownloadState::Paused,
                            });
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
impl DownloadEngine for YtDlpEngine {
    fn capabilities(&self) -> EngineCapabilities {
        EngineCapabilities {
            supports_pause_resume: true,
            supports_multi_connection: false,
            supports_speed_limit: true,
            supports_upload_limit: false,
            supports_selective_files: true,
        }
    }

    async fn start(&self, task: DownloadTask, tx: EngineUpdateTx) -> Result<(), StructuredError> {
        self.spawn_download(task, tx, false).await
    }

    async fn pause(&self, id: &str) -> Result<(), StructuredError> {
        let map = self.active.lock().await;
        if let Some(h) = map.get(id) {
            let mut guard = h.lock().await;
            guard.cancel_delete_parts = false;
            guard.state = DownloadState::Pausing;
            guard.cancel_token.cancel();
        }
        Ok(())
    }

    async fn resume(&self, task: DownloadTask, tx: EngineUpdateTx) -> Result<(), StructuredError> {
        self.spawn_download(task, tx, true).await
    }

    async fn cancel(&self, id: &str) -> Result<(), StructuredError> {
        let map = self.active.lock().await;
        if let Some(h) = map.get(id) {
            let mut guard = h.lock().await;
            guard.cancel_delete_parts = true;
            guard.state = DownloadState::Cancelled;
            guard.cancel_token.cancel();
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
async fn run_ytdlp_process(
    task: DownloadTask,
    mut meta: VideoTaskMetadata,
    ytdlp_bin: PathBuf,
    cfg: YtDlpConfig,
    cancel_token: CancellationToken,
    handle: Arc<Mutex<ActiveVideoProcess>>,
    tx: EngineUpdateTx,
) -> Result<Option<PathBuf>, StructuredError> {
    crate::security::validate_url(&task.url, false, false)?;
    tokio::fs::create_dir_all(&task.save_dir)
        .await
        .map_err(|e| StructuredError::permission_denied(e.to_string()))?;

    let mut cmd = crate::process::silent_command(&ytdlp_bin);

    cmd.arg("--newline")
        .arg("--progress")
        .arg("--continue")
        .arg("--no-warnings")
        .arg("--windows-filenames")
        .arg("--concurrent-fragments")
        .arg("4")
        .arg("--socket-timeout")
        .arg("20")
        .arg("--retries")
        .arg("3")
        .arg("--fragment-retries")
        .arg("5")
        .arg("--retry-sleep")
        .arg("fragment:exp=1:10")
        .arg("--downloader-args")
        .arg("ffmpeg_i:-reconnect 1 -reconnect_streamed 1 -reconnect_delay_max 5")
        .arg("--progress-template")
        .arg("download:MDM_PROG|%(progress.status)s|%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.total_bytes_estimate)s|%(progress.speed)s|%(progress.eta)s")
        .arg("--print")
        .arg("after_move:MDM_FINAL:%(filepath)s");

    if let Some(deno_path) = cfg.deno_path.clone().or_else(discover_deno_binary) {
        cmd.arg("--js-runtimes")
            .arg(format!("deno:{}", deno_path.display()));
    }

    if let Some(ref ffmpeg) = cfg.ffmpeg_path
        && let Some(dir) = ffmpeg.parent()
    {
        cmd.arg("--ffmpeg-location").arg(dir);
    }

    if let Some(ref proxy) = cfg.proxy_url
        && !proxy.trim().is_empty()
    {
        cmd.arg("--proxy").arg(proxy.trim());
    }

    if meta.audio_only {
        cmd.arg("-f").arg("bestaudio/best");
        cmd.arg("-x");
        let afmt_str = meta.audio_format.as_deref().unwrap_or("best");
        if afmt_str != "best" {
            cmd.arg("--audio-format").arg(afmt_str);
        }
        if matches!(afmt_str, "mp3" | "m4a")
            && let Some(kbps) = meta.audio_bitrate_kbps
        {
            cmd.arg("--audio-quality").arg(format!("{kbps}K"));
        }
    } else {
        if let Some(ref fid) = meta.format_id
            && !fid.trim().is_empty()
        {
            cmd.arg("-f").arg(fid);
        } else {
            let expr = if let Some(preset) = meta.quality_preset {
                build_format_selector_for_preset(preset, &meta.output_format)
            } else {
                build_format_selector(&meta.quality_label, &meta.output_format)
            };
            cmd.arg("-f").arg(expr);
        }
        if !meta.output_format.is_empty() {
            cmd.arg("--merge-output-format").arg(&meta.output_format);
        }
    }

    if meta.embed_subtitles || meta.external_subtitles {
        cmd.arg("--write-subs");
        if meta.auto_subtitles {
            cmd.arg("--write-auto-subs");
        }
        if !meta.subtitle_lang.trim().is_empty() {
            cmd.arg("--sub-langs").arg(meta.subtitle_lang.trim());
        }
        if meta.embed_subtitles && !meta.audio_only {
            cmd.arg("--embed-subs");
        }
        if meta.external_subtitles {
            cmd.arg("--convert-subs").arg("srt");
        }
    }
    if meta.embed_thumbnail {
        cmd.arg("--embed-thumbnail");
    }
    if meta.embed_metadata {
        cmd.arg("--embed-metadata");
    }
    if meta.embed_chapters {
        cmd.arg("--embed-chapters");
    }
    match meta.sponsorblock {
        mdm_models::SponsorBlockMode::Off => {}
        mdm_models::SponsorBlockMode::Mark => {
            cmd.arg("--sponsorblock-mark").arg("all");
        }
        mdm_models::SponsorBlockMode::Remove => {
            cmd.arg("--sponsorblock-remove").arg("all");
        }
    }
    if !meta.audio_only
        && let Some(codec_tok) = meta.preferred_codec.ytdlp_token()
    {
        cmd.arg("-S").arg(format!("vcodec:{codec_tok}"));
    }
    if meta.remux_to_mp4 && !meta.audio_only {
        cmd.arg("--remux-video").arg("mp4");
    }
    if let (Some(start), Some(end)) = (
        meta.section_start
            .as_deref()
            .filter(|s| !s.trim().is_empty()),
        meta.section_end.as_deref().filter(|s| !s.trim().is_empty()),
    ) {
        cmd.arg("--download-sections")
            .arg(format!("*{}-{}", start.trim(), end.trim()));
    }
    let url_is_playlist = meta.playlist_index.is_none() && is_explicit_playlist_url(&task.url);
    let is_multi_playlist = meta
        .playlist_items_spec
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
        || url_is_playlist;
    if let Some(ref items) = meta.playlist_items_spec
        && !items.trim().is_empty()
    {
        cmd.arg("--yes-playlist").arg("--playlist-items").arg(items);
    } else if url_is_playlist {
        cmd.arg("--yes-playlist");
    } else {
        cmd.arg("--no-playlist");
    }

    let rate_limit = task.max_speed_bps.or(cfg.global_download_limit_bps);
    if let Some(bps) = rate_limit
        && bps > 0
    {
        cmd.arg("--limit-rate").arg(bps.to_string());
    }

    // Credentials are passed as arguments to local process and never emitted to logs.
    if let Some(browser) = sanitize_browser_cookie_source(meta.cookies_from_browser.as_deref()) {
        cmd.arg("--cookies-from-browser").arg(browser);
    }
    if let Some(ref cfile) = meta.cookies_file_path
        && !cfile.trim().is_empty()
    {
        cmd.arg("--cookies").arg(cfile);
    }
    for (k, v) in &meta.custom_headers {
        if k.contains(['\r', '\n']) || v.contains(['\r', '\n']) {
            return Err(StructuredError::invalid_url(
                "Custom HTTP header contains invalid newline characters.",
            ));
        }
        cmd.arg("--add-header").arg(format!("{k}:{v}"));
    }

    for extra in sanitize_extra_ytdlp_args(&cfg.extra_args) {
        cmd.arg(extra);
    }

    match meta.duplicate_policy {
        Some(DuplicatePolicy::Overwrite) => {
            cmd.arg("--force-overwrites");
        }
        Some(DuplicatePolicy::Skip) => {
            cmd.arg("--no-overwrites");
        }
        _ => {}
    }

    let safe_base = sanitize_filename(&task.name);
    let fallback_stem = Path::new(&safe_base)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("video")
        .to_string();
    let target_stem = task
        .file_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(&fallback_stem)
        .to_string();

    let out_template = if is_multi_playlist {
        task.save_dir
            .join("%(playlist_index)02d - %(title).160B.%(ext)s")
    } else if fallback_stem == "video_download" {
        task.save_dir.join("%(title).180B.%(ext)s")
    } else {
        // Escape literal `%` so titles like "100% Rust" are not parsed as yt-dlp template fields.
        let escaped_stem = target_stem.replace('%', "%%");
        task.save_dir.join(format!("{escaped_stem}.%(ext)s"))
    };
    cmd.arg("-o").arg(&out_template);
    cmd.arg("--").arg(&task.url);

    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(|e| {
        StructuredError::engine_unavailable("yt-dlp", format!("Failed to spawn yt-dlp: {e}"))
    })?;

    let pid = child.id();
    meta.child_pid = pid;
    let updated_meta = meta.clone();
    {
        let mut guard = handle.lock().await;
        guard.pid = pid;
        guard.state = DownloadState::Extracting;
    }
    let _ = tx.send(EngineUpdate::MetadataUpdated {
        task_id: task.id.clone(),
        name: None,
        file_path: None,
        metadata: Box::new(EngineMetadata::Video(meta)),
    });
    let _ = tx.send(EngineUpdate::StateChanged {
        task_id: task.id.clone(),
        state: DownloadState::Extracting,
    });

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let mut stderr_lines = Vec::new();
    let stderr_handle = tokio::spawn(async move {
        let mut lines = std::collections::VecDeque::with_capacity(200);
        if let Some(err_stream) = stderr {
            let mut reader = BufReader::new(err_stream);
            let mut buf = Vec::new();
            loop {
                buf.clear();
                match reader.read_until(b'\n', &mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let s = String::from_utf8_lossy(&buf);
                        let trimmed = s.trim_end_matches(['\r', '\n']);
                        if !trimmed.is_empty() {
                            if lines.len() >= 200 {
                                lines.pop_front();
                            }
                            lines.push_back(trimmed.to_string());
                        }
                    }
                }
            }
        }
        lines.into_iter().collect::<Vec<_>>()
    });

    let mut detected_final_path: Option<PathBuf> = None;
    let mut downloading_emitted = false;
    let mut last_progress_emit = std::time::Instant::now() - std::time::Duration::from_secs(1);

    if let Some(out_stream) = stdout {
        let mut reader = BufReader::new(out_stream);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            let bytes_read = tokio::select! {
                _ = cancel_token.cancelled() => {
                    terminate_process_tree(pid, &mut child).await;
                    let delete_parts = handle.lock().await.cancel_delete_parts;
                    if delete_parts {
                        cleanup_part_files(&task.save_dir, &target_stem, is_multi_playlist).await;
                    }
                    return Ok(None);
                }
                res = reader.read_until(b'\n', &mut buf) => match res {
                    Ok(n) => n,
                    Err(_) => break,
                },
            };

            if bytes_read == 0 {
                break;
            }

            let chunk = String::from_utf8_lossy(&buf);
            for raw_line in chunk.split('\r') {
                let line = raw_line.trim();
                if line.is_empty() {
                    continue;
                }

                if let Some(prog) = parse_progress_line(line) {
                    if !downloading_emitted {
                        downloading_emitted = true;
                        handle.lock().await.state = DownloadState::Downloading;
                        let _ = tx.send(EngineUpdate::StateChanged {
                            task_id: task.id.clone(),
                            state: DownloadState::Downloading,
                        });
                    }
                    if last_progress_emit.elapsed() >= std::time::Duration::from_millis(120)
                        || prog
                            .total_bytes
                            .is_some_and(|t| t > 0 && prog.downloaded_bytes >= t)
                    {
                        last_progress_emit = std::time::Instant::now();
                        let _ = tx.send(EngineUpdate::Progress {
                            task_id: task.id.clone(),
                            downloaded_size: prog.downloaded_bytes,
                            total_size: prog.total_bytes,
                            speed_bps: prog.speed_bps,
                            upload_speed_bps: 0,
                            uploaded_size: 0,
                            eta_seconds: prog.eta_secs,
                            connections: 1,
                        });
                    }
                } else if let Some(final_str) = line.strip_prefix("MDM_FINAL:") {
                    let p = PathBuf::from(final_str.trim());
                    if p.exists() {
                        let real_name = if is_multi_playlist {
                            None
                        } else {
                            p.file_stem().and_then(|s| s.to_str()).map(String::from)
                        };
                        let _ = tx.send(EngineUpdate::MetadataUpdated {
                            task_id: task.id.clone(),
                            name: real_name,
                            file_path: Some(p.clone()),
                            metadata: Box::new(EngineMetadata::Video(updated_meta.clone())),
                        });
                        detected_final_path = Some(p);
                    }
                } else if line.contains("[Merger]")
                    || line.contains("[ExtractAudio]")
                    || line.contains("[EmbedThumbnail]")
                    || line.contains("[Metadata]")
                    || line.contains("[EmbedSubtitle]")
                    || line.contains("[VideoRemuxer]")
                    || line.contains("[ModifyChapters]")
                    || line.contains("[MoveFiles]")
                {
                    handle.lock().await.state = DownloadState::PostProcessing;
                    let _ = tx.send(EngineUpdate::StateChanged {
                        task_id: task.id.clone(),
                        state: DownloadState::PostProcessing,
                    });
                } else if !downloading_emitted && line.contains("[download]") {
                    downloading_emitted = true;
                    handle.lock().await.state = DownloadState::Downloading;
                    let _ = tx.send(EngineUpdate::StateChanged {
                        task_id: task.id.clone(),
                        state: DownloadState::Downloading,
                    });
                }
            }
        }
    }

    let status = tokio::select! {
        _ = cancel_token.cancelled() => {
            terminate_process_tree(pid, &mut child).await;
            let delete_parts = handle.lock().await.cancel_delete_parts;
            if delete_parts {
                cleanup_part_files(&task.save_dir, &target_stem, is_multi_playlist).await;
            }
            return Ok(None);
        }
        s = child.wait() => s.map_err(|e| {
            StructuredError::new(ErrorCategory::Internal, "yt-dlp process wait failed", e.to_string(), "Retry download.", true)
        })?,
    };

    if let Ok(lines) = stderr_handle.await {
        stderr_lines = lines;
    }

    if !status.success() {
        let joined = stderr_lines.join("\n");
        let redacted_tail = tail_redacted_stderr(&joined, 600);
        if !is_multi_playlist
            && let Some(ref p) = detected_final_path
            && p.exists()
            && p.metadata().map(|m| m.len() > 0).unwrap_or(false)
        {
            tracing::warn!(
                task_id = %task.id,
                url = %redact_url_for_logs(&task.url),
                stderr = %redacted_tail,
                "yt-dlp exited non-zero after producing final output file; completing task"
            );
            return Ok(Some(p.clone()));
        }
        tracing::warn!(
            task_id = %task.id,
            url = %redact_url_for_logs(&task.url),
            stderr = %redacted_tail,
            "yt-dlp exited with non-zero status"
        );
        return Err(classify_ytdlp_error(&joined));
    }

    let final_path = detected_final_path.unwrap_or_else(|| task.file_path.clone());
    Ok(Some(final_path))
}

async fn terminate_process_tree(pid: Option<u32>, child: &mut tokio::process::Child) {
    #[cfg(windows)]
    if let Some(p) = pid {
        let mut kill_cmd = crate::process::silent_command("taskkill");
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            kill_cmd.args(["/PID", &p.to_string(), "/T", "/F"]).output(),
        )
        .await;
    }
    let _ = child.kill().await;
    let _ = child.wait().await;
}

async fn cleanup_part_files(dir: &Path, stem: &str, is_multi_playlist: bool) {
    // Never delete arbitrary `.part`/`.ytdl` files belonging to unrelated downloads in `dir`.
    if is_multi_playlist || stem.is_empty() {
        return;
    }
    let prefix_dot = format!("{stem}.");
    if let Ok(mut rd) = tokio::fs::read_dir(dir).await {
        while let Ok(Some(entry)) = rd.next_entry().await {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with(&prefix_dot) && (name.ends_with(".part") || name.ends_with(".ytdl"))
            {
                let _ = tokio::fs::remove_file(entry.path()).await;
            }
        }
    }
}

pub struct ParsedYtDlpProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub speed_bps: u64,
    pub eta_secs: Option<u64>,
}

pub fn parse_progress_line(line: &str) -> Option<ParsedYtDlpProgress> {
    let rest = line.strip_prefix("MDM_PROG|")?;
    let parts: Vec<&str> = rest.split('|').collect();
    if parts.len() < 6 {
        return None;
    }
    let parse_opt_u64 = |s: &str| -> Option<u64> {
        let t = s.trim();
        if t.is_empty() || t == "NA" || t == "None" {
            None
        } else {
            t.parse::<f64>().ok().map(|v| v.max(0.0) as u64)
        }
    };
    let downloaded_bytes = parse_opt_u64(parts[1]).unwrap_or(0);
    let mut total_bytes = parse_opt_u64(parts[2]).or_else(|| parse_opt_u64(parts[3]));
    if parts[0].trim().eq_ignore_ascii_case("finished")
        && total_bytes.is_none()
        && downloaded_bytes > 0
    {
        total_bytes = Some(downloaded_bytes);
    }
    let speed_bps = parse_opt_u64(parts[4]).unwrap_or(0);
    let eta_secs = parse_opt_u64(parts[5]);
    Some(ParsedYtDlpProgress {
        downloaded_bytes,
        total_bytes,
        speed_bps,
        eta_secs,
    })
}

fn preset_from_label(label: &str) -> VideoQualityPreset {
    if label.contains("8K") {
        VideoQualityPreset::Uhd8k
    } else if label.contains("4K") {
        VideoQualityPreset::Uhd4k
    } else if label.contains("1440") {
        VideoQualityPreset::Qhd1440p
    } else if label.contains("1080") {
        VideoQualityPreset::Fhd1080p
    } else if label.contains("720") {
        VideoQualityPreset::Hd720p
    } else if label.contains("480") {
        VideoQualityPreset::Sd480p
    } else if label.contains("360") {
        VideoQualityPreset::Sd360p
    } else if label.contains("240") {
        VideoQualityPreset::Ld240p
    } else if label.contains("Lowest") {
        VideoQualityPreset::Lowest
    } else {
        VideoQualityPreset::Best
    }
}

/// Builds a yt-dlp `-f` format expression from a `VideoQualityPreset`, preferring MP4/M4A when MP4 is chosen.
pub fn build_format_selector_for_preset(preset: VideoQualityPreset, output_format: &str) -> String {
    let prefer_mp4 = output_format.eq_ignore_ascii_case("mp4");
    if preset == VideoQualityPreset::Lowest {
        return if prefer_mp4 {
            "worstvideo[ext=mp4]+worstaudio[ext=m4a]/worstvideo+worstaudio/worst".to_string()
        } else {
            "worstvideo+worstaudio/worst".to_string()
        };
    }
    match preset.height_cap() {
        Some(h) if prefer_mp4 => format!(
            "bestvideo[height<={h}][ext=mp4]+bestaudio[ext=m4a]/bestvideo[height<={h}]+bestaudio/best[height<={h}]/best"
        ),
        Some(h) => format!("bestvideo[height<={h}]+bestaudio/best[height<={h}]/best"),
        None if prefer_mp4 => {
            "bestvideo[ext=mp4]+bestaudio[ext=m4a]/bestvideo+bestaudio/best".to_string()
        }
        None => "bestvideo+bestaudio/best".to_string(),
    }
}

/// Builds a yt-dlp `-f` format expression, preferring MP4/M4A streams when MP4 output is chosen.
pub fn build_format_selector(quality_label: &str, output_format: &str) -> String {
    build_format_selector_for_preset(preset_from_label(quality_label), output_format)
}

/// Returns true for URLs that target a finite playlist/set by default (excluding YouTube `RD` auto-mixes on watch links).
pub fn is_explicit_playlist_url(raw_url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(raw_url.trim()) else {
        return false;
    };
    let path = parsed.path().to_ascii_lowercase();
    if path.contains("/playlist") || path.contains("/sets/") {
        return true;
    }
    let list_id = parsed
        .query_pairs()
        .find(|(k, v)| k == "list" && !v.is_empty())
        .map(|(_, v)| v.into_owned());
    let Some(list_val) = list_id else {
        return false;
    };
    let has_video = parsed.query_pairs().any(|(k, v)| k == "v" && !v.is_empty());
    if !has_video {
        return true;
    }
    // Watch URLs with finite playlists (e.g. PL..., OLAK5uy_..., UU...) default to playlist;
    // YouTube auto-generated Radio/Mixes (RD..., LM) stay single-video unless toggled.
    let upper = list_val.to_ascii_uppercase();
    !upper.starts_with("RD") && upper != "LM"
}

pub fn preset_to_format_expr(preset: VideoQualityPreset) -> String {
    build_format_selector_for_preset(preset, "")
}

pub fn parse_ytdlp_analysis_json(
    raw_json: &str,
    original_url: &str,
) -> Result<VideoAnalysis, StructuredError> {
    let val: serde_json::Value = serde_json::from_str(raw_json).map_err(|e| {
        StructuredError::new(
            ErrorCategory::UnsupportedVideo,
            "Failed to parse video metadata returned by yt-dlp.",
            e.to_string(),
            "Update yt-dlp in Settings -> Components and try again.",
            false,
        )
    })?;

    let title = val
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("Untitled Video")
        .to_string();
    let uploader = val
        .get("uploader")
        .or_else(|| val.get("channel"))
        .and_then(|v| v.as_str())
        .map(String::from);
    let duration_secs = val
        .get("duration")
        .and_then(|v| v.as_f64())
        .map(|d| d.max(0.0) as u64);
    let thumbnail_url = val
        .get("thumbnail")
        .and_then(|v| v.as_str())
        .map(String::from);
    let extractor = val
        .get("extractor")
        .and_then(|v| v.as_str())
        .map(String::from);

    let mut entries = Vec::new();
    let is_playlist = val.get("_type").and_then(|v| v.as_str()) == Some("playlist")
        || val.get("entries").and_then(|v| v.as_array()).is_some();

    if let Some(arr) = val.get("entries").and_then(|v| v.as_array()) {
        for (i, item) in arr.iter().enumerate() {
            let raw_entry_url = item.get("url").and_then(|v| v.as_str());
            let webpage_url = item.get("webpage_url").and_then(|v| v.as_str());
            let id = item.get("id").and_then(|v| v.as_str());
            let ie_key = item.get("ie_key").and_then(|v| v.as_str());

            let entry_url = normalize_playlist_entry_url(
                raw_entry_url,
                webpage_url,
                id,
                ie_key,
                extractor.as_deref(),
                original_url,
            );
            if entry_url.is_empty() {
                continue;
            }
            let title = item
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("Untitled Item")
                .to_string();
            let is_unavailable_placeholder = matches!(
                title.trim(),
                "[Private video]" | "[Deleted video]" | "[Unavailable video]"
            );
            entries.push(PlaylistEntry {
                index: (i + 1) as u32,
                id: id.unwrap_or("").to_string(),
                title,
                url: entry_url,
                duration_secs: item
                    .get("duration")
                    .and_then(|v| v.as_f64())
                    .map(|d| d.max(0.0) as u64),
                uploader: item
                    .get("uploader")
                    .or_else(|| item.get("channel"))
                    .and_then(|v| v.as_str())
                    .map(String::from),
                selected: !is_unavailable_placeholder,
            });
        }
    }

    let mut heights = BTreeSet::new();
    let mut formats = Vec::new();
    if let Some(fmt_arr) = val.get("formats").and_then(|v| v.as_array()) {
        for f in fmt_arr {
            let format_id = f
                .get("format_id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let ext = f
                .get("ext")
                .and_then(|v| v.as_str())
                .unwrap_or("mp4")
                .to_string();
            let height = f.get("height").and_then(|v| v.as_u64()).map(|h| h as u32);
            let width = f.get("width").and_then(|v| v.as_u64()).map(|w| w as u32);
            if let Some(h) = height {
                heights.insert(h);
            }
            let vcodec = f.get("vcodec").and_then(|v| v.as_str()).map(String::from);
            let acodec = f.get("acodec").and_then(|v| v.as_str()).map(String::from);
            let has_video = vcodec.as_deref().is_some_and(|v| v != "none");
            let has_audio = acodec.as_deref().is_some_and(|a| a != "none");

            let resolution = f
                .get("resolution")
                .and_then(|v| v.as_str())
                .map(String::from)
                .unwrap_or_else(|| match (width, height) {
                    (Some(w), Some(h)) => format!("{w}x{h}"),
                    (_, Some(h)) => format!("{h}p"),
                    _ if !has_video && has_audio => "audio only".to_string(),
                    _ => "unknown".to_string(),
                });

            formats.push(VideoFormatInfo {
                format_id,
                ext,
                resolution,
                height,
                width,
                fps: f.get("fps").and_then(|v| v.as_f64()).map(|x| x as f32),
                vcodec,
                acodec,
                abr: f.get("abr").and_then(|v| v.as_f64()).map(|x| x as f32),
                tbr: f.get("tbr").and_then(|v| v.as_f64()).map(|x| x as f32),
                filesize: f
                    .get("filesize")
                    .or_else(|| f.get("filesize_approx"))
                    .and_then(|v| v.as_u64()),
                format_note: f
                    .get("format_note")
                    .and_then(|v| v.as_str())
                    .map(String::from),
                has_video,
                has_audio,
            });
        }
    }

    let mut sub_langs = BTreeSet::new();
    if let Some(subs) = val.get("subtitles").and_then(|v| v.as_object()) {
        for k in subs.keys() {
            sub_langs.insert(k.clone());
        }
    }
    if let Some(auto_subs) = val.get("automatic_captions").and_then(|v| v.as_object()) {
        for k in auto_subs.keys() {
            sub_langs.insert(k.clone());
        }
    }

    Ok(VideoAnalysis {
        url: original_url.to_string(),
        title,
        uploader,
        duration_secs,
        thumbnail_url,
        extractor,
        is_playlist,
        available_heights: heights.into_iter().rev().collect(),
        formats,
        subtitle_langs: sub_langs.into_iter().collect(),
        entries,
    })
}

/// Resolves `--flat-playlist` entry URLs (which may be bare IDs or relative paths) into full URLs.
pub fn normalize_playlist_entry_url(
    raw_entry_url: Option<&str>,
    webpage_url: Option<&str>,
    id: Option<&str>,
    ie_key: Option<&str>,
    playlist_extractor: Option<&str>,
    original_url: &str,
) -> String {
    for cand in [webpage_url, raw_entry_url].into_iter().flatten() {
        let t = cand.trim();
        if t.starts_with("http://") || t.starts_with("https://") {
            return t.to_string();
        }
    }

    let candidate = raw_entry_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| id.map(str::trim).filter(|s| !s.is_empty()))
        .unwrap_or("");
    if candidate.is_empty() {
        return String::new();
    }

    if candidate.starts_with("//") {
        return format!("https:{candidate}");
    }
    if candidate.starts_with('/')
        && let Ok(base) = url::Url::parse(original_url)
        && let Ok(joined) = base.join(candidate)
    {
        return joined.to_string();
    }

    let is_youtube = ie_key.is_some_and(|s| s.to_ascii_lowercase().contains("youtube"))
        || playlist_extractor.is_some_and(|s| s.to_ascii_lowercase().contains("youtube"))
        || original_url.to_ascii_lowercase().contains("youtube.com")
        || original_url.to_ascii_lowercase().contains("youtu.be");

    if is_youtube && !candidate.contains('/') && !candidate.contains(':') {
        return format!("https://www.youtube.com/watch?v={candidate}");
    }

    if original_url.to_ascii_lowercase().contains("vimeo.com")
        && candidate.chars().all(|c| c.is_ascii_digit())
    {
        return format!("https://vimeo.com/{candidate}");
    }

    candidate.to_string()
}

/// Splits a user-provided extra-args string respecting single and double quotes.
pub fn split_shell_args(raw: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;

    for ch in raw.chars() {
        match (quote, ch) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => cur.push(c),
            (None, '"' | '\'') => quote = Some(ch),
            (None, c) if c.is_whitespace() => {
                if !cur.is_empty() {
                    args.push(std::mem::take(&mut cur));
                }
            }
            (None, c) => cur.push(c),
        }
    }
    if !cur.is_empty() {
        args.push(cur);
    }
    args
}

/// Filters out dangerous, credential-exposing, or template-breaking flags from
/// user-supplied extra `yt-dlp` args.
pub fn sanitize_extra_ytdlp_args(raw_args: &[String]) -> Vec<String> {
    const BLOCKED_FLAGS: &[&str] = &[
        "--exec",
        "--exec-before-download",
        "--batch-file",
        "-a",
        "--config-location",
        "--config-locations",
        "--plugin-dirs",
        "--output",
        "-o",
        "--paths",
        "-p",
        "--progress-template",
        "--print",
        "--print-to-file",
        "--alias",
        "--netrc-cmd",
        "--ffmpeg-location",
        "--postprocessor-args",
        "--ppa",
        "--cookies",
        "--cookies-from-browser",
        "--download-archive",
        "--load-info-json",
    ];
    let mut out = Vec::with_capacity(raw_args.len());
    let mut skip_next = false;
    for arg in raw_args {
        let trimmed = arg.trim();
        if trimmed.is_empty() {
            continue;
        }
        if skip_next {
            skip_next = false;
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        let flag_name = lower.split('=').next().unwrap_or(&lower);
        let attached_short =
            (lower.starts_with("-a") && lower.len() > 2 && !lower.starts_with("--"))
                || (lower.starts_with("-o") && lower.len() > 2 && !lower.starts_with("--"))
                || (lower.starts_with("-p") && lower.len() > 2 && !lower.starts_with("--"));
        if BLOCKED_FLAGS.contains(&flag_name) || attached_short {
            if !lower.contains('=') && !attached_short {
                skip_next = true;
            }
            tracing::warn!(flag = %trimmed, "Ignored blocked flag in extra yt-dlp arguments");
            continue;
        }
        out.push(trimmed.to_string());
    }
    out
}

fn sanitize_browser_cookie_source(raw: Option<&str>) -> Option<&'static str> {
    let val = raw?.trim().to_ascii_lowercase();
    match val.as_str() {
        "firefox" => Some("firefox"),
        "edge" => Some("edge"),
        "chrome" => Some("chrome"),
        "brave" => Some("brave"),
        "opera" => Some("opera"),
        "vivaldi" => Some("vivaldi"),
        "chromium" => Some("chromium"),
        "safari" => Some("safari"),
        _ => None,
    }
}

fn discover_deno_binary() -> Option<PathBuf> {
    let exe_name = if cfg!(windows) { "deno.exe" } else { "deno" };
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let cand = dir.join(exe_name);
            if cand.exists() {
                return Some(cand);
            }
        }
    }
    #[cfg(windows)]
    if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
        let winget_dir = PathBuf::from(&local_app).join("Microsoft").join("WinGet");
        let linked = winget_dir.join("Links").join("deno.exe");
        if linked.exists() {
            return Some(linked);
        }
        let pkgs = winget_dir.join("Packages");
        if let Ok(entries) = std::fs::read_dir(&pkgs) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                if name.contains("deno") {
                    let direct = entry.path().join("deno.exe");
                    if direct.exists() {
                        return Some(direct);
                    }
                    if let Ok(sub_entries) = std::fs::read_dir(entry.path()) {
                        for sub in sub_entries.flatten() {
                            let nested = sub.path().join("deno.exe");
                            if nested.exists() {
                                return Some(nested);
                            }
                        }
                    }
                }
            }
        }
    }
    None
}

fn strip_ansi_codes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for seq_c in chars.by_ref() {
                if seq_c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn clean_ytdlp_headline(raw_line: &str) -> String {
    let stripped = strip_ansi_codes(raw_line);
    let mut text = stripped.trim();
    if let Some(rest) = text
        .strip_prefix("ERROR:")
        .or_else(|| text.strip_prefix("error:"))
    {
        text = rest.trim();
    }
    if text.starts_with('[')
        && let Some(bracket_end) = text.find(']')
    {
        let after_bracket = &text[bracket_end + 1..];
        if let Some(colon_pos) = after_bracket.find(": ")
            && colon_pos <= 64
        {
            text = after_bracket[colon_pos + 2..].trim();
        }
    }
    let clean = text.trim();
    if clean.chars().count() > 220 {
        let truncated: String = clean.chars().take(217).collect();
        format!("{truncated}...")
    } else {
        clean.to_string()
    }
}

fn extract_ytdlp_error_line(stderr: &str) -> String {
    let raw = stderr
        .lines()
        .rev()
        .find(|l| {
            let clean = strip_ansi_codes(l);
            clean.contains("ERROR:")
        })
        .or_else(|| stderr.lines().rev().find(|l| !l.trim().is_empty()))
        .unwrap_or("");
    clean_ytdlp_headline(raw)
}

fn tail_redacted_stderr(stderr: &str, max_chars: usize) -> String {
    let clean = strip_ansi_codes(stderr);
    let redacted = redact_sensitive_text(&clean);
    let trimmed = redacted.trim();
    let total_chars = trimmed.chars().count();
    if total_chars <= max_chars {
        return trimmed.to_string();
    }
    let skip = total_chars - max_chars;
    let tail: String = trimmed.chars().skip(skip).collect();
    if let Some(nl) = tail.find('\n') {
        tail[nl + 1..].trim_start().to_string()
    } else {
        tail
    }
}

/// Classifies yt-dlp stderr output into a concise, actionable `StructuredError`.
pub fn classify_ytdlp_error(stderr: &str) -> StructuredError {
    let clean_full = strip_ansi_codes(stderr);
    let lower = clean_full.to_ascii_lowercase();
    let headline = extract_ytdlp_error_line(&clean_full);
    let details = tail_redacted_stderr(&clean_full, 1500);

    if lower.contains("could not copy")
        || lower.contains("cookie database")
        || lower.contains("failed to decrypt")
        || lower.contains("dpapi")
    {
        StructuredError::new(
            ErrorCategory::AuthenticationFailure,
            "Could not read browser cookies because the cookie database is locked or encrypted.",
            details,
            "Close Chrome/Edge completely before downloading, use Firefox cookies, or supply a Netscape cookies.txt file.",
            false,
        )
    } else if lower.contains("sign in to confirm your age")
        || lower.contains("age-restricted")
        || lower.contains("inappropriate for some users")
    {
        StructuredError::new(
            ErrorCategory::AuthenticationFailure,
            "This video is age-restricted and requires signed-in account cookies.",
            details,
            "Select a signed-in browser in Authentication (with Chrome/Edge closed) or attach a cookies.txt file.",
            false,
        )
    } else if lower.contains("members-only") || lower.contains("join this channel") {
        StructuredError::new(
            ErrorCategory::AuthenticationFailure,
            "This video is restricted to channel members or paid subscribers.",
            details,
            "Sign in with an eligible account and supply browser cookies (browser closed) or a cookies.txt file.",
            false,
        )
    } else if lower.contains("sign in to confirm")
        || lower.contains("not a bot")
        || lower.contains("login required")
        || lower.contains("http error 401")
    {
        StructuredError::new(
            ErrorCategory::AuthenticationFailure,
            "The site requested sign-in or bot verification.",
            details,
            "Select browser cookies (with that browser closed) or a Netscape cookies.txt file in Authentication options.",
            false,
        )
    } else if lower.contains("not available in your country")
        || lower.contains("available in your country")
        || lower.contains("geo-restricted")
        || lower.contains("geo-blocked")
    {
        StructuredError::new(
            ErrorCategory::UnsupportedVideo,
            "This video is geo-restricted and not available in your region.",
            details,
            "Connect through a VPN/proxy in an allowed region or verify the URL in your browser.",
            false,
        )
    } else if lower.contains("private video")
        || lower.contains("video unavailable")
        || lower.contains("this video has been removed")
        || lower.contains("uploader has not made this video available")
        || lower.contains("copyright")
        || lower.contains("account associated with this video has been terminated")
    {
        StructuredError::new(
            ErrorCategory::UnsupportedVideo,
            if headline.is_empty() {
                "This video is private, removed, or unavailable.".to_string()
            } else {
                headline
            },
            details,
            "Confirm you can view the video in your browser (add cookies if private) or try another video.",
            false,
        )
    } else if lower.contains("live event will begin")
        || lower.contains("premieres in")
        || lower.contains("is a live stream")
        || lower.contains("not currently live")
    {
        StructuredError::new(
            ErrorCategory::UnsupportedVideo,
            if headline.is_empty() {
                "This premiere or live stream is not ready to download yet.".to_string()
            } else {
                headline
            },
            details,
            "Wait until the premiere or broadcast finishes and try again.",
            true,
        )
    } else if lower.contains("js challenge")
        || lower.contains("n challenge")
        || lower.contains("signature solving failed")
        || lower.contains("no supported javascript runtime")
        || lower.contains("ejs")
    {
        StructuredError::new(
            ErrorCategory::EngineUnavailable,
            "YouTube JavaScript challenge solver failed or is outdated.",
            details,
            "Update yt-dlp in Settings -> Components and verify Deno is installed.",
            false,
        )
    } else if lower.contains("ffmpeg is not installed")
        || lower.contains("ffmpeg not found")
        || lower.contains("ffprobe is not installed")
        || lower.contains("ffprobe not found")
        || lower.contains("merging of multiple formats but ffmpeg")
    {
        StructuredError::engine_unavailable("FFmpeg", details)
    } else if lower.contains("requested format is not available")
        || lower.contains("no video formats found")
        || lower.contains("only images are available")
    {
        StructuredError::new(
            ErrorCategory::UnsupportedVideo,
            "The requested quality or format is not available for this video.",
            details,
            "Select 'Best Available' quality or try a different container/format.",
            false,
        )
    } else if lower.contains("http error 429") || lower.contains("too many requests") {
        StructuredError::new(
            ErrorCategory::NetworkUnavailable,
            "Rate limited by the video server (HTTP 429 Too Many Requests).",
            details,
            "Wait a few minutes before retrying, reduce simultaneous downloads, or use signed-in cookies.",
            true,
        )
    } else if lower.contains("unsupported url") {
        StructuredError::new(
            ErrorCategory::UnsupportedVideo,
            "This URL is not supported by the installed version of yt-dlp.",
            details,
            "Check for a yt-dlp update in Settings -> Components or verify the URL.",
            false,
        )
    } else if lower.contains("http error 403") {
        StructuredError::http_status(403, details)
    } else if lower.contains("http error 404") {
        StructuredError::http_status(404, details)
    } else if lower.contains("no space left on device")
        || lower.contains("disk full")
        || lower.contains("errno 28")
    {
        StructuredError::disk_full(details)
    } else if lower.contains("permission denied")
        || lower.contains("errno 13")
        || lower.contains("winerror 5")
    {
        StructuredError::permission_denied(details)
    } else if lower.contains("timed out") {
        StructuredError::timeout(details)
    } else if lower.contains("urlopen error")
        || lower.contains("getaddrinfo failed")
        || lower.contains("connection reset")
        || lower.contains("connection refused")
        || lower.contains("network is unreachable")
        || lower.contains("incomplete read")
    {
        StructuredError::network_unavailable(details)
    } else {
        StructuredError::new(
            ErrorCategory::UnsupportedVideo,
            if headline.is_empty() {
                "yt-dlp could not complete the video operation.".to_string()
            } else {
                headline
            },
            details,
            "Review technical details, check your URL/cookies, or update yt-dlp in Settings -> Components.",
            true,
        )
    }
}
