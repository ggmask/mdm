# MDM (Mask Download Manager) vs Prism Download Manager

> **Detailed Technical, Feature, Architecture, Security & UX Comparison + Actionable MDM Roadmap**
>
> *Analyzed directly from both local source repositories on December 28, 2026.*
>
> - **MDM**: `v1.3.0` (`C:\MyFiles\projects\mdm`) — Rust Edition 2024, `egui` / `eframe` (`glow`), Tokio, SQLite
> - **Prism**: `v1.4.4` (`C:\MyFiles\projects\mdm\prism-download-manager`) — Rust Edition 2024, Tauri 2 + React 19 / TypeScript, Tokio, SQLite

---

## 1. Executive Summary

Both **MDM** and **Prism** are modern, open-source (MIT), ad-free, telemetry-free download managers built with **Rust (Edition 2024)**, **Tokio**, **reqwest 0.13 (`rustls`)**, and **SQLite (WAL mode)**. Despite sharing the same core language and goals, they make sharply different architectural bets and are at different stages of feature breadth:

- **MDM (`v1.3.0`)** is a **lean, security-hardened, native Windows-first desktop app**. It compiles into a single self-contained native binary (~16.7 MB, static CRT, ~109 MB idle RAM) using `egui`/`eframe` with OpenGL (`glow`)—no WebView runtime required. It **beats Prism decisively in security posture** (SSRF/DNS-rebinding protection, Windows DPAPI v2 encrypted secrets at rest, strict `yt-dlp` argument sanitization, redacted logs/backups, NAT64 compatibility), **Windows ARM64 native support**, **FTS5 100k+ history indexing**, **managed Deno JS runtime for YouTube**, and **SQLite backup/restore**.
- **Prism (`v1.4.4`)** is a **much larger, cross-platform, IDM-parity download suite** (Windows, macOS, Linux). Its codebase is roughly **3.6× larger** than MDM's and ships features MDM currently lacks: **browser extensions (Chrome/Edge/Brave/Opera/Vivaldi/Firefox)** with native messaging & floating video button, **dynamic work-stealing segmentation**, **true FTP/FTPS & HLS/DASH native engines**, **per-host connection auto-limiting**, **Site Grabber**, **Batch URL expansion**, **remote ZIP peek/partial extraction**, **7z/RAR/tar archive extraction**, **Hugging Face AI model downloader**, **Prism Send (LocalSend v2 LAN sharing)**, **media Tools (convert/shrink/zip)**, **MCP server + CLI for AI agents**, **embedded `librqbit` torrent engine**, **SponsorBlock**, **antivirus hook**, **OS power actions**, **12 secondary desktop windows**, **13 sound packs**, and **20 languages (including RTL)**.

### Codebase Snapshot (Measured Directly from Source)

| Metric | MDM (`v1.3.0`) | Prism (`v1.4.4`) |
| --- | --- | --- |
| Workspace crates | 6 (`mdm-app`, `mdm-ui`, `mdm-core`, `mdm-engines`, `mdm-database`, `mdm-models`) | 8 (`prism-engine`, `prism-core`, `prism-video`, `prism-torrent`, `prism-native-host`, `prism-send`, `prism-testserver`, `src-tauri`) + 2 vendored patched crates (`drag`, `unrar`) |
| Rust source files | 65 | 167 |
| Rust lines of code | ~28,700 | ~76,845 |
| Frontend / Extension TS/TSX files | 0 (100% pure Rust UI) | 155 (~27,599 LOC) |
| Total source LOC (Rust + TS/TSX) | ~28,700 | ~104,444 |
| License | MIT | MIT |
| Primary target | Windows 10/11 (x64 & ARM64) | Windows 10/11, macOS 11+ (Apple Silicon & Intel), Linux (`.deb`, `.rpm`, `.AppImage`) |
| Release LTO profile | `lto = "fat"`, `codegen-units = 1`, `panic = "abort"`, `strip = "symbols"`, `+crt-static` | `lto = "thin"`, `codegen-units = 4`, `strip = true` |
| UI Runtime | Native `egui` 0.38 / `eframe` (`glow` OpenGL) | Tauri 2 + React 19 + Vite (OS WebView: WebView2 / WKWebView / WebKitGTK) |
| Release CI workflows | 2 (`ci.yml`, `release.yml`) | 5 (`ci.yml`, `kani.yml`, `release.yml`, `pages.yml`, `badge-refresh.yml`) |

### At-a-Glance Category Scorecard

| Area | MDM (`v1.3.0`) | Prism (`v1.4.4`) | Current Leader |
| --- | --- | --- | --- |
| HTTP/HTTPS Download Engine | Static segmentation, 1–32 conns, `IF_RANGE`, sparse NTFS, 128 KiB buffer | Dynamic work-stealing, per-worker TCP, `HostLimits`, mirrors, Digest/NTLM, 1 MiB buffer | **Prism** |
| FTP / FTPS & Streaming Protocols | `ftp://` URL validated only (no real FTP client); HLS/DASH via `yt-dlp` | Native FTP/FTPS (`suppaftp`), native HLS (`m3u8-rs`, AES-128) & DASH (`dash-mpd`) | **Prism** |
| Video & Audio (`yt-dlp` + `ffmpeg`) | Managed `yt-dlp` + `ffmpeg` + `Deno` (YouTube JS challenges), playlists, subtitles, thumbnails, metadata | Managed `yt-dlp` + `ffmpeg`, accelerated HTTP path, SponsorBlock, codec pref, MP4 remux, auto-subs, section trim | **Prism** (MDM leads on `Deno` JS runtime & arg sanitization) |
| BitTorrent / Magnet | Managed `aria2c` JSON-RPC + pure-Rust bencode parser | Embedded pure-Rust `librqbit` (fast-resume, watch folder, custom trackers, SOCKS5 proxy) | **Prism** (architecture & UX); MDM solid |
| Browser Integration | None (opt-in clipboard monitor only) | MV3 extension (Chromium + Firefox) + `prism-native-host` + floating video button + sniffer + batch grab | **Prism** |
| AI / CLI Automation | Basic startup flags (`--minimized`, `--data-dir`, `--downloads-dir`) | Full CLI + **13-tool MCP stdio server** (`prism-native-host mcp`) | **Prism** |
| Security & Privacy Posture | **DPAPI v2**, `SafeDnsResolver` + NAT64 + DNS pinning, cross-origin secret strip, strict `yt-dlp` arg blocklist, log/backup redaction | Bearer-token loopback IPC, MOTW, `NEVER_OPEN` allowlist, antivirus hook, archive safety guards, site-scoped browser session; **plaintext secrets in SQLite** | **MDM** |
| Database & History Scale | 10 tables, WAL, **trigram FTS5 (100k+)**, `VACUUM INTO` backup/restore, `config.toml` mirror | 3 schema versions, WAL, JSON columns, statistics table, Trash flag, `fsync`-before-checkpoint | **MDM** |
| UI Footprint & Native Feel | Single ~16.7 MB static binary, ~109 MB idle RAM, zero WebView overhead | Tauri 2 WebView (higher base RAM when windows open; offers Lightweight mode) | **MDM** |
| UI Polish, Windows & i18n | 10 views, 9 settings tabs, 5 accents, Dark/Light/System, English only | 12 secondary windows, liquid-glass design, custom colors/fonts/zoom, 13 sounds, **20 languages (RTL + Jalali)** | **Prism** |
| Extra Power Tools | SHA-256 verify, auto-ZIP extract, built-in self-updater, diagnostics export | Site Grabber, Batch patterns, Hugging Face models, Prism Send (LAN), Remote ZIP peek, 7z/RAR/tar extract, Media Tools (convert/shrink/zip), OS power actions | **Prism** |
| Cross-Platform Support | Windows x64 + **native ARM64** | Windows x64, macOS arm64/x64, Linux amd64 | **Prism** (MDM leads on Windows ARM64) |
| Formal Verification & Test Harness | Good unit/integration tests + `axum` test server | Extensive tests + `prism-testserver` (fault injection/throttling) + **Kani proofs** + fuzzing + extension E2E | **Prism** |

---

## 2. Architecture & Tech Stack Comparison

