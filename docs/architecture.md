# MDM System Architecture

Mask Download Manager (MDM) is structured as a six-crate Rust workspace enforcing clean separation between pure domain models, SQLite persistence, async download engines, core orchestration, and the immediate-mode native UI.

---

## Crate Dependency Graph

```text
                ┌──────────────┐
                │   mdm-app    │  (Windows entrypoint, tracing, Tokio bootstrap)
                └──────┬───────┘
                       │
          ┌────────────┴────────────┐
          ▼                         ▼
   ┌─────────────┐           ┌────────────┐
   │   mdm-ui    │──────────▶│  mdm-core  │  (DownloadManager, Queue, Scheduler,
   └──────┬──────┘           └─────┬──────┘   Clipboard, Notifications, Events)
          │                        │
          │         ┌──────────────┼──────────────┐
          │         ▼              ▼              │
          │  ┌─────────────┐ ┌──────────────┐     │
          │  │ mdm-engines │ │ mdm-database │     │
          │  └──────┬──────┘ └──────┬───────┘     │
          │         └───────┬───────┘             │
          ▼                 ▼                     │
   ┌──────────────────────────────────────────┐   │
   │               mdm-models                 │◀──┘
   │ (Types, State Machine, Settings, Errors) │
   └──────────────────────────────────────────┘
```

### Layer Responsibilities

1. **`mdm-models`** (`crates/mdm-models`)
   - Zero-IO pure Rust domain definitions: `DownloadTask`, `DownloadState`, `DownloadSegment`, `EngineMetadata`, `ScheduleRule`, `AppSettings`, `QueueConfig`, `StructuredError`, `AppEvent`.
   - Enforces valid task state transitions via `DownloadState::can_transition_to`.
2. **`mdm-database`** (`crates/mdm-database`)
   - Thread-safe `rusqlite` SQLite persistence in WAL mode (`foreign_keys = ON`, `busy_timeout = 5000`), schema migrations, typed repository modules, 100k+-scale indexed history queries, `VACUUM INTO` backups, validated `restore_from`, and Windows DPAPI encryption (`CryptProtectData` / `CryptUnprotectData`).
3. **`mdm-engines`** (`crates/mdm-engines`)
   - Unified `DownloadEngine` trait emitting `EngineUpdate` events.
   - `HttpEngine`, `YtDlpEngine`, and `Aria2Engine` implementations.
   - URL/SSRF/DNS validation (`security.rs`), custom `.torrent` parser (`bencode.rs`), shared lock-free `BandwidthLimiter` (`throttle.rs`), shared process/hash helpers (`process.rs`), verified GitHub component updater (`components/`), and built-in app self-updater (`app_update.rs`).
4. **`mdm-core`** (`crates/mdm-core`)
   - Central `DownloadManager` coordinating task lifecycle, engine dispatch, segment persistence, retry backoff, SHA-256 verification, optional ZIP extraction, and `state_version` tracking.
   - `QueueManager` concurrency/connection slot allocation, `scheduler` evaluator (5-second ticks), opt-in `ClipboardMonitor`, coalesced Windows PowerShell toast `NotificationManager`, `EventBus`, and secret-redacting `LogBuffer`.
5. **`mdm-ui`** (`crates/mdm-ui`)
   - `egui` / `eframe` native desktop UI using the lightweight `glow` OpenGL renderer, polling `ManagerSnapshot` (`snapshot_for_ui` clones segments only for the selected Inspector task) without blocking the render thread.
   - Throttled idle repaints and hidden-to-tray pause, `state_version` change detection, cached `MdmPalette` themes (Cyan default accent), dynamic Light/Dark theme-aware brand icons, Lucide SVG vector icon rasterizer (`resvg`), real-time `egui_plot` speed graphs, auto-clearing modal workflows, and Windows system tray (`tray-icon` + `muda`).
6. **`mdm-app`** (`app`)
   - Configures Windows subsystem (`windows_subsystem = "windows"` on release builds), enforces a Windows single-instance named mutex, embeds the multi-size app icon and `VERSIONINFO` (`app/build.rs` + `app/mdm.rc`), parses CLI flags (`--minimized`, `--data-dir`, `--downloads-dir`, `--help`, `--version`), initializes `tracing` + `LogBuffer`, builds the tuned Tokio runtime (`worker_threads(2)`, `max_blocking_threads(8)`), runs `eframe::run_native`, and guarantees `DownloadManager::shutdown()` on exit.

---

## Concurrency & Communication Model

- **Tokio Background Runtime**: All network I/O, disk I/O batching, subprocess supervision (`yt-dlp`, `aria2c`), SQLite periodic batch persistence (`tokio::task::spawn_blocking`), queue/scheduler ticks, and component updates execute on the multi-thread Tokio runtime (`mdm-tokio`).
- **UI Poll & Command Dispatch**: `MdmApp` (`mdm-ui`) never performs synchronous network or disk operations inside `eframe::App::update`. Instead:
  - Actions spawn async calls onto the Tokio runtime handle via `DownloadManager`.
  - Background state updates bump `state_version: AtomicU64`, allowing the UI to refresh `ManagerSnapshot` smoothly while throttling redundant repaints during idle intervals.
  - Real-time notifications (`AppEvent`) stream over a `tokio::sync::broadcast` `EventBus`.

---

## Download Lifecycle State Machine

```text
Pending / Queued
   ├──▶ Extracting (optional URL/metadata phase)
   ├──▶ Preparing  (probe headers, range check, allocate partial file)
   ├──▶ Downloading ◀──▶ Pausing ──▶ Paused ──▶ Resuming ──▶ Preparing/Downloading
   │         │
   │         ▼
   ├──▶ Verifying (SHA-256 / final length verification)
   ├──▶ PostProcessing (FFmpeg merge/embed or ZIP auto-extract)
   └──▶ Completed

Any non-terminal state ──▶ Failed (retryable with backoff) or Cancelled
```
