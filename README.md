# Mask Download Manager (MDM)

A fast, lightweight, native Windows desktop download manager written in Rust using `egui` / `eframe`, Tokio, SQLite (`rusqlite`), and managed `yt-dlp`, `FFmpeg`, `aria2`, and `Deno` runtime engines.

---

## Screenshots

### All Downloads (HTTP, Video & Torrents)
![All Downloads view showing HTTP, video, and torrent tasks](docs/screenshots/downloads.png)

### Live Dashboard & Component Health
![Dashboard view with live throughput graph and component health badges](docs/screenshots/dashboard.png)

### Automated Queue & Bandwidth Scheduler
![Scheduler view for recurring start and pause windows](docs/screenshots/scheduler.png)

### Settings & Verified Component Manager
![Settings Components view for yt-dlp, FFmpeg, aria2, and Deno](docs/screenshots/components.png)

---

## Features

### Direct HTTP / HTTPS / FTP Engine
- **Segmented Multi-Connection Transfers**: Splits eligible `Accept-Ranges: bytes` files (`>= 512 KiB`) across 1–32 concurrent connections with Windows `FSCTL_SET_SPARSE` allocation and 128 KiB buffered positional I/O.
- **Automatic Fallback & Strict Resume**: Falls back cleanly to single-stream downloads when servers ignore `Range` requests; enforces strong `ETag` / `Last-Modified` validation on resume and detects premature EOF cleanly without infinite retries.
- **Integrity & Post-Processing**: Optional SHA-256 checksum verification (`Verifying` stage + on-demand verification in Inspector), `.mdm-partial` atomic rename, category routing rules, filename templates (`{filename}`, `{ext}`, etc.), duplicate handling (`AutoRename`, `Ask`, `Skip`, `Overwrite`), and optional automatic `.zip` extraction.
- **Refresh Expired Links**: Update expired URLs, referers, cookies, or authorization headers in-place without losing existing segment progress.

### Online Video & Audio Downloader
- **Managed `yt-dlp` + `FFmpeg` + `Deno` Stack**: Async video & playlist metadata inspection (`--dump-single-json --flat-playlist`) without blocking the UI.
- **Flexible Format & Quality Selection**: Presets up to 4K/2160p, MP4/MKV/WebM video containers, MP3/M4A/WAV/FLAC/Opus audio extraction, automatic captions & subtitle embedding, thumbnail/metadata/chapter embedding, and subfolder organization for playlists.
- **YouTube JS Challenge & Resilience Support**: Integrated managed `Deno` JS runtime support for `yt-dlp` and FFmpeg reconnect flags for segmented streams.

### BitTorrent & Magnet Client
- **Managed `aria2c` JSON-RPC Daemon**: Binds strictly to `127.0.0.1` with a random per-session `--rpc-secret`, DHT, PEX, peer/seed/ratio tracking, and seeding-ratio stop controls.
- **Pre-Download Bencode Inspection**: Parses `.torrent` files directly in Rust for instant file previews, selective file toggling (including live `aria2.changeOption` updates), and executable-content warnings.

### Queue, Scheduler & Desktop Experience
- **10 Dedicated Views**: Dashboard (live speed graph + stats), All Downloads, Directs, Websites, Torrents, Queue, Scheduler, Completed, Failed, and Settings.
- **Recurring & One-Shot Scheduler**: Automate start/pause queues or bandwidth-limited windows on local schedules.
- **Opt-In Clipboard Monitor**: Classifies direct HTTP/video/magnet URLs with domain ignore lists and prompt/auto-add rules.
- **Native System Integration**: Windows system tray (`--minimized` startup support), coalesced toast notifications, DPAPI credential protection, live light/dark/system themes with 5 accent palettes, database backup/restore, and redacted diagnostics export.