```mermaid
flowchart TB
  subgraph MDM["MDM v1.3.0 (Pure Rust Native)"]
    direction TB
    MA["mdm-app (eframe + glow + single-instance)"] --> MUI["mdm-ui (egui immediate-mode)"]
    MA --> MC["mdm-core (Manager, Queue, Scheduler, Clipboard, Notifications)"]
    MUI --> MC
    MC --> ME["mdm-engines (HttpEngine, YtDlpEngine, Aria2Engine, Components, AppUpdate)"]
    MC --> MD["mdm-database (SQLite WAL + FTS5 + DPAPI v2)"]
    ME --> MM["mdm-models (pure domain + state machine)"]
    MD --> MM
    MUI --> MM
  end

  subgraph PRISM["Prism v1.4.4 (Rust + Tauri 2 + React 19 + Extension)"]
    direction TB
    EXT["Browser Extension (MV3 Chromium/Firefox)"] <-->|stdio JSON| NH["prism-native-host (Relay + CLI + MCP)"]
    NH <-->|127.0.0.1 Bearer HTTP| PIPC["prism-core::ipc (axum)"]
    PUI["React 19 + TS + Zustand + Virtual List"] <-->|Tauri invoke/events| PT["app/src-tauri (Tauri 2 shell)"]
    PT --> PC["prism-core (Manager, DB, Queues, Scheduler, Grabber, HF, Archives, AV, Media)"]
    PIPC --> PC
    PC --> PE["prism-engine (HTTP/1/2/3, FTP/FTPS, HLS, DASH, Work-Stealing)"]
    PC --> PV["prism-video (yt-dlp + ffmpeg + Media Tools)"]
    PC --> PTOR["prism-torrent (embedded librqbit)"]
    PC --> PSEND["prism-send (LocalSend v2 LAN)"]
  end
```

### Key Architectural Differences

1. **UI Technology Trade-Off**
   - **MDM (`egui` / `glow`)**: Zero WebView dependency, ultra-fast startup, single self-contained `.exe` (~16.7 MB with `+crt-static`), ~109 MB idle RAM, zero HTML/JS build toolchain, trivial to maintain in one language (Rust). Downside: complex animations, multi-window layouts, native text shaping/RTL (Arabic/Persian/Bengali), rich drag-and-drop overlays, and web-style liquid-glass effects take significantly more effort in immediate-mode `egui`.
   - **Prism (Tauri 2 + React 19)**: Much faster UI iteration, rich CSS design tokens (`tokens.css`), virtualized lists (`@tanstack/react-virtual`), smooth Framer `motion` animations, effortless RTL/CJK typography, 20 locales, custom fonts, 12 dedicated floating/secondary windows (Mini Window, Drop Zone, Capture Dialog, Complete Dialog, etc.). Downside: relies on WebView2/WKWebView/WebKitGTK, dual-language build (Rust + Node/TS/Vite), higher memory overhead when multiple WebView windows exist (Prism mitigates this with tray memory management and a "Lightweight mode").

2. **Modularity & Extensibility**
   - **MDM** enforces a very clean 6-crate layering with zero IO in `mdm-models` and a unified `DownloadEngine` trait emitting `EngineUpdate` events.
   - **Prism** separates pure engine mechanics (`prism-engine` has **no DB and no UI**), video/media (`prism-video`), torrent (`prism-torrent`), LAN sharing (`prism-send`), native host/CLI/MCP (`prism-native-host`), and a dedicated chaos-testing HTTP/FTP/media server (`prism-testserver`).

3. **Process & External Engine Strategy**
   - **MDM** keeps the main binary slim by managing external binaries (`yt-dlp`, `ffmpeg`/`ffprobe`, `aria2c`, `deno`) via **Settings → Components** with pinned/upstream SHA-256 verification and PE header validation.
   - **Prism** embeds `librqbit` (BitTorrent), `suppaftp` (FTP/FTPS), `m3u8-rs` (HLS), `dash-mpd` (DASH), `unrar`/`sevenz`/tar/zip decoders, and `prism-send` (LocalSend v2) directly in Rust, while managing `yt-dlp` and `ffmpeg` externally.

---

## 3. Download Engine Deep Dive

This is the single biggest performance & reliability differentiator between the two download managers.

| Capability | MDM (`crates/mdm-engines/src/http/mod.rs`) | Prism (`crates/prism-engine/src/*`) |
| --- | --- | --- |
| **Segmentation Algorithm** | **Static equal-range split** (`build_segments()`). Total file divided once into `N` equal slices up front. If one connection stalls on the last 5%, finished workers sit idle waiting for it. | **Dynamic work-stealing (IDM-style)**. Idle workers steal the midpoint of the largest remaining segment (`end` is an `AtomicU64`; victim shrinks and drops connection). Every socket stays busy until the last byte. |
| **Probe Strategy** | `HEAD` first, fallback to `GET Range: bytes=0-0` (adds 1 extra round trip on every download). | `GET Range: bytes=0-` directly. A `206` proves range support and becomes Worker #0's live stream—**zero wasted round trip**. |
| **HTTP Client & TCP Strategy** | Single cached `reqwest::Client` (shared across workers, `http2` feature enabled). Over HTTP/2 servers, all segments may multiplex onto **one TCP connection**, losing multi-congestion-window acceleration. | **One `reqwest::Client` per worker** using **HTTP/1.1 by default** (separate TCP congestion window per segment). Per-download selectable: `Http1`, `Auto` (HTTP/2), or experimental `Http3` (QUIC). |
| **Per-Host Connection Limiting** | None (static user-configured `default_connections`). Can get rate-limited or 429/503-blocked on strict hosts. | **`HostLimits` table**: automatically detects `429`, `503`, post-probe `403`, or connect resets, lowers concurrency dynamically, backs off, and remembers the safe limit per host across future downloads. |
| **Mirrors** | Not supported. | Round-robin worker distribution across validated mirrors (same size/validators); failing mirrors are automatically benched. |
| **Minimum Segment Threshold** | 256 KiB per segment (`MIN_SEGMENT_SIZE`). | 512 KiB minimum split (`min_split`, 4 KiB aligned). |
| **Disk Pre-allocation & Write Buffering** | Windows `FSCTL_SET_SPARSE` + `set_len`, direct positional writes (`seek_write`) to `.mdm-partial`, **128 KiB** write buffer. No merge step. | Windows sparse / Linux `fallocate`, direct positional writes (`seek_write` / `write_all_at`) to `.prismpart`, **1 MiB** chunk buffer on blocking pool. Free-space check before allocation. |
| **Crash-Safe Resume** | Strong `ETag` / `Last-Modified` + `total_size` validation (`If-Range`); weak `W/` ETags restart from byte 0. Periodic DB flush via `spawn_blocking`. | `If-Range` + `ValidatorMismatch` prompt. Strict ordering: `snapshot → fsync data → persist snapshot` so saved state never claims unflushed bytes. |
| **Retry & Backoff** | Exponential backoff (`1s * 2^attempt`, capped at `16s`) + jitter up to 250ms, cancellable via `CancellationToken`. Bounded EOF retry guard. | Exponential backoff (`0.5s * 2^n`, capped at `30s`) with jitter. Gives up only after `max_retries` consecutive failures **without progress** (default 20). |
| **Speed Limiting** | Lock-free `BandwidthLimiter` (global + per-task). | **Hierarchical token buckets**: `[download, queue, global]` (≤ 16 KiB per acquire), live-adjustable with status bar quick presets (`10M`, `2M`, `256K`, custom). |
| **HTTP Authentication** | Basic auth + `Authorization` header + cookies (DPAPI encrypted). | Basic, **Digest (`digest_auth`)**, and **NTLM (`ntlmclient`)** per-connection handshakes + arbitrary custom headers + POST data forwarding from browser. |
| **Server Timestamp** | Not preserved. | Optional `use_server_timestamp` (preserves HTTP `Last-Modified` / FTP `MDTM`). |
| **Checksum Verification** | Optional **SHA-256** (`Verifying` state + on-demand Inspector check). | Optional **MD5, SHA-1, and SHA-256** streaming verification. |
| **Refresh Expired URL** | Yes (updates URL, referer, cookies, auth headers in-place while preserving segment progress). | Yes (`change_url()` validates size and swaps URL for running/paused downloads). |
| **FTP / FTPS** | **⚠ Critical Gap / Bug**: `security.rs` accepts `ftp://` when `allow_ftp` is true (default `true`), and `AdvancedSettings` exposes `ftp_enabled`, **but `HttpEngine` delegates directly to `reqwest` which does NOT support FTP transfers.** | **Full native FTP/FTPS** (`crates/prism-engine/src/ftp.rs` via `suppaftp`): `AUTH TLS`, passive mode, `SIZE`, `MDTM`, multi-connection via `REST` + `RETR`, resume validation. |
| **HLS & DASH Streams** | Delegated externally to `yt-dlp` / `ffmpeg`. | **Native Rust HLS (`m3u8-rs`) & DASH (`dash-mpd`)** engines: variant selection, parallel segment fetch, AES-128 decryption, `EXT-X-MAP` fMP4, ffmpeg remux. |
| **Proxy Support** | Global + per-task HTTP/HTTPS/SOCKS5/SOCKS5h (credentials DPAPI-encrypted). | None / System / HTTP(S) / SOCKS5(h), bypass wildcards, **`only_for` allowlist mode**, optional SOCKS5 proxy for torrents. |
| **Per-Segment Visualization** | Segment progress stored & shown for selected Inspector task. | Dedicated Details Window with **16/32 live connection bars, byte-range file map, and live speed graph**. |

