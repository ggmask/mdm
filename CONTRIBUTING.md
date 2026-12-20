# Contributing to Mask Download Manager (MDM)

Thank you for your interest in contributing to Mask Download Manager!

## Development Setup

1. Install **Rust** (stable toolchain, Edition 2024 / Rust 1.88+ targeting `x86_64-pc-windows-msvc`).
2. Install **Visual Studio Build Tools** with the C++ desktop workload and Windows 10/11 SDK (`rc.exe` is required by `app/build.rs` to embed the Windows icon and version info).
3. Clone the repository and configure your shell environment if Git for Windows' MSYS `link.exe` precedes MSVC `link.exe` in `PATH` (see [README.md](README.md#windows-msvc-linker-environment)).

## Quality Gates

Before opening a pull request, run all checks locally and ensure zero warnings and zero failures:

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## Coding Guidelines

- Keep `crates/mdm-models` free of OS/network/database I/O.
- Keep UI drawing in `crates/mdm-ui` strictly non-blocking: execute async operations on the Tokio runtime via `DownloadManager` and communicate back through snapshots/events.
- Encrypt sensitive task/network secrets using `mdm_database::credentials::protect_secret` (Windows DPAPI) and never log raw credentials or tokens (`redact_url_for_logs` / `redact_secrets`).
- Validate external URLs, redirects, archive entries, and process arguments for SSRF, path traversal, and flag injection.
- Add unit or integration tests in the relevant crate (`mdm-core`, `mdm-database`, `mdm-engines`, or `mdm-ui`) for every bug fix or new feature.

## Submitting Changes

1. Create a feature or fix branch from `main`.
2. Keep commits focused and descriptive.
3. Open a pull request describing the motivation, architectural impact, and verification commands run.
