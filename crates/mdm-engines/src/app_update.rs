use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

use crate::components::storage::build_component_client;
use crate::components::verify::{
    normalize_sha256, validate_component_url, verify_pe_header_windows,
};

pub const REPO_SLUG: &str = "ggmask/mdm";
pub const REPO_URL: &str = "https://github.com/ggmask/mdm";
pub const RELEASES_URL: &str = "https://github.com/ggmask/mdm/releases";
pub const ISSUES_URL: &str = "https://github.com/ggmask/mdm/issues";
pub const BUY_ME_A_COFFEE_URL: &str = "https://buymeacoffee.com/ggmask";

const LATEST_RELEASE_API: &str = "https://api.github.com/repos/ggmask/mdm/releases/latest";

/// Metadata describing a downloadable Windows release asset from GitHub Releases.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppUpdateAsset {
    pub name: String,
    pub download_url: String,
    pub size_bytes: u64,
    pub sha256: Option<String>,
}

/// Result of checking GitHub Releases for a newer version of Mask Download Manager.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppUpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub tag_name: String,
    pub release_url: String,
    pub release_notes: String,
    pub published_at: Option<String>,
    pub update_available: bool,
    pub installer_asset: Option<AppUpdateAsset>,
    pub portable_asset: Option<AppUpdateAsset>,
}

/// Lightweight cloneable cancellation handle re-exported to `mdm-ui` without pulling in `tokio-util`.
#[derive(Debug, Clone, Default)]
pub struct AppUpdateCancelHandle {
    token: CancellationToken,
}

impl AppUpdateCancelHandle {
    pub fn new() -> Self {
        Self {
            token: CancellationToken::new(),
        }
    }

    pub fn cancel(&self) {
        self.token.cancel();
    }

    pub fn is_cancelled(&self) -> bool {
        self.token.is_cancelled()
    }
}

/// Parses a semantic version string (with optional leading `v`) into `(major, minor, patch)`.
fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let clean = raw.trim().trim_start_matches(['v', 'V']);
    let core = clean.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch))
}

/// Returns `true` when `latest` represents a strictly newer version than `current`.
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_semver(current), parse_semver(latest)) {
        (Some(cur), Some(lat)) => lat > cur,
        _ => {
            let cur = current.trim().trim_start_matches(['v', 'V']);
            let lat = latest.trim().trim_start_matches(['v', 'V']);
            !lat.is_empty() && lat != cur
        }
    }
}

/// Returns `(is_x64, is_arm64)` based on common release asset filename suffixes.
fn asset_arch_tags(lower: &str) -> (bool, bool) {
    let is_arm64 = lower.contains("-arm64")
        || lower.contains("_arm64")
        || lower.contains("-aarch64")
        || lower.contains("_aarch64");
    let is_x64 = lower.contains("-x64")
        || lower.contains("_x64")
        || lower.contains("-x86_64")
        || lower.contains("_x86_64")
        || lower.contains("-amd64")
        || lower.contains("_amd64");
    (is_x64, is_arm64)
}

/// Parses a GitHub Releases `/latest` JSON payload into [`AppUpdateInfo`] for the current architecture.
pub fn parse_app_release_json(
    current_version: &str,
    release_json: &serde_json::Value,
) -> Result<AppUpdateInfo> {
    parse_app_release_json_for_arch(current_version, release_json, cfg!(target_arch = "aarch64"))
}