### Published Benchmark Context

Prism publishes reproducible benchmarks in `prism-download-manager/docs/benchmarks.md` (Windows 11, 16 CPUs, 61 GB RAM, NVMe, ~200 Mbit/s line, comparing `prism-get` vs `aria2c 1.37.0` vs `curl`, SHA-256 verified):

| Scenario | curl (1 conn) | aria2c | Prism |
| --- | --- | --- | --- |
| A: 1 GiB, 4 MiB/s per-conn throttle | 4.0 MiB/s (256.06 s) | 61.0 MiB/s (16.79 s) | **60.9 MiB/s (16.82 s)** |
| B: 2 GiB, unthrottled localhost | 671.5 MiB/s (3.05 s) | 323.5 MiB/s (6.33 s) | **1029.1 MiB/s (1.99 s)** |
| C: 256 MiB, server allows max 4 conns (503 beyond) | 2.0 MiB/s (128.05 s) | 8.0 MiB/s (32.11 s) | **8.0 MiB/s (32.14 s)** |
| D: 256 MiB, 2% random chunk drop rate | — | Failed (exit 1) | **37.7 MiB/s (6.79 s)** |
| E: 756 MiB Debian ISO (real ~200 Mbit/s line) | 25.9 MiB/s | 25.2 MiB/s | 25.1 MiB/s (line speed) |

> **Note:** MDM has **not** yet been benchmarked inside `prism-testserver`. Adding MDM against the same scenarios A–D would immediately quantify the real-world gain from dynamic work-stealing, HTTP/1.1 per-worker sockets, 1 MiB write buffers, and `HostLimits`.

---

## 4. Video, Audio & Media Tools Comparison

| Feature | MDM (`crates/mdm-engines/src/ytdlp/mod.rs`) | Prism (`crates/prism-video` + `prism-core::media`) |
| --- | --- | --- |
| External binaries managed | `yt-dlp`, `ffmpeg`, `ffprobe`, **`deno`** | `yt-dlp`, `ffmpeg` (auto-update supported) |
| **YouTube JS Challenge Runtime** | **Built-in managed `Deno` runtime** (`--js-runtimes deno:<path>`), automatically discovered or installed via Components! | No managed Deno component in `prism-video` registry. |
| Metadata Inspection | Async `--dump-single-json --flat-playlist` (90s timeout, up to 200 playlist items) | `yt-dlp -J` resolution + format picker + video probe caching for in-page extension button |
| **Accelerated Plain-HTTP Video Path** | No (always downloads via `yt-dlp` subprocess) | **Yes**: uses Prism's multi-connection Rust engine for plain HTTP video/audio streams, then muxes with `ffmpeg` |
| Max Resolution / Formats | Presets up to 4K/2160p; MP4/MKV/WebM; MP3/M4A/WAV/FLAC/Opus | Up to 8K/HDR; MP4/MKV/WebM; M4A/MP3/etc. + **preferred codec (`av1`, `vp9`, `h264`)** |
| Subtitles | Download & embed subtitles + automatic captions | Embed subtitles **or** save sidecar `.srt`/`.vtt` files, auto-generated captions toggle, language regex (`en.*`) |
| SponsorBlock | Not implemented | **Built-in** (`Off` / `Mark` as chapters / `Remove` segments) |
| Chapters / Thumbnail / Metadata | Thumbnail & metadata embedding; chapters supported | Thumbnail, metadata, **and chapters** embedding |
| Section / Clip Cutting | Not implemented | **Built-in** (`crates/prism-video/src/section.rs`) |
| Auto Remux to MP4 | Not implemented | **Built-in** (`.ts`/`.mkv` → `.mp4` stream copy + optional delete original) |
| Playlist Organization | Subfolder organization | Playlist folder + **optional numeric prefix (`01 - Title`)** |
| Cookie Extraction | `--cookies-from-browser` (strict allowlist) + cookie file + custom headers | `--cookies-from-browser` + browser extension cookie forwarding |
| Extra `yt-dlp` Args Safety | **Sanitized** (`sanitize_extra_ytdlp_args` blocks `--exec`, `--postprocessor-args`, `--config-location`, `-P`, `-o`, etc.) | GUI-abstracted flags (no arbitrary unsafe flag exposure) |
| Stream Reconnect Hardening | `--downloader-args ffmpeg_i:-reconnect 1 -reconnect_streamed 1 -reconnect_delay_max 5` | Engine-level retries (accelerated path) + `yt-dlp` fallback |
| **Post-Download Media Tools** | Not implemented | **Dedicated Tools window**: Convert format/quality, **Shrink to target file size** (e.g., Discord upload limit), Pack folder/files into ZIP |

---

## 5. BitTorrent & Magnet Client Comparison

| Feature | MDM (`Aria2Engine` + `bencode.rs`) | Prism (`prism-torrent` via `librqbit`) |
| --- | --- | --- |
| Backend Architecture | External managed **`aria2c.exe`** JSON-RPC daemon on `127.0.0.1` | **Embedded pure-Rust `librqbit`** library inside app process |
| External Binary Required | Yes (~5 MB `aria2c.exe` downloaded via Components) | **No** (works out of the box on Windows/macOS/Linux) |
| RPC Security | Random 64-hex `rpc-secret` in short-lived temp `--conf-path` file, immediately deleted via `TempConfGuard` (never on argv) | No RPC port at all (direct in-process Rust API) |
| Pre-Download Inspection | Custom pure-Rust `bencode.rs` parser (depth-capped `64`, overflow-safe) + executable-content warning | `librqbit::torrent_from_bytes` layout preview + selective file picking |
| Selective File Download | Yes, including **runtime updates** (`aria2.changeOption`) | Yes |
| DHT / PEX / Encryption | DHT, PEX, peer limits | DHT, TCP + uTP (uTP disabled on Windows due to `librqbit-utp 0.7` `WSAECONNRESET` bug) |
| Fast-Resume | Relies on `aria2c` session state / `bt-load-saved-metadata` | Built-in `SessionPersistenceConfig` (survives restart without re-hashing) |
| Magnet Metadata Transition | Handled via `followedBy` GID tracking | Native `AddTorrentResponse` |
| Seeding Controls | Auto seed-ratio stop, `FinishSeeding` → `Completed`, upload/download limits | Speed limits, peer port config, seeding state |
| Extra Trackers | Not configurable globally | Global `torrent_trackers` list automatically injected into `.torrent` and magnet URIs |
| **Watch Folder** | Not implemented | Yes (`torrent_watch` auto-adds `.torrent` files dropped in a folder) |
| **No-Folder Option** | Not implemented | Yes (`torrent_no_folder` saves multi-file torrents flat if no name conflict) |
| **Torrent Proxy** | Passes global `all-proxy*` flags to `aria2c` (newline-sanitized) | Optional SOCKS5 proxy for peer connections (`proxy.torrents`) |
| Windows ARM64 Behavior | `aria2c.exe` is x64 (runs under emulation on ARM64 Windows 11) | Compiled natively for target architecture |

---

## 6. Browser Integration, Clipboard & Automation

### Browser Extension