### Security & Hardening
- **SSRF & DNS-Rebinding Guard**: `SafeDnsResolver` validates resolved IPs to block loopback, private, link-local, and cloud-metadata endpoints (`metadata.google.internal`, `metadata.goog`, `instance-data`), and strips `Authorization`/`Cookie` headers across cross-origin redirects.
- **Windows DPAPI Encryption**: Encrypts stored HTTP passwords, auth headers, cookies, and proxy credentials (`dpapi:v1:`) at rest and redacts secrets from logs and backup bundles.
- **Verified Component Downloads**: Downloads third-party engines only from allowlisted official GitHub repositories with mandatory SHA-256 verification, ZIP-slip traversal checks, ZIP entry caps, and PE header verification.

---

## Workspace Architecture

| Crate | Path | Responsibility |
| --- | --- | --- |
| `mdm-app` | [`app/`](app/) | Windows GUI entrypoint (`mdm.exe`), tracing initialization, Tokio runtime bootstrap, `--minimized` handling |
| `mdm-models` | [`crates/mdm-models/`](crates/mdm-models/) | Pure domain models, `DownloadState` transitions, `AppSettings`, `ScheduleRule`, `StructuredError` |
| `mdm-database` | [`crates/mdm-database/`](crates/mdm-database/) | SQLite WAL persistence, migrations, repositories, DPAPI credentials, `VACUUM INTO` backup/restore |
| `mdm-engines` | [`crates/mdm-engines/`](crates/mdm-engines/) | `HttpEngine`, `YtDlpEngine`, `Aria2Engine`, bencode parser, security/SSRF guards, component updater |
| `mdm-core` | [`crates/mdm-core/`](crates/mdm-core/) | `DownloadManager`, `QueueManager`, `Scheduler`, `ClipboardMonitor`, `NotificationManager`, `EventBus`, diagnostics |
| `mdm-ui` | [`crates/mdm-ui/`](crates/mdm-ui/) | Native `egui` / `eframe` UI, vector icons, speed charts, modals, settings UI, system tray |

---

## Prerequisites

- **OS**: Windows 10 / Windows 11 (x64)
- **Rust**: Stable toolchain supporting **Rust Edition 2024** (`rustc 1.88+`, target `x86_64-pc-windows-msvc`)
- **C++ Build Tools**: Visual Studio Build Tools (MSVC x64 C++ linker) + Windows 10/11 SDK
- **Managed Engines** *(optional at build time; installable inside the app via **Settings → Components**)*:
  - `yt-dlp.exe`, `ffmpeg.exe` / `ffprobe.exe`, `aria2c.exe`, `deno.exe`
