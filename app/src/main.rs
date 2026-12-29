#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cli;
mod mcp;

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui;
use mdm_core::{DownloadManager, init_tracing};
use mdm_ui::MdmApp;

struct CliArgs {
    start_minimized: bool,
    data_dir: Option<PathBuf>,
    downloads_dir: Option<PathBuf>,
}

fn parse_args() -> anyhow::Result<CliArgs> {
    let mut start_minimized = false;
    let mut data_dir = None;
    let mut downloads_dir = None;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--minimized" => start_minimized = true,
            "--data-dir" => {
                let val = args
                    .next()
                    .filter(|v| !v.starts_with("--"))
                    .ok_or_else(|| anyhow::anyhow!("--data-dir requires a directory path"))?;
                data_dir = Some(PathBuf::from(val));
            }
            "--downloads-dir" => {
                let val = args
                    .next()
                    .filter(|v| !v.starts_with("--"))
                    .ok_or_else(|| anyhow::anyhow!("--downloads-dir requires a directory path"))?;
                downloads_dir = Some(PathBuf::from(val));
            }
            "--help" | "-h" => {
                println!(
                    "Mask Download Manager {}\n\nUsage: mdm.exe [OPTIONS]\n  --minimized             Start minimized\n  --data-dir <PATH>       Override application data directory\n  --downloads-dir <PATH>  Override default downloads directory",
                    env!("CARGO_PKG_VERSION")
                );
                std::process::exit(0);
            }
            "--version" | "-V" => {
                println!("mdm {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            other => {
                anyhow::bail!("Unknown argument: {other}");
            }
        }
    }

    Ok(CliArgs {
        start_minimized,
        data_dir,
        downloads_dir,
    })
}

#[cfg(windows)]
struct SingleInstanceGuard {
    handle: *mut std::ffi::c_void,
}

#[cfg(windows)]
impl SingleInstanceGuard {
    fn acquire(name: &str) -> Option<Self> {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn CreateMutexW(
                attrs: *mut std::ffi::c_void,
                initial_owner: i32,
                name: *const u16,
            ) -> *mut std::ffi::c_void;
            fn GetLastError() -> u32;
            fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
        }
        const ERROR_ALREADY_EXISTS: u32 = 183;
        let wide: Vec<u16> = std::ffi::OsStr::new(name)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let handle = unsafe { CreateMutexW(std::ptr::null_mut(), 0, wide.as_ptr()) };
        if handle.is_null() {
            return None;
        }
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe {
                CloseHandle(handle);
            }
            return None;
        }
        Some(Self { handle })
    }
}

#[cfg(windows)]
impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
        }
        if !self.handle.is_null() {
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }
}

fn main() -> anyhow::Result<()> {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(first) = raw_args.first() {
        let (_, default_data_dir) = DownloadManager::default_dirs();
        if first == "--mcp" {
            let code = mcp::run_mcp_server(default_data_dir);
            std::process::exit(code);
        }
        if matches!(
            first.as_str(),
            "add"
                | "list"
                | "get"
                | "wait"
                | "pause"
                | "resume"
                | "remove"
                | "stats"
                | "queues"
                | "queue"
                | "limit"
        ) {
            let code = cli::run_cli(first, &raw_args[1..], &default_data_dir);
            std::process::exit(code);
        }
    }

    let cli = parse_args()?;

    #[cfg(windows)]
    let _instance_guard =
        match SingleInstanceGuard::acquire("Local\\MaskDownloadManager_SingleInstance") {
            Some(g) => g,
            None => {
                // Another instance is already running with this session; exit cleanly.
                return Ok(());
            }
        };

    let (default_dl_dir, default_data_dir) = DownloadManager::default_dirs();
    let downloads_dir = cli.downloads_dir.unwrap_or(default_dl_dir);
    let data_dir = cli.data_dir.unwrap_or(default_data_dir);
    let logs_dir = data_dir.join("logs");
    let log_buffer = match init_tracing(&logs_dir, "info") {
        Ok(buf) => Some(buf),
        Err(err) => {
            eprintln!("Warning: failed to initialize file logging: {err}");
            None
        }
    };

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(8)
        .enable_all()
        .thread_name("mdm-tokio")
        .build()?;

    let manager = rt.block_on(DownloadManager::new_with_dirs(
        downloads_dir,
        data_dir.clone(),
        false,
        log_buffer,
    ))?;
    let rt_handle = rt.handle().clone();

    // Start the pure-Rust loopback Bearer-token IPC server (requests are rejected unless
    // automation.ipc_enabled or automation.mcp_enabled is turned on in Settings).
    let ipc_cancel = tokio_util::sync::CancellationToken::new();
    let ipc_mgr = Arc::clone(&manager);
    let ipc_cancel_clone = ipc_cancel.clone();
    let ipc_dir = data_dir;
    rt.spawn(async move {
        if let Err(e) = mdm_core::ipc::spawn_ipc_server(ipc_mgr, ipc_dir, ipc_cancel_clone).await {
            tracing::warn!("Failed starting local IPC control server: {e}");
        }
    });

    let initial_snap = rt.block_on(manager.snapshot());
    let initial_dark =
        mdm_ui::theme::MdmPalette::from_settings(&initial_snap.settings.appearance, true).dark;
    let app_icon = build_window_icon(initial_dark);
    let viewport = egui::ViewportBuilder::default()
        .with_title("Mask Download Manager (MDM)")
        .with_inner_size([1120.0, 720.0])
        .with_min_inner_size([740.0, 520.0])
        .with_icon(app_icon);

    let native_options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    let mgr_for_exit = manager.clone();
    let run_res = eframe::run_native(
        "Mask Download Manager",
        native_options,
        Box::new(move |cc| {
            Ok(Box::new(MdmApp::new(
                cc,
                Arc::clone(&manager),
                rt_handle,
                initial_snap,
                cli.start_minimized,
            )))
        }),
    );

    ipc_cancel.cancel();
    rt.block_on(mgr_for_exit.shutdown());

    if let Err(err) = run_res {
        anyhow::bail!("UI runtime error: {err}");
    }
    Ok(())
}

fn build_window_icon(dark: bool) -> egui::IconData {
    let size = 64_u32;
    egui::IconData {
        rgba: mdm_ui::branding::render_brand_icon_rgba_for_theme(size, dark),
        width: size,
        height: size,
    }
}
