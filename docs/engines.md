# MDM Download Engines & Security

MDM runs three distinct download backends behind the `DownloadEngine` trait (`mdm-engines`), plus a verified component manager for external runtimes.

---

## 1. Custom Rust HTTP / HTTPS / FTP Engine (`HttpEngine`)

Located in [`crates/mdm-engines/src/http/mod.rs`](../crates/mdm-engines/src/http/mod.rs):

- **URL Probing & Safe Redirects**:
  - Probes URLs with `HEAD` first, falling back to `GET` with `Range: bytes=0-0` if `HEAD` does not yield usable size metadata.
  - Uses manual redirect handling (`send_with_safe_redirects`, up to 10 hops) paired with `SafeDnsResolver` (`reqwest::dns::Resolve`). Every resolved IP and redirect hop is checked against private, loopback, link-local, and cloud-metadata IP/host blocklists unless `allow_local_targets` is set (tests only).
  - Strips `Authorization` and `Cookie` headers whenever redirects cross origins (`scheme` + `host` + `port_or_known_default`), including when transitioning from a redirected `probe.final_url` into download workers.
- **Segmented Multi-Connection Downloads**:
  - Files with `Accept-Ranges: bytes` and size `>= 512 KiB` are split into 1–32 non-overlapping `DownloadSegment` byte ranges.
  - Verifies `HTTP 206 Partial Content` and `Content-Range` consistency per segment; falls back cleanly to single-connection streaming if a server ignores `Range`.
  - Pre-allocates `.mdm-partial` files with Windows `FSCTL_SET_SPARSE` before `set_len`, opens without `.truncate(true)`, reuses cached `reqwest::Client` instances, and batches writes via a 128 KiB reusable buffer (`WRITE_BUFFER_BYTES`) across `seek_write` calls.
  - Guards against premature EOF infinite loops in both segmented and single-stream workers using bounded retry tracking.
- **Resume Validation & Completion**:
  - `validators_match` verifies `total_size` and strong `ETag` / `Last-Modified` validators on resume (weak `W/` ETags or missing validators restart from byte 0 to prevent file corruption).
  - Verifies final byte count and optional SHA-256 digest before atomically promoting `.mdm-partial` to the target path.
- **Credentials & Proxies**:
  - Decrypts stored cookies, HTTP Basic auth passwords, and `Authorization` headers via Windows DPAPI; surfaces decryption failures explicitly as `ErrorCategory::AuthenticationFailure`.
  - Validates proxy schemes (`http`, `https`, `socks5`, `socks5h`) and redacts credentials in error logs.

---

## 2. Online Video & Audio Engine (`YtDlpEngine`)

Located in [`crates/mdm-engines/src/ytdlp/mod.rs`](../crates/mdm-engines/src/ytdlp/mod.rs):

- **Async Inspection**: Invokes `yt-dlp --dump-single-json --flat-playlist --no-warnings` with an explicit 90s timeout to gather video formats, audio bitrates, subtitles (`subtitles` + `automatic_captions`), thumbnails, and playlist entries.
- **Download & Post-Processing**:
  - Maps `VideoQualityPreset` / `VideoOutputFormat` / `AudioOutputFormat` into clean `-f` format selectors (`ffmpeg` muxing for MP4/MKV/WebM or audio extraction for MP3/M4A/WAV/FLAC/Opus).
  - Configures `--ffmpeg-location`, managed `Deno` runtime path (`--js-runtimes deno:<path>` when available), and `--downloader-args ffmpeg_i:-reconnect 1 -reconnect_streamed 1 -reconnect_delay_max 5` for stream stability.
  - Parses structured `MDM_PROG|...` progress lines and `MDM_FINAL:` output markers.
- **Security & Process Lifecycle**:
  - Sanitizes `extra_ytdlp_args` via `split_shell_args` + `sanitize_extra_ytdlp_args`, rejecting arbitrary command/path overrides (`--exec`, `--postprocessor-args`, `--config-location`, `-P`, `-o`, etc.).
  - Enforces an explicit browser allowlist for `--cookies-from-browser`.
  - Terminates process trees cleanly on pause/cancel and removes `.part` / `.ytdl` temporary artifacts only after `child.wait()` completes.

---

## 3. BitTorrent & Magnet Engine (`Aria2Engine`)