/// Parses a GitHub Releases `/latest` JSON payload into [`AppUpdateInfo`] for an explicit target architecture.
pub fn parse_app_release_json_for_arch(
    current_version: &str,
    release_json: &serde_json::Value,
    prefer_arm64: bool,
) -> Result<AppUpdateInfo> {
    let tag_name = release_json
        .get("tag_name")
        .and_then(|v| v.as_str())
        .context("GitHub release JSON missing tag_name")?
        .trim()
        .to_string();
    let latest_version = tag_name.trim_start_matches(['v', 'V']).to_string();
    let release_url = release_json
        .get("html_url")
        .and_then(|v| v.as_str())
        .filter(|u| !u.trim().is_empty())
        .unwrap_or(RELEASES_URL)
        .to_string();
    let release_notes = release_json
        .get("body")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let published_at = release_json
        .get("published_at")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    let mut best_installer: Option<(u8, AppUpdateAsset)> = None;
    let mut best_portable: Option<(u8, AppUpdateAsset)> = None;

    if let Some(assets) = release_json.get("assets").and_then(|a| a.as_array()) {
        for item in assets {
            let Some(name) = item.get("name").and_then(|v| v.as_str()) else {
                continue;
            };
            let Some(download_url) = item.get("browser_download_url").and_then(|v| v.as_str())
            else {
                continue;
            };
            let size_bytes = item.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
            let sha256 = item
                .get("digest")
                .and_then(|v| v.as_str())
                .and_then(normalize_sha256);

            let lower = name.to_ascii_lowercase();
            if !lower.ends_with(".exe") {
                continue;
            }
            let (is_x64, is_arm64) = asset_arch_tags(&lower);
            let asset = AppUpdateAsset {
                name: name.to_string(),
                download_url: download_url.to_string(),
                size_bytes,
                sha256,
            };

            if lower.starts_with("setup-")
                || lower.starts_with("mdm-installer-")
                || lower.contains("setup")
            {
                let score = if prefer_arm64 {
                    if !is_arm64 {
                        0
                    } else if lower.starts_with("setup-arm64-") {
                        4
                    } else if lower.starts_with("mdm-installer-") {
                        3
                    } else if lower.starts_with("setup-") {
                        2
                    } else {
                        1
                    }
                } else if is_arm64 {
                    0
                } else if lower.starts_with("setup-x64-") {
                    4
                } else if lower.starts_with("mdm-installer-") && is_x64 {
                    3
                } else if lower.starts_with("mdm-installer-") {
                    2
                } else {
                    1
                };
                if score > best_installer.as_ref().map_or(0, |(s, _)| *s) {
                    best_installer = Some((score, asset));
                }
            } else if lower.starts_with("portable-")
                || lower.starts_with("mdm-portable-")
                || lower == "mdm.exe"
            {
                let score = if prefer_arm64 {
                    if !is_arm64 {
                        0
                    } else if lower.starts_with("portable-arm64-") {
                        4
                    } else if lower.starts_with("mdm-portable-") {
                        3
                    } else if lower.starts_with("portable-") {
                        2
                    } else {
                        0
                    }
                } else if is_arm64 {
                    0
                } else if lower.starts_with("portable-x64-") {
                    4
                } else if lower.starts_with("mdm-portable-") && is_x64 {
                    3
                } else if lower.starts_with("mdm-portable-") {
                    2
                } else {
                    1
                };
                if score > best_portable.as_ref().map_or(0, |(s, _)| *s) {
                    best_portable = Some((score, asset));
                }
            }
        }
    }

    let installer_asset = best_installer.map(|(_, a)| a);
    let portable_asset = best_portable.map(|(_, a)| a);
    let update_available = is_newer_version(current_version, &latest_version);

    Ok(AppUpdateInfo {
        current_version: current_version.trim_start_matches(['v', 'V']).to_string(),
        latest_version,
        tag_name,
        release_url,
        release_notes,
        published_at,
        update_available,
        installer_asset,
        portable_asset,
    })
}

/// Checks GitHub Releases for the latest version of Mask Download Manager.
/// Reuses the NAT64/TLS 1.2 hardened GitHub client with `SafeDnsResolver`.
pub async fn check_for_app_update(current_version: &str) -> Result<AppUpdateInfo> {
    let client = build_component_client(false, Some(Duration::from_secs(20)), 20)?;
    let resp = client
        .get(LATEST_RELEASE_API)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .context("Failed to reach GitHub Releases API")?
        .error_for_status()
        .context("GitHub Releases API returned an error status")?;
    let json: serde_json::Value = resp
        .json()
        .await
        .context("Failed to parse GitHub release metadata")?;
    parse_app_release_json(current_version, &json)
}