| Capability | MDM | Prism |
| --- | --- | --- |
| Chromium Extension (Chrome, Edge, Brave, Opera, Vivaldi) | None | **Published on Chrome Web Store**, MV3 TypeScript extension |
| Firefox Extension | None | Built from same TypeScript source (dual manifest) |
| Native Messaging Bridge | None | `prism-native-host` (Rust stdio JSON ↔ `127.0.0.1` HTTP with 256-bit Bearer token) |
| Auto-launch app on click | N/A | Yes (`prism --background`, waits up to 5s) |
| Capture Rules | N/A | Extension list (incl. split archives `0??`), MIME list, min size (KiB), excluded sites (wildcards) |
| Bypass / Hold-to-Capture Key | N/A | Configurable `Alt` / `Ctrl` / `Shift` / `None` + inverted `hold_to_capture` mode |
| Floating In-Page Video Button | N/A | Full pill or compact round button, min-duration filter, fullscreen handling, format dropdown |
| Stream Sniffer | N/A | `webRequest` sniffer for HLS/DASH/direct media streams + popup list |
| Context Menus | N/A | Download link, Download all links/images/videos (`batch`), Download with Prism |
| Cookie / Session Scoping | N/A | `SessionSharing`: `All` / `Sites` allowlist / `Off` |
| One-Click Repair & Status UI | N/A | Settings → Browser integration shows connection health & registers manifests |
| **Clipboard Monitor** | **Yes** (opt-in, zero-wakeup park when disabled, normalized URL + magnet `btih` dedup, ignored domains, auto-clear modal) | **Yes** (default enabled, ask before adding) |

### CLI & AI Agent Integration (MCP)

- **MDM**: Supports startup CLI flags only (`--minimized`, `--data-dir`, `--downloads-dir`, `--help`, `--version`).
- **Prism**: Ships a full automation layer (disabled by default in **Settings → MCP & CLI**):
  - **CLI (`prism-native-host`)**: `add`, `list`, `get`, `wait`, `pause`, `resume`, `remove`, `stats`, `limit`, `queues`, `queue start|stop`, `open` — all with `--json` output for scripting.
  - **MCP Server (`prism-native-host mcp`)**: Stdio JSON-RPC server supporting protocol versions `2025-06-18`, `2025-03-26`, `2024-11-05` with **13 tools**:
    1. `add_download`
    2. `list_downloads`
    3. `get_download`
    4. `wait_for_download` (up to 1800s)
    5. `pause_downloads`
    6. `resume_downloads`
    7. `remove_downloads`
    8. `get_statistics`
    9. `list_queues`
    10. `start_queue`
    11. `stop_queue`
    12. `set_speed_limit`
    13. `show_prism`

---

## 7. Queues, Scheduler & Power Tools Matrix

