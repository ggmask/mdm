use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::DateTime;
use mdm_models::{DownloadSettings, should_auto_open};

/// Writes Windows Mark of the Web (`Zone.Identifier` NTFS Alternate Data Stream)
/// so Windows SmartScreen treats downloaded files with appropriate security zone checks.
pub fn write_mark_of_the_web(path: &Path, source_url: &str, referrer: Option<&str>) {
    #[cfg(windows)]
    {
        // Only write MOTW for non-loopback internet URLs.
        let lower = source_url.trim().to_ascii_lowercase();
        if lower.starts_with("http://127.")
            || lower.starts_with("http://localhost")
            || lower.starts_with("http://[::1]")
        {
            return;
        }
        let mut ads = path.as_os_str().to_os_string();
        ads.push(":Zone.Identifier");
        let ads_path = std::path::PathBuf::from(ads);
        if let Ok(mut f) = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&ads_path)
        {
            let mut content = String::from("[ZoneTransfer]\r\nZoneId=3\r\n");
            if let Some(r) = referrer.filter(|s| !s.trim().is_empty()) {
                content.push_str(&format!("ReferrerUrl={}\r\n", sanitize_ini_value(r)));
            }
            content.push_str(&format!("HostUrl={}\r\n", sanitize_ini_value(source_url)));
            let _ = f.write_all(content.as_bytes());
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (path, source_url, referrer);
    }
}

#[cfg(windows)]
fn sanitize_ini_value(s: &str) -> String {
    s.chars().filter(|&c| c != '\r' && c != '\n').collect()
}

/// Applies an HTTP `Last-Modified` or FTP `MDTM` timestamp onto a finished file.
pub fn apply_server_timestamp(path: &Path, last_modified_header: &str) {
    let Ok(dt) = DateTime::parse_from_rfc2822(last_modified_header.trim()) else {
        return;
    };
    let ts_secs = dt.timestamp();
    if ts_secs <= 0 {
        return;
    }
    let sys_time = UNIX_EPOCH + Duration::from_secs(ts_secs as u64);
    let _ = set_file_modified_time(path, sys_time);
}

#[cfg(windows)]
fn set_file_modified_time(path: &Path, time: SystemTime) -> std::io::Result<()> {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;

    #[repr(C)]
    struct FileTime {
        low: u32,
        high: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetFileTime(
            h_file: *mut c_void,
            lp_creation_time: *const FileTime,
            lp_last_access_time: *const FileTime,
            lp_last_write_time: *const FileTime,
        ) -> i32;
    }

    let file = File::options().write(true).open(path)?;
    let dur = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let ticks = (dur.as_secs().saturating_add(11_644_473_600))
        .saturating_mul(10_000_000)
        .saturating_add(u64::from(dur.subsec_nanos() / 100));
    let ft = FileTime {
        low: (ticks & 0xFFFF_FFFF) as u32,
        high: (ticks >> 32) as u32,
    };
    let ok = unsafe {
        SetFileTime(
            file.as_raw_handle(),
            std::ptr::null(),
            std::ptr::null(),
            &ft,
        )
    };
    if ok == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn set_file_modified_time(_path: &Path, _time: SystemTime) -> std::io::Result<()> {
    Ok(())
}

/// Safely opens a completed file with the OS default app ONLY if allowed by settings
/// and NOT on the `NEVER_OPEN_EXTENSIONS` safety blocklist.
pub fn maybe_auto_open(settings: &DownloadSettings, path: &Path) -> bool {
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    if !should_auto_open(settings, file_name) || !path.exists() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("explorer.exe")
            .arg(path)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .is_ok()
    }
    #[cfg(not(windows))]
    {
        false
    }
}