/// Downloads a verified release executable (`setup-<arch>-v*.exe` or `portable-<arch>-v*.exe`,
/// plus legacy `mdm-installer-v*.exe` / `mdm-portable-v*.exe`) into `dest_dir`, verifying
/// optional GitHub SHA-256 digest and PE executable headers.
pub async fn download_app_update_asset(
    asset: &AppUpdateAsset,
    dest_dir: &Path,
    cancel: AppUpdateCancelHandle,
    progress: impl Fn(f32, u64, u64) + Send + Sync,
) -> Result<PathBuf> {
    if cancel.is_cancelled() {
        anyhow::bail!("Update download cancelled by user");
    }
    validate_component_url(&asset.download_url, false)?;
    tokio::fs::create_dir_all(dest_dir).await?;

    let safe_name = Path::new(&asset.name)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty() && n.to_ascii_lowercase().ends_with(".exe"))
        .context("Invalid release asset filename")?;
    let final_path = dest_dir.join(safe_name);
    let part_path = dest_dir.join(format!("{safe_name}.part"));

    let client = build_component_client(false, None, 45)?;
    let resp = tokio::select! {
        _ = cancel.token.cancelled() => anyhow::bail!("Update download cancelled by user"),
        r = client.get(&asset.download_url).send() => r.context("Failed to start update download")?.error_for_status()?,
    };

    let total_len = resp.content_length().unwrap_or(asset.size_bytes);
    let mut stream = resp.bytes_stream();
    let raw_file = tokio::fs::File::create(&part_path).await?;
    let mut file = tokio::io::BufWriter::with_capacity(256 * 1024, raw_file);
    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;
    let mut last_cb = Instant::now() - Duration::from_secs(1);

    let stream_res: Result<()> = async {
        loop {
            let next = tokio::select! {
                _ = cancel.token.cancelled() => anyhow::bail!("Update download cancelled by user"),
                chunk = stream.next() => chunk,
            };
            let Some(chunk_res) = next else {
                break;
            };
            let chunk = chunk_res?;
            file.write_all(&chunk).await?;
            hasher.update(&chunk);
            downloaded += chunk.len() as u64;

            if last_cb.elapsed() >= Duration::from_millis(120) {
                last_cb = Instant::now();
                let frac = if total_len > 0 {
                    (downloaded as f32 / total_len as f32).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                progress(frac, downloaded, total_len);
            }
        }
        file.flush().await?;
        Ok(())
    }
    .await;
    drop(file);

    if let Err(err) = stream_res {
        let _ = tokio::fs::remove_file(&part_path).await;
        return Err(err);
    }

    if let Some(ref expected) = asset.sha256 {
        let actual = hex::encode(hasher.finalize());
        if !actual.eq_ignore_ascii_case(expected) {
            let _ = tokio::fs::remove_file(&part_path).await;
            anyhow::bail!(
                "SHA-256 verification failed for {safe_name}: expected {expected}, got {actual}"
            );
        }
    }

    let allow_x86_stub = {
        let lower = safe_name.to_ascii_lowercase();
        lower.contains("installer") || lower.contains("setup")
    };
    let check_path = part_path.clone();
    if let Err(err) =
        tokio::task::spawn_blocking(move || verify_pe_header_windows(&check_path, allow_x86_stub))
            .await
            .context("PE verification task panicked")?
    {
        let _ = tokio::fs::remove_file(&part_path).await;
        return Err(err);
    }

    if final_path.exists() {
        let _ = tokio::fs::remove_file(&final_path).await;
    }
    tokio::fs::rename(&part_path, &final_path).await?;
    progress(1.0, downloaded, total_len.max(downloaded));
    Ok(final_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_handles_prefixes_and_bumps() {
        assert!(is_newer_version("1.0.0", "1.0.1"));
        assert!(is_newer_version("v1.0.1", "v1.1.0"));
        assert!(is_newer_version("1.2.3", "2.0.0"));
        assert!(!is_newer_version("1.0.1", "1.0.1"));
        assert!(!is_newer_version("v1.0.2", "1.0.1"));
    }

    #[test]
    fn release_json_prefers_standardized_asset_names_and_parses_digest() {
        let sha = "a".repeat(64);
        let json = serde_json::json!({
            "tag_name": "v1.2.0",
            "html_url": "https://github.com/ggmask/mdm/releases/tag/v1.2.0",
            "body": "Bug fixes and improvements.",
            "published_at": "2026-12-20T10:00:00Z",
            "assets": [
                {
                    "name": "MaskDownloadManager-Setup-1.2.0.exe",
                    "browser_download_url": "https://github.com/ggmask/mdm/releases/download/v1.2.0/MaskDownloadManager-Setup-1.2.0.exe",
                    "size": 100
                },
                {
                    "name": "mdm-installer-v1.2.0.exe",
                    "browser_download_url": "https://github.com/ggmask/mdm/releases/download/v1.2.0/mdm-installer-v1.2.0.exe",
                    "size": 200,
                    "digest": format!("sha256:{sha}")
                },
                {
                    "name": "mdm-portable-v1.2.0.exe",
                    "browser_download_url": "https://github.com/ggmask/mdm/releases/download/v1.2.0/mdm-portable-v1.2.0.exe",
                    "size": 300
                }
            ]
        });

        let info = parse_app_release_json_for_arch("1.0.1", &json, false).expect("parse release");
        assert!(info.update_available);
        assert_eq!(info.latest_version, "1.2.0");
        let inst = info.installer_asset.expect("installer asset");
        assert_eq!(inst.name, "mdm-installer-v1.2.0.exe");
        assert_eq!(inst.sha256.as_deref(), Some(sha.as_str()));
        let port = info.portable_asset.expect("portable asset");
        assert_eq!(port.name, "mdm-portable-v1.2.0.exe");
        assert!(port.sha256.is_none());
    }

    #[test]
    fn release_json_selects_matching_architecture_assets() {
        let json = serde_json::json!({
            "tag_name": "v1.3.0",
            "html_url": "https://github.com/ggmask/mdm/releases/tag/v1.3.0",
            "assets": [
                {
                    "name": "setup-arm64-v1.3.0.exe",
                    "browser_download_url": "https://github.com/ggmask/mdm/releases/download/v1.3.0/setup-arm64-v1.3.0.exe",
                    "size": 101
                },
                {
                    "name": "setup-x64-v1.3.0.exe",
                    "browser_download_url": "https://github.com/ggmask/mdm/releases/download/v1.3.0/setup-x64-v1.3.0.exe",
                    "size": 102
                },
                {
                    "name": "portable-arm64-v1.3.0.exe",
                    "browser_download_url": "https://github.com/ggmask/mdm/releases/download/v1.3.0/portable-arm64-v1.3.0.exe",
                    "size": 201
                },
                {
                    "name": "portable-x64-v1.3.0.exe",
                    "browser_download_url": "https://github.com/ggmask/mdm/releases/download/v1.3.0/portable-x64-v1.3.0.exe",
                    "size": 202
                }
            ]
        });

        let x64 = parse_app_release_json_for_arch("1.2.1", &json, false).expect("parse x64");
        assert_eq!(
            x64.installer_asset.as_ref().map(|a| a.name.as_str()),
            Some("setup-x64-v1.3.0.exe")
        );
        assert_eq!(
            x64.portable_asset.as_ref().map(|a| a.name.as_str()),
            Some("portable-x64-v1.3.0.exe")
        );

        let arm64 = parse_app_release_json_for_arch("1.2.1", &json, true).expect("parse arm64");
        assert_eq!(
            arm64.installer_asset.as_ref().map(|a| a.name.as_str()),
            Some("setup-arm64-v1.3.0.exe")
        );
        assert_eq!(
            arm64.portable_asset.as_ref().map(|a| a.name.as_str()),
            Some("portable-arm64-v1.3.0.exe")
        );

        // New naming scheme takes precedence over legacy names when both exist.
        let mixed = serde_json::json!({
            "tag_name": "v1.3.0",
            "assets": [
                {
                    "name": "mdm-installer-v1.3.0-x64.exe",
                    "browser_download_url": "https://github.com/ggmask/mdm/releases/download/v1.3.0/mdm-installer-v1.3.0-x64.exe",
                    "size": 100
                },
                {
                    "name": "setup-x64-v1.3.0.exe",
                    "browser_download_url": "https://github.com/ggmask/mdm/releases/download/v1.3.0/setup-x64-v1.3.0.exe",
                    "size": 102
                },
                {
                    "name": "mdm-portable-v1.3.0-x64.exe",
                    "browser_download_url": "https://github.com/ggmask/mdm/releases/download/v1.3.0/mdm-portable-v1.3.0-x64.exe",
                    "size": 200
                },
                {
                    "name": "portable-x64-v1.3.0.exe",
                    "browser_download_url": "https://github.com/ggmask/mdm/releases/download/v1.3.0/portable-x64-v1.3.0.exe",
                    "size": 202
                }
            ]
        });
        let mixed_x64 = parse_app_release_json_for_arch("1.2.1", &mixed, false).expect("mixed");
        assert_eq!(
            mixed_x64.installer_asset.as_ref().map(|a| a.name.as_str()),
            Some("setup-x64-v1.3.0.exe")
        );
        assert_eq!(
            mixed_x64.portable_asset.as_ref().map(|a| a.name.as_str()),
            Some("portable-x64-v1.3.0.exe")
        );

        // Legacy x64-only release should not offer x64 binaries to native ARM64 builds.
        let legacy = serde_json::json!({
            "tag_name": "v1.2.1",
            "assets": [
                {
                    "name": "mdm-installer-v1.2.1.exe",
                    "browser_download_url": "https://github.com/ggmask/mdm/releases/download/v1.2.1/mdm-installer-v1.2.1.exe",
                    "size": 100
                }
            ]
        });
        let arm_legacy = parse_app_release_json_for_arch("1.0.0", &legacy, true).expect("legacy");
        assert!(arm_legacy.installer_asset.is_none());
        assert!(arm_legacy.portable_asset.is_none());
    }

    #[test]
    fn pe_header_verification_handles_x86_x64_and_arm64() {
        use crate::components::verify::verify_pe_header_for_arch;

        let dir = std::env::temp_dir().join(format!("mdm-pe-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let make_pe = |machine: u16| {
            let mut bytes = vec![0_u8; 128];
            bytes[0..2].copy_from_slice(b"MZ");
            bytes[60..64].copy_from_slice(&64_u32.to_le_bytes());
            bytes[64..68].copy_from_slice(b"PE\0\0");
            bytes[68..70].copy_from_slice(&machine.to_le_bytes());
            bytes
        };

        let x86_path = dir.join("setup-x64-v1.2.0.exe");
        std::fs::write(&x86_path, make_pe(0x014c)).unwrap();
        assert!(verify_pe_header_for_arch(&x86_path, false, false).is_err());
        assert!(verify_pe_header_for_arch(&x86_path, true, false).is_ok());
        assert!(verify_pe_header_for_arch(&x86_path, false, true).is_err());
        assert!(verify_pe_header_for_arch(&x86_path, true, true).is_ok());

        let x64_path = dir.join("portable-x64-v1.2.0.exe");
        std::fs::write(&x64_path, make_pe(0x8664)).unwrap();
        assert!(verify_pe_header_for_arch(&x64_path, false, false).is_ok());
        assert!(verify_pe_header_for_arch(&x64_path, true, false).is_ok());
        assert!(verify_pe_header_for_arch(&x64_path, false, true).is_ok());

        let arm_path = dir.join("portable-arm64-v1.3.0.exe");
        std::fs::write(&arm_path, make_pe(0xaa64)).unwrap();
        assert!(verify_pe_header_for_arch(&arm_path, true, false).is_err());
        assert!(verify_pe_header_for_arch(&arm_path, false, true).is_ok());
        assert!(verify_pe_header_for_arch(&arm_path, true, true).is_ok());

        let ia64_path = dir.join("bad.exe");
        std::fs::write(&ia64_path, make_pe(0x0200)).unwrap();
        assert!(verify_pe_header_windows(&ia64_path, true).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