Located in [`crates/mdm-engines/src/aria2/mod.rs`](../crates/mdm-engines/src/aria2/mod.rs) and [`crates/mdm-engines/src/bencode.rs`](../crates/mdm-engines/src/bencode.rs):

- **Pure-Rust Bencode Pre-Inspection**: Parses `.torrent` files directly in `bencode.rs` (with `MAX_BENCODE_DEPTH = 64` recursion limit and overflow-checked indexing) to show file lists, total size, trackers, and executable-file warnings before adding a task.
- **HTTP `.torrent` Preview Protection**: Fetching remote `.torrent` files uses `SafeDnsResolver` + `send_with_safe_redirects`.
- **Isolated Localhost JSON-RPC Daemon**:
  - Spawns `aria2c.exe` bound strictly to `127.0.0.1` (`rpc-listen-all=false`) authenticated with a per-session random `rpc-secret` written to a short-lived temp config file (`--conf-path <temp>`, deleted automatically right after startup via `TempConfGuard` because `aria2c` does not support `--conf-path=-` on Windows) so secrets never appear on the command line.
  - Passes `bt-load-saved-metadata=true`, `bt-remove-unselected-file=true`, `rpc-save-upload-metadata=true`, and optional global proxy flags (`all-proxy*`), with newline sanitization on proxy values.
  - Detects premature daemon exit via `child.try_wait()` and kills unresponsive daemon children if RPC readiness times out.
- **Interactive Control**:
  - Handles magnet metadata-to-swarm `followedBy` GID transitions.
  - Supports runtime selective file updates (`aria2.changeOption`), peer/seed/ratio telemetry, automatic seed ratio limits, and `stop_seeding` (`TorrentCancelMode::FinishSeeding` → `Completed`).
  - Resolves `final_path` accurately to the actual downloaded file or torrent root folder without collapsing to `save_dir`.

---

## 4. Managed Components Updater (`components/`)

Located in [`crates/mdm-engines/src/components/`](../crates/mdm-engines/src/components/):

- Manages four Windows components from strict upstream GitHub repositories (`registry.rs`):
  - **yt-dlp** (`yt-dlp/yt-dlp`) — Direct executable (`yt-dlp_arm64.exe` on ARM64, `yt-dlp.exe` on x64) + SHA2-256 verification file
  - **FFmpeg & FFprobe** (`GyanD/codexffmpeg`) — ZIP archive + `.sha256` verification (x64; runs via emulation on Windows 11 ARM64)
  - **aria2** (`aria2/aria2`) — ZIP archive + pinned SHA-256 digest (x64; runs via emulation on Windows 11 ARM64)
  - **Deno** (`denoland/deno`) — ZIP archive (`deno-aarch64-pc-windows-msvc.zip` on ARM64, `deno-x86_64-pc-windows-msvc.zip` on x64) + `.sha256sum` verification
- Every archive download uses `max_tls_version(TLS 1.2)` with IPv4-first `SafeDnsResolver` (NAT64 `64:ff9b::/96` compatible), enforces host/URL allowlists, verifies SHA-256 digests (preferring inline API `digest` and supporting PowerShell `Get-FileHash` manifests), checks PE headers (`e_lfanew` + `PE\0\0`, accepting `x64` on x64 and `ARM64`/`x64` on ARM64), guards against ZIP-slip path traversal and ZIP64, rejects multi-disk ZIPs, enforces `MAX_ZIP_ENTRIES = 10,000`, supports `CancellationToken` cancellation, and supports atomic install, update, rollback, repair, and uninstall.

---

## 5. Built-in App Self-Updater (`app_update.rs`)

Located in [`crates/mdm-engines/src/app_update.rs`](../crates/mdm-engines/src/app_update.rs):

- Checks `https://api.github.com/repos/ggmask/mdm/releases/latest` using the same hardened GitHub HTTP client (`SafeDnsResolver` + `max_tls_version(TLS 1.2)`).
- Selects architecture-matching `setup-{arch}-v*.exe` / `portable-{arch}-v*.exe` release assets (with legacy `mdm-installer-v*.exe` / `mdm-portable-v*.exe` fallback), streams downloads with cancellation and progress reporting, verifies optional GitHub SHA-256 `digest` and PE headers, and atomically finalizes files before launching the installer or revealing the portable binary.
