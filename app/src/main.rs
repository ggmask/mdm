#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::Arc;

use eframe::egui;
use mdm_core::{DownloadManager, init_tracing};
use mdm_ui::MdmApp;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let start_minimized = args.iter().any(|a| a == "--minimized");
    let custom_data_dir = args
        .windows(2)
        .find(|w| w[0] == "--data-dir")
        .map(|w| std::path::PathBuf::from(&w[1]));
    let custom_downloads_dir = args
        .windows(2)
        .find(|w| w[0] == "--downloads-dir")
        .map(|w| std::path::PathBuf::from(&w[1]));

    let (default_dl_dir, default_data_dir) = DownloadManager::default_dirs();
    let downloads_dir = custom_downloads_dir.unwrap_or(default_dl_dir);
    let data_dir = custom_data_dir.unwrap_or(default_data_dir);
    let logs_dir = data_dir.join("logs");
    let log_buffer = init_tracing(&logs_dir, "info").ok();

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("mdm-tokio")
        .build()?;

    let manager = rt.block_on(DownloadManager::new_with_dirs(
        downloads_dir,
        data_dir,
        false,
        log_buffer,
    ))?;
    let rt_handle = rt.handle().clone();

    let app_icon = build_window_icon();
    let viewport = egui::ViewportBuilder::default()
        .with_title("Mask Download Manager (MDM)")
        .with_inner_size([1240.0, 800.0])
        .with_min_inner_size([920.0, 620.0])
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
                start_minimized,
            )))
        }),
    );

    rt.block_on(mgr_for_exit.shutdown());

    if let Err(err) = run_res {
        anyhow::bail!("UI runtime error: {err}");
    }
    Ok(())
}

fn build_window_icon() -> egui::IconData {
    let size = 64_u32;
    egui::IconData {
        rgba: mdm_ui::branding::render_brand_icon_rgba(size),
        width: size,
        height: size,
    }
}