- **Installer Packaging** *(optional)*: [Inno Setup 6](https://jrsoftware.org/isinfo.php) (`ISCC.exe`) to compile [`installer/mdm.iss`](installer/mdm.iss)

---

## Command Reference

### Windows MSVC Linker Environment

If Git for Windows is installed and MSYS `link.exe` appears before MSVC `link.exe` in `PATH`, C/C++ build scripts (`libsqlite3-sys`, `aws-lc-sys`) can fail during compilation. Run this snippet in PowerShell before `cargo` commands (or use [`scripts/build.ps1`](scripts/build.ps1), which configures it automatically):

```powershell
$msvcRoot = "C:\Program Files (x86)\Microsoft Visual Studio\18\BuildTools\VC\Tools\MSVC"
if (Test-Path $msvcRoot) {
    $ver = Get-ChildItem $msvcRoot | Sort-Object Name -Descending | Select-Object -First 1
    if ($ver) {
        $env:PATH = "$($ver.FullName)\bin\Hostx64\x64;$env:PATH"
        $sdkLib = Get-ChildItem "C:\Program Files (x86)\Windows Kits\10\Lib" -ErrorAction SilentlyContinue | Sort-Object Name -Descending | Select-Object -First 1
        $sdkInc = Get-ChildItem "C:\Program Files (x86)\Windows Kits\10\Include" -ErrorAction SilentlyContinue | Sort-Object Name -Descending | Select-Object -First 1
        if ($sdkLib -and $sdkInc) {
            $env:INCLUDE = "$($ver.FullName)\include;$($sdkInc.FullName)\ucrt;$($sdkInc.FullName)\um;$($sdkInc.FullName)\shared"
            $env:LIB = "$($ver.FullName)\lib\x64;$($sdkLib.FullName)\ucrt\x64;$($sdkLib.FullName)\um\x64"
        }
    }
}
```

### Build & Run

```powershell
# Run in debug mode (GUI launches immediately)
cargo run -p mdm-app

# Run minimized to the Windows system tray
cargo run -p mdm-app -- --minimized

# Run with custom portable data and download directories
cargo run -p mdm-app -- --data-dir D:\MDM\data --downloads-dir D:\MDM\Downloads

# Build optimized release binary (outputs target\release\mdm.exe)
cargo build --release -p mdm-app

# Type-check all workspace crates and test targets
cargo check --workspace --all-targets
```

### Format & Lint

```powershell
# Format all Rust source files in the workspace
cargo fmt --all

# Verify formatting without modifying files (used in CI)
cargo fmt --all -- --check

# Run Clippy strictly with warnings treated as errors
cargo clippy --workspace --all-targets -- -D warnings
```

### Test Commands

```powershell
# Run the complete workspace unit and integration test suite
cargo test --workspace

# Run tests for individual crates
cargo test -p mdm-core
cargo test -p mdm-database
cargo test -p mdm-engines
cargo test -p mdm-ui

# Run a specific integration test binary or test filter
cargo test -p mdm-engines --test http_engine_tests
cargo test -p mdm-engines --test component_manager_tests
cargo test -p mdm-core --test core_tests
cargo test -p mdm-database --test database_tests
```

### Packaging & Documentation

```powershell
# Run tests via the helper script
.\scripts\build.ps1

# Run tests + build release binary (target\release\mdm.exe & mdm-portable-v1.0.1.exe)
.\scripts\build.ps1 -Release

# Run tests + release build + compile Inno Setup installer (target\installer\mdm-installer-v1.0.1.exe)
.\scripts\build.ps1 -Release -Installer

# Manually compile the Inno Setup installer after a release build
& "C:\Program Files (x86)\Inno Setup 6\ISCC.exe" installer\mdm.iss

# Generate and open local Rustdoc API documentation
cargo doc --workspace --no-deps --open
```

---

## Runtime Data Locations

By default on Windows, MDM stores application data inside `directories::ProjectDirs::from("com", "Mask", "MaskDownloadManager").data_local_dir()` (typically `%LOCALAPPDATA%\Mask\MaskDownloadManager\data\`):

- `mdm.db` — SQLite database (WAL mode) for tasks, segments, schedules, history, and encrypted secrets
- `config.toml` — Mirrored human-readable non-secret settings
- `engines\` — MDM-managed binaries (`yt-dlp.exe`, `ffmpeg.exe`, `ffprobe.exe`, `aria2c.exe`, `deno.exe`)
- `logs\` — Rolling redacted diagnostic logs
- Downloaded files default to the user's Windows Downloads folder (`%USERPROFILE%\Downloads`) organized into category subfolders when auto-categorization is enabled.

---

## Documentation

- [System Architecture](docs/architecture.md)
- [Download Engines & Security](docs/engines.md)
- [Database Schema & Persistence](docs/database.md)
- [Development & Packaging Guide](docs/development.md)
- [Contributing Guidelines](CONTRIBUTING.md)
- [Security Policy](SECURITY.md)

---

## License

Licensed under the [MIT License](LICENSE).

Third-party runtime tools managed or invoked by MDM retain their respective upstream licenses (`yt-dlp`: The Unlicense, `FFmpeg`: GPLv3, `aria2`: GPLv2+, `Deno`: MIT).
