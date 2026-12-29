use std::path::{Path, PathBuf};
use std::process::Stdio;

use mdm_models::{AntivirusKind, AntivirusSettings};
use tokio::process::Command;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanResult {
    Clean,
    Infected { detail: String },
    Error { detail: String },
    Skipped,
}

/// Scans a finished download using Windows Defender, ClamAV, or a configured custom command.
pub async fn scan_file(cfg: &AntivirusSettings, path: &Path) -> ScanResult {
    if !cfg.enabled || !path.exists() {
        return ScanResult::Skipped;
    }
    if !cfg.extensions.is_empty() {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .trim_start_matches('.')
            .to_ascii_lowercase();
        let allowed = cfg
            .extensions
            .iter()
            .any(|e| e.trim().trim_start_matches('.').eq_ignore_ascii_case(&ext));
        if !allowed {
            return ScanResult::Skipped;
        }
    }

    let Some((exe, args)) = locate_scanner(cfg) else {
        return ScanResult::Error {
            detail: "Configured antivirus scanner was not found on this system.".into(),
        };
    };

    let mut cmd = Command::new(&exe);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd.kill_on_drop(true)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for a in args {
        if a.contains("{file}") {
            cmd.arg(a.replace("{file}", &path.to_string_lossy()));
        } else {
            cmd.arg(a);
        }
    }

    match tokio::time::timeout(std::time::Duration::from_secs(120), cmd.output()).await {
        Ok(Ok(out)) => {
            let code = out.status.code().unwrap_or(-1);
            let combined = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            let effective_kind = match cfg.kind {
                AntivirusKind::Auto if cfg!(windows) => AntivirusKind::Defender,
                AntivirusKind::Auto => AntivirusKind::ClamAv,
                k => k,
            };
            match (effective_kind, code) {
                (_, 0) => ScanResult::Clean,
                (AntivirusKind::Defender, 2) | (AntivirusKind::ClamAv, 1) => ScanResult::Infected {
                    detail: combined
                        .trim()
                        .lines()
                        .last()
                        .unwrap_or("Threat detected")
                        .to_string(),
                },
                (AntivirusKind::Custom, c) => ScanResult::Infected {
                    detail: format!("Scanner exited with code {c}"),
                },
                (_, c) => ScanResult::Error {
                    detail: format!("Scanner exited with code {c}: {}", combined.trim()),
                },
            }
        }
        Ok(Err(e)) => ScanResult::Error {
            detail: format!("Failed to run scanner: {e}"),
        },
        Err(_) => ScanResult::Error {
            detail: "Antivirus scan timed out after 120 seconds.".into(),
        },
    }
}

fn locate_scanner(cfg: &AntivirusSettings) -> Option<(PathBuf, Vec<String>)> {
    let kind = match cfg.kind {
        AntivirusKind::Auto if cfg!(windows) => AntivirusKind::Defender,
        AntivirusKind::Auto => AntivirusKind::ClamAv,
        k => k,
    };
    match kind {
        AntivirusKind::Defender => find_defender_path().map(|p| {
            (
                p,
                vec![
                    "-Scan".into(),
                    "-ScanType".into(),
                    "3".into(),
                    "-File".into(),
                    "{file}".into(),
                    "-DisableRemediation".into(),
                ],
            )
        }),
        AntivirusKind::ClamAv => find_in_path(if cfg!(windows) {
            "clamscan.exe"
        } else {
            "clamscan"
        })
        .map(|p| (p, vec!["--no-summary".into(), "{file}".into()])),
        AntivirusKind::Custom => {
            let trimmed = cfg.command.trim();
            if trimmed.is_empty() {
                return None;
            }
            let args = crate::ytdlp::split_shell_args(&cfg.args);
            Some((PathBuf::from(trimmed), args))
        }
        AntivirusKind::Auto => None,
    }
}

fn find_defender_path() -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let platform = Path::new(r"C:\ProgramData\Microsoft\Windows Defender\Platform");
    let newest = std::fs::read_dir(platform)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join("MpCmdRun.exe"))
        .filter(|p| p.exists())
        .max();
    newest.or_else(|| {
        let classic = PathBuf::from(r"C:\Program Files\Windows Defender\MpCmdRun.exe");
        classic.exists().then_some(classic)
    })
}

fn find_in_path(exe: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|dir| dir.join(exe))
            .find(|p| p.is_file())
    })
}
