# MDM Development & Packaging Guide

## Prerequisites

1. **Rust Toolchain**: Stable `rustup` toolchain (`1.88+`, Edition `2024`) targeting `x86_64-pc-windows-msvc` and/or `aarch64-pc-windows-msvc`.
2. **MSVC Build Tools & Windows SDK**: Visual Studio Build Tools with the C++ desktop workload (`link.exe`, UCRT, Windows 10/11 SDK headers and `.lib` files). Add the **C++ ARM64/ARM64EC build tools** component in Visual Studio Installer to compile `aarch64-pc-windows-msvc` locally.
3. **Static CRT**: Configured in [`.cargo/config.toml`](../.cargo/config.toml) (`+crt-static`) so release binaries run cleanly without separate VC++ redistributables.
4. **Inno Setup 6** *(optional)*: `ISCC.exe` (auto-detected on `PATH`, `Program Files (x86)`, `Program Files`, or `%LOCALAPPDATA%\Programs\Inno Setup 6\ISCC.exe`) to generate the Windows installer.

---

## Avoiding the Git MSYS `link.exe` Collision on Windows

If Git for Windows is on your `PATH`, its POSIX `/usr/bin/link.exe` can shadow MSVC's `link.exe`, causing C build scripts (`libsqlite3-sys`, `aws-lc-sys`) to fail. Always use either:

- A **Developer PowerShell / x64 Native Tools Command Prompt**, or
- The provided [`scripts/build.ps1`](../scripts/build.ps1) helper, or
- Prepending MSVC `Hostx64\x64` bin + Windows SDK `INCLUDE`/`LIB` in your shell session (see [README.md](../README.md#windows-msvc-linker-environment)).

---

## Common Developer Commands

```powershell
# Fast compile check across all workspace targets
cargo check --workspace --all-targets

# Run all workspace formatting, lints, and tests
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# Launch GUI app directly from source
cargo run -p mdm-app

# Launch minimized to tray
cargo run -p mdm-app -- --minimized
```

### Targeted Testing

```powershell
# HTTP engine, SSRF/redirect guards, bencode parser, and yt-dlp helpers
cargo test -p mdm-engines

# Core DownloadManager, QueueManager, clipboard, and recovery workflows
cargo test -p mdm-core

# SQLite migrations, DPAPI roundtrip, backup/restore, and 100k history benchmark
cargo test -p mdm-database

# Lucide SVG vector icon parsing & rasterization check
cargo test -p mdm-ui
```

---

## Building the Release Binary & Installer

```powershell
# Run tests + build x64 release (target\x86_64-pc-windows-msvc\release\portable-x64-v1.3.0.exe)
.\scripts\build.ps1 -Release

# Run tests + build x64 release + compile installer (target\installer\setup-x64-v1.3.0.exe)
.\scripts\build.ps1 -Release -Installer

# Build ARM64 release + installer (outputs portable-arm64-v1.3.0.exe & setup-arm64-v1.3.0.exe)
.\scripts\build.ps1 -Arch arm64 -Release -Installer

# Build both x64 and ARM64 release binaries + installers
.\scripts\build.ps1 -Arch both -Release -Installer
```

The Inno Setup script ([`installer/mdm.iss`](../installer/mdm.iss)) packages:
- `target\release\mdm.exe`
- `README.md` & `LICENSE`
- Optional desktop shortcut and Windows startup registry entry (`--minimized`)

---

## UI & Icon Notes

- App icon (`assets/icons/icon.ico`, generated from `assets/icons/icon.svg`) and Windows `VERSIONINFO` are embedded statically into `mdm.exe` via [`app/mdm.rc`](../app/mdm.rc) and [`app/build.rs`](../app/build.rs) using Windows SDK `rc.exe`. Runtime window, tray, and in-app brand icons dynamically swap `#14181F` ↔ `#00E5FF` between Light and Dark themes in [`crates/mdm-ui/src/branding.rs`](../crates/mdm-ui/src/branding.rs).
- Vector icons live under [`assets/icons/lucide/`](../assets/icons/lucide/) and are embedded and validated at test time (`icons::tests::all_lucide_svgs_parse_and_rasterize_cleanly`).
- Theme tokens and 5 accent palettes are defined in [`crates/mdm-ui/src/theme.rs`](../crates/mdm-ui/src/theme.rs) and cached per frame signature in [`crates/mdm-ui/src/app.rs`](../crates/mdm-ui/src/app.rs).
- All asynchronous actions in the UI dispatch through `DownloadManager` and update state via `ManagerSnapshot` / `EventBus` so frame rendering never blocks.