| Feature | MDM (`v1.3.0`) | Prism (`v1.4.4`) |
| --- | --- | --- |
| Multiple Queues | Fixed 3 queues (`general`, `video`, `torrent`) with concurrency limits | Unlimited custom queues + built-in queues + ordering + per-queue speed limit |
| Queue Scheduling | Start/Pause/Stop queue or Start specific task; `Once`, `Daily`, `Weekdays`, `Weekly` (drift-free `weekly_weekday`), stop time, max duration | Start/stop times, weekdays, once/daily, wake-from-sleep handling on missed ticks |
| **Post-Queue Actions** | **App auto-exit only** (`auto_exit_armed` + countdown) | `None`, **`Exit`**, **`Sleep`**, **`Hibernate`**, **`Shutdown`**, **`Lock`**, **`Sound`**, **`Command(String)`** + **Wake computer from sleep** |
| **Site Grabber / Crawler** | No | Yes (`grabber.rs`): BFS HTML crawler, depth/page/concurrency limits, scope (`SameHost`/`SameDomain`/`SubPath`/`Any`), `robots.txt`, embedded media, exclude filters, HEAD sizing, login, saved projects |
| **Batch URL Expansion** | No | Yes (`file[001-100].zip`, `[a-z]`, text-file import) |
| **Hugging Face Model Downloader** | No | Yes (`huggingface.rs`): search/owner-repo/URL, smart GGUF/weight selection, `hf-mirror.com` / `HF_ENDPOINT`, gated tokens (reads `hf auth login`), auto SHA-256 verification |
| **LAN File & Text Sharing** | No | Yes (**Prism Send** — LocalSend v2 HTTPS protocol, mDNS discovery, PIN, favourites, multi-connection fast transfer between two Prisms) |
| **Remote ZIP Peek & Partial Extract** | No | Yes (`zipdir.rs`): reads ZIP central directory via HTTP `Range` requests to preview contents & unpack single files without downloading the whole archive |
| **Archive Auto-Extraction** | `.zip` only (with ZIP-slip protection) | **ZIP, 7z, RAR (incl. RAR5), tar, `.tar.gz`, `.tar.xz`, `.tar.bz2`, `.tar.zst`** + **split archives** (`.part1.rar`, `.r00`, `.7z.001`, `.zip.001`) + saved password list + delete-after option + bomb/symlink guards |
| **Antivirus Scan Hook** | No | Yes (`antivirus.rs`): auto-detects Windows Defender (`MpCmdRun.exe`) or `clamscan`, plus custom command + extension filter |
| **Statistics Dashboard** | Live Dashboard speed graph + aggregate stats | Persistent `statistics` table: **by day, by site, by category, totals**, with site exclusion list |
| **List Hygiene** | Manual delete / clear completed | **Trash (soft delete)**, **"Keep in list" pin**, auto-remove deleted files, auto-remove finished after N days or immediately |
| **Auto-Open Finished Files** | No | Yes, with strict `NEVER_OPEN` safety blocklist (blocks executables, scripts, installers, disk images, shortcuts) |
| **Duplicate Handling** | `AutoRename`, `Ask`, `Skip`, `Overwrite` | `Ask`, `Rename`, `Overwrite` |
| **Filename Templates** | Yes (`{filename}`, `{ext}`, etc.) | Yes (`yt-dlp` templates for video; smart naming/recent dirs for files) |
| **Secondary Download Action** | Standard Add / Start | Configurable secondary button: `Save for Later`, `Queue Picker`, or specific `Queue` |
| **Recent Save Folders** | Category defaults + picker | Remembers recent save folders across dialogs |
| **Drag-and-Drop URLs / Files** | Basic | Dedicated floating **Drop Zone window** + drag files *out* to other apps (patched `drag` crate for network shares!) |
| **Diagnostics Export** | **Yes** (secret-redacting `LogBuffer` + exportable bundle) | Tracing logs |
| **Database Backup & Restore** | **Yes** (`VACUUM INTO` atomic backup + validated restore with rollback & live reload) | JSON settings import/export only |
| **Built-in App Self-Updater** | **Yes** (GitHub Releases API, arch-aware asset selection, SHA-256 + PE check, cancelable) | Yes (periodic update check + Update banner + What's New sheet) |

---

## 8. UI, UX & Localization Comparison

| Aspect | MDM (`egui` / `eframe`) | Prism (`Tauri 2` + `React 19`) |
| --- | --- | --- |
| Main Layout | 10 views (Dashboard, All, Directs, Websites, Torrents, Queue, Scheduler, Completed, Failed, Settings) + Inspector side panel | Sidebar + Dense virtualized table + Bottom inspector pane + Toolbar + Status bar with quick speed-limit menu + Compact "classic" view toggle |
| Settings Organization | **9 clean tabs**: General, Downloads, Video & Audio, Torrents, Network, Appearance, Components, Advanced, About | Categorized sheet covering General, Appearance, Downloads, Connection, Proxy, Capture, Sounds, Clipboard, Grabber, Archives, Antivirus, Video, AI Models, MCP & CLI, Prism Send, Statistics, Announcements |
| Secondary Windows | Modals inside main window (Add New Download, etc.) | **12 dedicated OS windows**: Add URL, Batch, Capture (Download File), Complete, Details (live segment map), Drop Zone, Mini Window, Model (HF), Send, Tools, Torrent, Video |
| Theme & Visual Customization | Dark, Light, System; **5 accent colors** (Cyan default, Indigo, Emerald, Amber, Rose); Compact mode; Dynamic Light/Dark brand & tray icons; Animations toggle | Dark, Light, System; **6 presets + full custom hex color picker & saved palette**; Mica/vibrancy window material; Reduce transparency; **Lightweight mode**; **System vs custom titlebar**; **UI zoom (80–200%)**; **Custom installed font**; Hideable columns/sidebar/toolbar buttons |
| Vector Icons & Typography | Embedded Lucide SVGs rasterized via `resvg`, system fonts | Embedded Inter & JetBrains Mono variable fonts + generated SVG icon system |
| Sounds & Notifications | Coalesced Windows PowerShell toast notifications | Native OS notifications + **13 bundled `.wav` sounds** (10 selectable completion chimes) + **custom user audio files** + volume control |
| **Localization (i18n)** | English only (`en-US` placeholder) | **20 languages**: `ar`, `bn`, `cs`, `de`, `el`, `en`, `es`, `fa`, `fr`, `hy`, `id`, `it`, `ja`, `pl`, `pt`, `ru`, `tr`, `vi`, `zh`, `zh-TW` (with **RTL layout** + **Persian Jalali calendar**!) |
| Onboarding & Changelogs | Clean default start | Guided Onboarding + Browser Connect wizard + What's New sheet + optional Announcements |
| Cancel Controls | **Excellent**: row, context menu, Inspector, Cancel All Active (dashboard/list/tray), per-engine Cancel All, per-queue Cancel Active, cancel in-flight component & self-update downloads | Per-item, queue stop, bulk controls, cancel tools jobs |
| Idle Resource Footprint | **Very low (~109 MB RAM, ~16.7 MB single `.exe`)**; throttled repaints & hidden-to-tray pause | Higher when WebView windows are open (mitigated by tray cleanup & Lightweight mode) |
| List Scalability | `snapshot_for_ui` clones segments only for selected Inspector task | `@tanstack/react-virtual` (only visible DOM rows mounted for 1000+ items) |

---

## 9. Database, Persistence & Crash Safety

| Aspect | MDM (`crates/mdm-database`) | Prism (`crates/prism-core/src/db.rs`) |
| --- | --- | --- |
| Engine & Mode | SQLite (`rusqlite`, bundled) WAL, `synchronous=NORMAL`, `foreign_keys=ON`, `busy_timeout=5000`, 2 MiB cache | SQLite (`rusqlite`) WAL, `synchronous=NORMAL`, `foreign_keys=ON`, `busy_timeout=5000`, explicit `wal_checkpoint(TRUNCATE)` on shutdown |
| Schema Design | **10 normalized tables**: `downloads`, `download_segments`, `engine_metadata`, `queue_items`, `schedules`, `categories`, `settings`, `history`, `events`, `engine_versions` | **6 tables**: `meta`, `settings`, `categories`, `queues`, `downloads` (with JSON columns `request`, `resume`, `media`), `grabber_projects`, plus `statistics` |
| Search & History Scale | **Trigram FTS5 (`history_fts`)** explicitly optimized and tested for **100,000+ rows** | Indexed `status` and `(queue_id, position)` on `downloads`; persistent aggregate `statistics` |
| Secret Storage at Rest | **Windows DPAPI v2** (`CryptProtectData` with app entropy; `dpapi:v2:` prefix, rejects plaintext/`b64:v1:` downgrades) for passwords, cookies, auth headers, proxy password | **Plaintext JSON** inside `settings` table (`proxy.password`, `hugging_face.token`, `archives.passwords`) |
| Human-Readable Config Mirror | `config.toml` mirror for non-secret settings | Settings import/export JSON |
| Backup & Restore | Parameterized `VACUUM INTO ?1` to temp file + atomic `MoveFileExW` + validated read-only restore + rollback snapshot + live in-memory reload | None built in for DB (only settings JSON) |
| Crash Recovery | `recover_interrupted_tasks` transitions active mid-flight tasks cleanly to `paused` on startup | Strict `fsync` before DB checkpoint; `continue_on_start` option to auto-resume interrupted transfers |
| Write Concurrency | `batch_upsert_tasks` executed on `tokio::task::spawn_blocking` | Single `parking_lot::Mutex<Connection>` with batched periodic checkpoints |

---

## 10. Security & Hardening Comparison (Where MDM Shines!)

| Security Control | MDM (`v1.3.0`) | Prism (`v1.4.4`) | Winner |
| --- | --- | --- | --- |
| **SSRF & Cloud Metadata Blocking** | `SafeDnsResolver` blocks loopback, private, link-local, `.localhost`, `.local`, `metadata.google.internal`, `metadata.goog`, `instance-data`, **plus RFC 6052 NAT64 `64:ff9b::/96` unwrapping** | Not implemented in `prism-engine` (relies on user-initiated downloads & localhost IPC isolation) | **MDM** |
| **DNS Rebinding Protection** | Pins validated IPs directly inside `reqwest::dns::Resolve` | Not implemented | **MDM** |
| **At-Rest Secret Encryption** | **Windows DPAPI v2** (`CryptProtectData` with entropy) for HTTP passwords, `Authorization` headers, cookies, proxy password | Plaintext JSON in SQLite for `proxy.password`, `hugging_face.token`, `archives.passwords` | **MDM** |
| **Cross-Origin Secret Stripping** | Strips `Authorization` and `Cookie` headers on cross-origin redirects (including `probe.final_url` → workers) | Strips Hugging Face token on redirects to CDN servers; browser session scoped per-site | **Tie (MDM stricter globally)** |
| **Log & Backup Secret Redaction** | Redacts URLs, headers, and encrypted blobs from logs, diagnostics, and backups | Redacts some secrets; no diagnostic export redaction pipeline | **MDM** |
| **`yt-dlp` Flag Sanitization** | Explicit blocklist (`--exec`, `--postprocessor-args`, `--config-location`, `-P`, `-o`, etc.) + browser cookie allowlist | GUI-only flag construction | **MDM** |
| **Component Binary Verification** | HTTPS allowlisted GitHub hosts, `max_tls_version(TLS 1.2)` (NAT64 safe), SHA-256 + **PE header & arch check**, ZIP-slip/ZIP64/entry-cap (`10,000`) | SHA-256 verified against upstream checksum files | **MDM** |
| **Windows Mark of the Web (MOTW)** | Not implemented | **Yes** (`Zone.Identifier` ADS written on finished downloads when enabled) | **Prism** |
| **Archive Extraction Safety** | ZIP-slip protection on `.zip` | **Comprehensive**: temp work dir atomic rename, path traversal strip, **symlink skipping**, **1000× decompression ratio bomb guard**, 1M entry cap, free-space check, memory cap (1 GiB), duplicate-safe rename | **Prism** |
| **Auto-Open Safety** | N/A (no auto-open feature) | **`NEVER_OPEN` allowlist/blocklist** refuses executables, scripts, installers, shortcuts, disk images | **Prism** |
| **Antivirus Integration** | Not implemented | Windows Defender (`MpCmdRun.exe`) / `clamscan` / custom command hook | **Prism** |
| **IPC Authentication** | N/A (no local HTTP IPC server yet) | `127.0.0.1`-only `axum` server with 256-bit random Bearer token stored in user app data dir | **Prism** |
| **Code Signing** | Unsigned release installers (SmartScreen prompt) | Unsigned release installers (SmartScreen/Gatekeeper prompt) | **Tie** |

---

## 11. Testing, CI/CD & Distribution

| Aspect | MDM (`v1.3.0`) | Prism (`v1.4.4`) |
| --- | --- | --- |
| Test Suites | Unit tests + integration tests (`http_engine_tests`, `component_manager_tests`, `core_tests`, `database_tests`, Lucide SVG parse/rasterize test, 100k history benchmark) | Unit tests + integration tests (`manager`, `media_jobs`, `video_playlist`, `video_probe`, `zip_peek`, `ftp`, `http`, `media`, `relay`, `torrent/*`, `video/*`) + React Vitest + Extension Vitest + **Extension E2E** |
| Local Fault-Injection Server | Inline `axum` test servers | Dedicated `prism-testserver` crate (per-conn throttling, connection caps, random drops, no-range, redirects, auth, FTP, HLS/DASH) |
| Formal Verification & Fuzzing | None | **Kani workflow** (`.github/workflows/kani.yml`) + `prism-engine/src/fuzzing.rs` |
| Packaging Formats | Windows x64 + **ARM64** Inno Setup (`setup-*.exe`) & portable (`portable-*.exe`), static CRT | Windows x64 (NSIS, MSI, portable zip), macOS (`aarch64`/`x64` `.dmg`), Linux (`.deb`, `.rpm`, `.AppImage`) |
| Update Mechanism | Built-in GitHub API self-updater (installs & launches verified installer/portable) | Periodic check + banner + download/update prompt |
| Community & Docs | Clean README, `architecture.md`, `engines.md`, `database.md`, `development.md`, `SECURITY.md` | Full website (`prismdl.site`), live demo, video film, Discord, user guides, benchmarks, `THIRD_PARTY.md` |

---

## 12. Complete Feature-by-Feature Comparison Matrix

| Feature | MDM `v1.3.0` | Prism `v1.4.4` |
| --- | :---: | :---: |
| Multi-connection HTTP/HTTPS (up to 32) | ✅ (static split) | ✅ (dynamic work-stealing) |
| HTTP/2 / HTTP/3 selection | Partial (h2 enabled) | ✅ (per-download HTTP/1, Auto, exp. HTTP/3) |
| Per-host auto connection limiting (`HostLimits`) | ❌ | ✅ |
| Mirror URL round-robin + failover | ❌ | ✅ |
| Real FTP / FTPS transfers | ❌ (URL validation only) | ✅ (`suppaftp`, multi-conn, TLS) |
| Native HLS & DASH engine (outside `yt-dlp`) | ❌ | ✅ (`m3u8-rs`, `dash-mpd`, AES-128) |
| HTTP Digest & NTLM Auth | ❌ | ✅ |
| Refresh expired download URL | ✅ | ✅ |
| Preserve server `Last-Modified` timestamp | ❌ | ✅ |
| Sparse NTFS / zero-copy positional writes | ✅ (128 KiB buf) | ✅ (1 MiB buf + Linux `fallocate`) |
| `If-Range` / ETag / Last-Modified resume validation | ✅ | ✅ |
| Checksum verification | SHA-256 | MD5, SHA-1, SHA-256 |
| Global + per-task speed limits | ✅ | ✅ (+ per-queue + presets) |
| Video/audio downloads (`yt-dlp` + `ffmpeg`) | ✅ | ✅ (+ accelerated HTTP path) |
| Managed `Deno` runtime (YouTube JS challenges) | ✅ | ❌ |
| Video playlists + subfolder organization | ✅ | ✅ (+ numbering option) |
| Video subtitles (embed / auto captions) | ✅ | ✅ (+ sidecar `.srt`/`.vtt` export) |
| SponsorBlock (mark/remove) | ❌ | ✅ |
| Video codec preference (`AV1`/`VP9`/`H.264`) | ❌ | ✅ |
| Video section/clip cutting & auto-MP4 remux | ❌ | ✅ |
| Media Tools (convert / shrink to size / zip) | ❌ | ✅ |
| BitTorrent & Magnet links | ✅ (`aria2c` RPC) | ✅ (embedded `librqbit`) |
| Pre-download `.torrent` file inspection & selection | ✅ (pure-Rust bencode) | ✅ (`librqbit`) |
| Torrent watch folder / custom trackers / flat mode | ❌ | ✅ |
| Browser extension (Chrome/Edge/Brave/Opera/Vivaldi/Firefox) | ❌ | ✅ (MV3 + native host) |
| Floating in-page video download button + sniffer | ❌ | ✅ |
| Clipboard URL monitor + dedup | ✅ (btih + URL norm) | ✅ |
| Multiple custom queues | Fixed 3 | ✅ (unlimited + ordering) |
| Recurring / one-shot scheduler | ✅ (drift-free weekly) | ✅ (wake-from-sleep aware) |
| Post-queue OS power actions (Sleep/Hibernate/Shutdown/Lock/Cmd) | App Exit only | ✅ (full suite + wake) |
| Site Grabber (HTML crawler) | ❌ | ✅ |
| Batch URL pattern expansion (`[001-100]`, `[a-z]`) | ❌ | ✅ |
| Hugging Face AI model downloader | ❌ | ✅ |
| LAN P2P file/text sharing (LocalSend v2) | ❌ | ✅ (Prism Send) |
| Remote ZIP peek & single-file extract | ❌ | ✅ |
| Auto-extract archives | `.zip` only | ZIP, 7z, RAR/RAR5, tar.*, split, passwords |
| Antivirus scan hook (Defender / ClamAV / Custom) | ❌ | ✅ |
| Auto-open finished files (with safe blocklist) | ❌ | ✅ |
| Trash (soft delete) & Keep-in-list / auto-cleanup | ❌ | ✅ |
| Download statistics (by day / site / category) | Live graph only | ✅ (persistent breakdown) |
| Mini window & floating Drop Zone | ❌ | ✅ |
| Multi-window details view (live connection map) | Inspector panel | Dedicated OS window |
| Custom notification sounds | ❌ | ✅ (13 built-in + custom audio) |
| Multi-language / RTL localization | ❌ (English only) | ✅ (20 languages + RTL + Jalali) |
| Custom font / UI zoom (80–200%) / custom hex accent | 5 accents | ✅ |
| Windows ARM64 native build | ✅ | ❌ (x64 only) |
| Cross-platform (macOS + Linux) | ❌ (Windows only) | ✅ |
| MCP server & scripting CLI | ❌ | ✅ (13 MCP tools + CLI) |
| SSRF / DNS-rebinding / NAT64 protection | ✅ | ❌ |
| DPAPI v2 at-rest secret encryption | ✅ | ❌ (plaintext JSON) |
| SQLite trigram FTS5 (100k+ history) | ✅ | ❌ |
| Atomic DB backup/restore (`VACUUM INTO`) | ✅ | ❌ |
| Redacted diagnostics bundle export | ✅ | ❌ |
| Built-in GitHub self-updater | ✅ | ✅ (check + banner) |
| Windows Mark of the Web (`Zone.Identifier`) | ❌ | ✅ |

---

## 13. What MDM Already Does Better (Do NOT Lose These Strengths!)

Before borrowing ideas from Prism, preserve the things MDM already nails:

1. **Best-in-Class Security Posture**: `SafeDnsResolver` (with NAT64 `64:ff9b::/96` unwrapping and IP pinning), Windows DPAPI v2 encryption at rest, cross-origin `Authorization`/`Cookie` stripping, strict `extra_ytdlp_args` sanitization, PE + ZIP-slip/ZIP64 component validation, and secret redaction across logs/backups. *When adding any new feature (browser IPC, Hugging Face tokens, archive passwords, Site Grabber), always route it through these existing security primitives!*
2. **Ultra-Lean Native Footprint**: A single ~16.7 MB static-CRT executable with ~109 MB idle RAM and zero WebView dependency is a massive selling point over Tauri/Electron download managers.
3. **Managed `Deno` Runtime**: Crucial for reliable YouTube extraction whenever JS challenges change.
4. **Database Excellence**: 100k+-scale trigram FTS5 history, `VACUUM INTO` atomic backups with validated rollback restore, `config.toml` mirror, and `spawn_blocking` batched writes.
5. **Native Windows ARM64 Support**: Both x64 and ARM64 release builds (`portable-*.exe` and `setup-*.exe`) out of the box.
6. **Complete Cancel Ergonomics**: Cancel controls everywhere (rows, context menu, Inspector, Cancel All Active, per-engine, per-queue, component installs, self-updates).
7. **Built-in Verified Self-Updater**: Checks GitHub Releases, verifies SHA-256 + PE headers, and launches the matching architecture installer.

---

## 14. Prioritized Roadmap: What MDM Should Add & Improve

### 🔴 P0 — Fix Gaps & Close Core Engine / Usability Deficits (Highest ROI)

1. **Fix or Hide Broken FTP Support (`mdm-engines/src/http/mod.rs`)**
   - *Problem*: `validate_url` permits `ftp://` (with `allow_ftp: true` by default) and Settings shows `ftp_enabled`, yet `reqwest` cannot transfer FTP.
   - *Action*: Either implement real FTP/FTPS using `suppaftp` (explicit `AUTH TLS`, passive mode, `SIZE`, `MDTM`, multi-connection `REST`+`RETR` routed through `SafeDnsResolver`), **or** temporarily disable `ftp_enabled` in UI/validation with a clear message until the native FTP engine lands.
2. **Upgrade `HttpEngine` to Dynamic Work-Stealing Segmentation**
   - *Target*: `crates/mdm-engines/src/http/mod.rs`
   - *Changes*:
     - Replace static `build_segments()` with a shared segment table where `end_byte` is an `AtomicU64`. When a worker finishes, it splits the midpoint of the largest remaining range (≥ 512 KiB, 4 KiB aligned).
     - Switch probe from `HEAD` → `GET Range: bytes=0-` (reuse response stream as Worker #0 to save a round trip).
     - Give each worker its own HTTP/1.1 `reqwest::Client` option (keep HTTP/2 opt-in per task) so parallel segments get independent TCP congestion windows.
     - Increase `WRITE_BUFFER_BYTES` from `128 KiB` → `512 KiB`–`1 MiB` (configurable or tuned by speed).
     - Add **`HostLimits`** table to auto-scale down concurrency on `429`/`503`/post-probe `403`/connect resets and remember limits per host in memory/SQLite.
     - Add **reproducible chaos/throughput benchmarks** (port or run against a local `axum` fault-injection server modeled after `prism-testserver`).
3. **Browser Extension (MV3) + Native Messaging Host (`mdm-native-host`)**
   - *Why*: This is the **#1 feature users expect** from an IDM-class download manager. Without a browser extension, MDM feels manual compared to Prism and IDM.
   - *Architecture (reusing MDM's security model)*:
     - Add a new lightweight Rust workspace crate `crates/mdm-native-host` (stdio JSON ↔ `127.0.0.1` loopback `axum` server in `mdm-core`, protected by a random 256-bit Bearer token in `%LOCALAPPDATA%\Mask\MaskDownloadManager\ipc.json`).
     - Single TypeScript MV3 extension supporting Chrome/Edge/Brave/Opera/Vivaldi + Firefox build.
     - Start with MVP scope: download interception (`onDeterminingFilename`), extension/MIME/min-size/site-exclude rules, `Alt`/`Ctrl`/`Shift` bypass key, cookie/referer/UA forwarding (encrypted via DPAPI v2!), and right-click "Download with MDM".
     - Phase 2 of extension: floating video download button, `webRequest` HLS/DASH stream sniffer, and "Download all links".

### 🟠 P1 — High-Impact Feature Parity (Power Users & Daily Polish)

4. **Windows Mark of the Web (`Zone.Identifier`) & Post-Download Antivirus Hook**
   - Write NTFS `Zone.Identifier` ADS on completed HTTP/torrent/video files (opt-out toggle in Settings → Security/Downloads) so Windows SmartScreen protects users.
   - Add optional post-download scan hook invoking Windows Defender (`MpCmdRun.exe -Scan -ScanType 3 -File`) or custom scanner command, with extension filter.
5. **Post-Queue OS Power Actions**
   - *Target*: `crates/mdm-models/src/queue.rs`, `crates/mdm-models/src/schedule.rs`, `crates/mdm-core/src/manager.rs`
   - Expand `auto_exit_armed` into a proper `PostQueueAction` enum: `None`, `ExitApp`, `Sleep`, `Hibernate`, `Shutdown`, `Lock`, `PlaySound`, `RunCommand`. Keep the countdown banner with a prominent **Cancel** button.
6. **Upgrade Video & Audio Engine (`crates/mdm-engines/src/ytdlp/mod.rs`)**
   - Add **accelerated plain-HTTP format downloading** (pass direct media URLs to `HttpEngine`, then mux via `ffmpeg`).
   - Add **SponsorBlock** toggle (`Off` / `Mark` / `Remove`).
   - Add **codec preference** (`AV1` / `VP9` / `H.264` / Auto) and **sidecar subtitle file export** (`.srt`/`.vtt`).
   - Add **clip/section cutting** (`start`–`end` timestamp) and **auto-remux `.ts`/`.mkv` → `.mp4`**.
   - Add optional **playlist numbering** (`01 - Title`).
   - Expose **8K/4320p** preset alongside 4K/2160p.
7. **Complete Archive Support & Safe Multi-Format Extraction**
   - Expand `.zip`-only auto-extract to `.7z`, `.tar`, `.tar.gz`, `.tar.xz`, `.tar.bz2`, `.tar.zst` (and optionally `.rar` + split archives).
   - Add symlink skipping, decompression-ratio bomb guard, free-space check, temp-dir atomic rename, optional delete-archive-after, and **DPAPI-encrypted saved archive password list**.
8. **Expand Checksum, HTTP Auth & Proxy Rules**
   - Add **MD5** and **SHA-1** alongside SHA-256 in the verifier.
   - Add **HTTP Digest** (and optionally NTLM) authentication.
   - Add **preserve server `Last-Modified` timestamp** toggle.
   - Add proxy **bypass wildcards** and **`only_for` host list**.
9. **Torrent QoL Improvements (`crates/mdm-engines/src/aria2/mod.rs`)**
   - Add `.torrent` **watch folder** auto-ingestion.
   - Add global **extra trackers** setting.
   - Add **"save multi-file torrent without wrapper folder"** option.
   - *(Longer-term evaluation)*: Consider whether switching from `aria2c` to embedded **`librqbit`** is worth eliminating the external binary dependency (note: check `librqbit-utp` Windows stability first!).
10. **Unlimited Custom Queues & Per-Queue Speed Limits**
    - Replace fixed 3 queues (`general`, `video`, `torrent`) with user-created queues (keeping the 3 defaults), drag-to-reorder priority, and per-queue hierarchical rate limits.

### 🟡 P2 — UX Upgrades & Standout Differentiators

11. **Multi-Window / Floating UX Companions**
    - **Floating Mini Window / Speed Widget** and **Drop Zone** (using `eframe` secondary viewports or compact always-on-top mode) so users can monitor/drop links without keeping the full window open.
    - **Rich Segment/Connection Map Visualizer** in the Downloads Inspector (and optional detached Details window) showing each active worker's byte range & live speed bar—looks awesome and helps debug slow downloads.
12. **Batch Downloads & Site Grabber**
    - Pattern expansion dialog: `https://example.com/file[001-100].zip`, `[a-z]`, plus `.txt` URL list import.
    - Polite BFS **Site Grabber** (routed strictly through `SafeDnsResolver` so it stays SSRF-safe!) with extension filters, depth/max-pages caps, `robots.txt`, and embedded media discovery.
13. **Persistent Download Statistics Dashboard**
    - Extend `mdm-database` with a lightweight aggregate `statistics` table tracking bytes/count by day, domain, and category (with domain exclusion list) alongside the live speed graph.
14. **List Hygiene, Sound Feedback & Quick Limits**
    - Add **Trash (soft delete)** with undo/restore, **"Keep in list" pin**, and auto-cleanup after N days / remove missing files.
    - Add optional **completion/failure sounds** (a small set of crisp WAV chimes + volume slider + custom file picker).
    - Add **status-bar quick speed-limit preset menu** (e.g., `Unlimited`, `10 MB/s`, `2 MB/s`, `512 KB/s`, custom).
    - Add **Auto-open finished files** protected by a strict executable/script blocklist.
15. **Remote ZIP Peek & Partial Extraction**
    - Add a "View ZIP Contents" action in the Add Download modal using HTTP `Range` requests on the ZIP central directory so users can grab a single file out of a multi-GB archive.
16. **Mirrors Support**
    - Allow attaching alternate mirror URLs to an HTTP task (validated for matching size + strong validators) for round-robin / failover fetching.

### 🟢 P3 — Ecosystem, AI Workflows & Cross-Platform Expansion

17. **MDM CLI & MCP Server (Built Into `mdm-native-host` or `mdm-cli`)**
    - Expose an opt-in local control API + stdio MCP server (`add_download`, `list_downloads`, `get_download`, `wait_for_download`, `pause_downloads`, `resume_downloads`, `remove_downloads`, `set_speed_limit`, `list_queues`, `start_queue`, `stop_queue`) so AI coding agents (Claude, Cursor, VS Code, Antigravity) and user scripts can drive MDM directly.
18. **AI Model Downloader (Hugging Face Integration)**
    - High value for developers/local-LLM users: browse/paste `owner/repo`, auto-group GGUF quantizations, store gated HF token **encrypted with DPAPI v2** (stronger than Prism's plaintext storage!), auto-verify SHA-256 against HF metadata, mirror support (`hf-mirror.com`).
19. **Internationalization (i18n) & Accessibility**
    - Extract UI strings out of `mdm-ui` into a structured locale layer (e.g., `fluent` or JSON key maps) starting with high-demand languages. Note: `egui` requires careful font fallback configuration for CJK/Arabic/Indic scripts and RTL shaping.
20. **Standalone Media Tools Sheet (FFmpeg Wrapper)**
    - Since MDM already manages `ffmpeg`/`ffprobe`, adding a lightweight "Tools" view for **Convert**, **Compress to target size (e.g. 10 MB / 25 MB)**, and **Pack to ZIP** delivers massive user value with very little new code.
21. **LAN Sharing (LocalSend v2 Protocol — Optional)**
    - Pure-Rust LocalSend-compatible LAN transfer module (similar to `prism-send`) if MDM wants to become an all-in-one file movement utility.
22. **Cross-Platform Evaluation (Linux / macOS)**
    - Isolate Windows-specific APIs (`DPAPI`, `FSCTL_SET_SPARSE`, `MoveFileExW`, PowerShell toasts, `windows-sys`) behind a clean `mdm-platform` module (like Prism's `platform.rs`) so future macOS/Linux builds become feasible (using OS Keychain / Secret Service in place of DPAPI).
23. **Formal Verification, Chaos Testing & Code Signing**
    - Promote MDM's inline test servers into a reusable `mdm-testserver` crate with deterministic throttling, connection caps, random drops, redirect chains, and weak-ETag simulation.
    - Add property/fuzz tests (or Kani harnesses) for segment splitting math (`end_byte` atomic shrink invariants) and `bencode.rs`.
    - Explore open-source code signing (e.g., SignPath Foundation for MIT projects) to eliminate Windows SmartScreen warnings.

### Suggested Execution Order (Practical Milestones)

| Milestone | Scope | Expected Impact |
| --- | --- | --- |
| **MDM v1.4 — "Faster Core"** | Dynamic work-stealing HTTP engine, `GET 0-` probe, per-worker HTTP/1.1 option, `HostLimits`, 1 MiB buffer, real FTP/FTPS or clean disable, `mdm-testserver` benchmarks, MOTW + Defender scan hook | Massive speed & reliability jump on real throttled/flaky servers |
| **MDM v1.5 — "Browser Connected"** | `mdm-native-host` + Bearer IPC + MV3 Chromium/Firefox extension (capture, bypass key, cookie forwarding encrypted with DPAPI v2), post-queue OS power actions | Closes the #1 gap vs Prism and IDM |
| **MDM v1.6 — "Media & Power Suite"** | Accelerated HTTP video path, SponsorBlock, codec pref, section trim, MP4 remux, sidecar subs, multi-format safe archive extraction (7z/tar/RAR), batch URLs, unlimited queues, status-bar speed presets, completion sounds | Matches power-user expectations |
| **MDM v2.0 — "Automation & Ecosystem"** | Floating Mini Window/Drop Zone, connection map visualizer, MCP + CLI server, Hugging Face downloader (DPAPI-protected tokens), Site Grabber (SSRF-safe), remote ZIP peek, Media Tools (convert/shrink), persistent statistics, Trash/pin | Exceeds Prism on security while matching/surpassing breadth |

---

## 15. Anti-Patterns to Avoid When Adopting Prism Features

1. **Do NOT store new secrets in plaintext JSON** — Every new token (`hf_token`, `browser_cookies`, `archive_passwords`, `grabber_login`) must pass through `mdm_database::credentials::protect_secret` (DPAPI v2).
2. **Do NOT let new crawlers/fetchers bypass `SafeDnsResolver`** — If you add a Site Grabber, Hugging Face client, remote ZIP peek, or `.torrent` HTTP fetcher, enforce SSRF + DNS pinning + cross-origin auth stripping everywhere.
3. **Do NOT bloat MDM into a slow WebView app** — Keep the native `egui` shell lean! Only add secondary features as modular crates/panels that stay dormant (zero CPU/RAM) until invoked.
4. **Do NOT ship unguarded archive extraction or auto-open** — Always keep decompression-ratio limits, symlink skipping, entry caps, and a strict `NEVER_OPEN` blocklist.

---

## 16. Reference File Index

### MDM (`c:\MyFiles\projects\mdm`)
- Workspace manifest: [Cargo.toml](file:///c:/MyFiles/projects/mdm/Cargo.toml)
- Architecture overview: [architecture.md](file:///c:/MyFiles/projects/mdm/docs/architecture.md)
- Engines & security: [engines.md](file:///c:/MyFiles/projects/mdm/docs/engines.md)
- Database schema: [database.md](file:///c:/MyFiles/projects/mdm/docs/database.md)
- Development & packaging: [development.md](file:///c:/MyFiles/projects/mdm/docs/development.md)
- HTTP engine: [http/mod.rs](file:///c:/MyFiles/projects/mdm/crates/mdm-engines/src/http/mod.rs)
- Video engine: [ytdlp/mod.rs](file:///c:/MyFiles/projects/mdm/crates/mdm-engines/src/ytdlp/mod.rs)
- Torrent engine: [aria2/mod.rs](file:///c:/MyFiles/projects/mdm/crates/mdm-engines/src/aria2/mod.rs)
- SSRF / URL security: [security.rs](file:///c:/MyFiles/projects/mdm/crates/mdm-engines/src/security.rs)
- Component registry: [registry.rs](file:///c:/MyFiles/projects/mdm/crates/mdm-engines/src/components/registry.rs)
- Domain models: [download.rs](file:///c:/MyFiles/projects/mdm/crates/mdm-models/src/download.rs), [settings.rs](file:///c:/MyFiles/projects/mdm/crates/mdm-models/src/settings.rs), [schedule.rs](file:///c:/MyFiles/projects/mdm/crates/mdm-models/src/schedule.rs)
- Core manager: [manager.rs](file:///c:/MyFiles/projects/mdm/crates/mdm-core/src/manager.rs)
- UI & settings: [app.rs](file:///c:/MyFiles/projects/mdm/crates/mdm-ui/src/app.rs), [settings_page.rs](file:///c:/MyFiles/projects/mdm/crates/mdm-ui/src/pages/settings_page.rs)

### Prism Download Manager (`c:\MyFiles\projects\mdm\prism-download-manager`)
- Workspace manifest: [Cargo.toml](file:///c:/MyFiles/projects/mdm/prism-download-manager/Cargo.toml)
- Architecture overview: [ARCHITECTURE.md](file:///c:/MyFiles/projects/mdm/prism-download-manager/ARCHITECTURE.md)
- Benchmarks: [benchmarks.md](file:///c:/MyFiles/projects/mdm/prism-download-manager/docs/benchmarks.md)
- Settings schema: [settings.rs](file:///c:/MyFiles/projects/mdm/prism-download-manager/crates/prism-core/src/settings.rs)
- Database: [db.rs](file:///c:/MyFiles/projects/mdm/prism-download-manager/crates/prism-core/src/db.rs)
- FTP/FTPS engine: [ftp.rs](file:///c:/MyFiles/projects/mdm/prism-download-manager/crates/prism-engine/src/ftp.rs)
- Embedded torrent engine: [prism-torrent/src/lib.rs](file:///c:/MyFiles/projects/mdm/prism-download-manager/crates/prism-torrent/src/lib.rs)
- Remote ZIP peek: [zipdir.rs](file:///c:/MyFiles/projects/mdm/prism-download-manager/crates/prism-core/src/zipdir.rs)
- Archive extractor: [archive.rs](file:///c:/MyFiles/projects/mdm/prism-download-manager/crates/prism-core/src/archive.rs)
- Antivirus hook: [antivirus.rs](file:///c:/MyFiles/projects/mdm/prism-download-manager/crates/prism-core/src/antivirus.rs)
- Site Grabber: [grabber.rs](file:///c:/MyFiles/projects/mdm/prism-download-manager/crates/prism-core/src/grabber.rs)
- Hugging Face client: [huggingface.rs](file:///c:/MyFiles/projects/mdm/prism-download-manager/crates/prism-core/src/huggingface.rs)
- Media Tools: [media.rs](file:///c:/MyFiles/projects/mdm/prism-download-manager/crates/prism-core/src/media.rs)
- Prism Send (LAN): [prism-send/src/lib.rs](file:///c:/MyFiles/projects/mdm/prism-download-manager/crates/prism-send/src/lib.rs)
- MCP server: [mcp.rs](file:///c:/MyFiles/projects/mdm/prism-download-manager/crates/prism-native-host/src/mcp.rs)
- CLI: [cli.rs](file:///c:/MyFiles/projects/mdm/prism-download-manager/crates/prism-native-host/src/cli.rs)
