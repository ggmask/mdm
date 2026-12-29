pub mod clipboard;
pub mod diagnostics;
pub mod events;
pub mod ipc;
pub mod manager;
pub mod notifications;
pub mod queue;
pub mod scheduler;

pub use diagnostics::{LogBuffer, init_tracing};
pub use events::EventBus;
pub use manager::{DownloadManager, ManagerSnapshot};
pub use mdm_database::credentials::{protect_secret, unprotect_secret};
pub use mdm_engines::app_update::{
    self, AppUpdateAsset, AppUpdateCancelHandle, AppUpdateInfo, BUY_ME_A_COFFEE_URL, ISSUES_URL,
    RELEASES_URL, REPO_URL, check_for_app_update, download_app_update_asset,
};
pub use mdm_engines::ytdlp::is_explicit_playlist_url;
pub use mdm_engines::{
    antivirus, batch, checksum, grabber, huggingface, postprocess, power, zip_peek,
};

/// Returns `true` when the current executable appears to be installed via the Inno Setup installer.
pub fn is_likely_installed_copy() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let Some(dir) = exe.parent() else {
        return false;
    };
    if dir.join("unins000.exe").exists() {
        return true;
    }
    let lower = dir.to_string_lossy().to_ascii_lowercase();
    lower.contains("\\program files")
}

/// Launches the downloaded Windows installer executable detached from the current process.
pub fn launch_update_installer(installer_path: &std::path::Path) -> anyhow::Result<()> {
    std::process::Command::new(installer_path)
        .spawn()
        .map_err(|e| {
            anyhow::anyhow!(
                "Failed to launch installer {}: {e}",
                installer_path.display()
            )
        })?;
    Ok(())
}

/// Opens Windows Explorer highlighting a downloaded update file (for portable replacement).
pub fn reveal_file_in_explorer(path: &std::path::Path) -> anyhow::Result<()> {
    std::process::Command::new("explorer.exe")
        .arg(format!("/select,{}", path.display()))
        .spawn()
        .map_err(|e| anyhow::anyhow!("Failed to open Explorer for {}: {e}", path.display()))?;
    Ok(())
}

/// Opens an `http://` or `https://` URL in the user's default Windows browser via `ShellExecuteW`.
/// Avoids relying on `eframe`'s optional `links` feature and spawns no shell/console window.
pub fn open_external_url(raw_url: &str) -> anyhow::Result<()> {
    let parsed =
        url::Url::parse(raw_url).map_err(|e| anyhow::anyhow!("Invalid URL '{raw_url}': {e}"))?;
    if !matches!(parsed.scheme(), "https" | "http") {
        anyhow::bail!(
            "Refusing to open non-HTTP(S) URL scheme '{}'",
            parsed.scheme()
        );
    }

    #[cfg(windows)]
    {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use std::ptr;

        #[link(name = "shell32")]
        unsafe extern "system" {
            fn ShellExecuteW(
                hwnd: *mut std::ffi::c_void,
                operation: *const u16,
                file: *const u16,
                parameters: *const u16,
                directory: *const u16,
                show_cmd: i32,
            ) -> isize;
        }

        const SW_SHOWNORMAL: i32 = 1;
        let op: Vec<u16> = OsStr::new("open").encode_wide().chain(Some(0)).collect();
        let target: Vec<u16> = OsStr::new(parsed.as_str())
            .encode_wide()
            .chain(Some(0))
            .collect();
        // SAFETY: `op` and `target` are valid null-terminated UTF-16 buffers alive for the call.
        let result = unsafe {
            ShellExecuteW(
                ptr::null_mut(),
                op.as_ptr(),
                target.as_ptr(),
                ptr::null(),
                ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        if result <= 32 {
            anyhow::bail!("Windows failed to open URL (ShellExecuteW code {result})");
        }
        Ok(())
    }

    #[cfg(not(windows))]
    {
        anyhow::bail!("Unsupported platform")
    }
}
