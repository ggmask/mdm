use mdm_models::ManagedEngineKind;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageFormat {
    Executable,
    ZipArchive,
}

#[derive(Debug, Clone, Copy)]
pub struct ComponentSpec {
    pub kind: ManagedEngineKind,
    pub id: &'static str,
    pub display_name: &'static str,
    pub primary_binary: &'static str,
    pub secondary_binaries: &'static [&'static str],
    pub version_arg: &'static str,
    pub github_repo: &'static str,
    pub license: &'static str,
    pub upstream_url: &'static str,
    pub required_by: &'static [&'static str],
    pub package_format: PackageFormat,
}

pub const YTDLP_SPEC: ComponentSpec = ComponentSpec {
    kind: ManagedEngineKind::YtDlp,
    id: "yt-dlp",
    display_name: "yt-dlp",
    primary_binary: "yt-dlp.exe",
    secondary_binaries: &[],
    version_arg: "--version",
    github_repo: "yt-dlp/yt-dlp",
    license: "The Unlicense",
    upstream_url: "https://github.com/yt-dlp/yt-dlp",
    required_by: &["Website Video & Audio Downloads"],
    package_format: PackageFormat::Executable,
};

pub const FFMPEG_SPEC: ComponentSpec = ComponentSpec {
    kind: ManagedEngineKind::Ffmpeg,
    id: "ffmpeg",
    display_name: "FFmpeg & FFprobe",
    primary_binary: "ffmpeg.exe",
    secondary_binaries: &["ffprobe.exe"],
    version_arg: "-version",
    github_repo: "GyanD/codexffmpeg",
    license: "GPLv3",
    upstream_url: "https://github.com/GyanD/codexffmpeg",
    required_by: &[
        "HD Video Merging",
        "Audio Extraction",
        "Metadata & Subtitles",
    ],
    package_format: PackageFormat::ZipArchive,
};

pub const ARIA2_SPEC: ComponentSpec = ComponentSpec {
    kind: ManagedEngineKind::Aria2,
    id: "aria2",
    display_name: "aria2",
    primary_binary: "aria2c.exe",
    secondary_binaries: &[],
    version_arg: "--version",
    github_repo: "aria2/aria2",
    license: "GPLv2+",
    upstream_url: "https://github.com/aria2/aria2",
    required_by: &["Torrent & Magnet Downloads"],
    package_format: PackageFormat::ZipArchive,
};

pub const DENO_SPEC: ComponentSpec = ComponentSpec {
    kind: ManagedEngineKind::Deno,
    id: "deno",
    display_name: "Deno",
    primary_binary: "deno.exe",
    secondary_binaries: &[],
    version_arg: "--version",
    github_repo: "denoland/deno",
    license: "MIT",
    upstream_url: "https://github.com/denoland/deno",
    required_by: &["YouTube JS Challenge Solver (yt-dlp)"],
    package_format: PackageFormat::ZipArchive,
};

const ALL_SPECS: &[ComponentSpec] = &[YTDLP_SPEC, FFMPEG_SPEC, ARIA2_SPEC, DENO_SPEC];

pub fn all_component_specs() -> &'static [ComponentSpec] {
    ALL_SPECS
}

pub fn spec_for(kind: ManagedEngineKind) -> &'static ComponentSpec {
    match kind {
        ManagedEngineKind::YtDlp => &YTDLP_SPEC,
        ManagedEngineKind::Ffmpeg => &FFMPEG_SPEC,
        ManagedEngineKind::Aria2 => &ARIA2_SPEC,
        ManagedEngineKind::Deno => &DENO_SPEC,
    }
}

/// Pinned SHA-256 digests for official upstream releases that do not ship a
/// companion `.sha256` file in their GitHub Release assets.
pub fn trusted_pinned_sha256(kind: ManagedEngineKind, asset_name: &str) -> Option<&'static str> {
    match (kind, asset_name) {
        (ManagedEngineKind::Aria2, "aria2-1.37.0-win-64bit-build1.zip") => {
            Some("67d015301eef0b612191212d564c5bb0a14b5b9c4796b76454276a4d28d9b288")
        }
        _ => None,
    }
}

#[derive(Debug, Clone)]
pub struct SelectedReleaseAsset {
    pub tag_version: String,
    pub asset_name: String,
    pub download_url: String,
    pub checksum_url: Option<String>,
    pub inline_sha256: Option<String>,
}

pub fn clean_release_tag(tag: &str) -> String {
    tag.trim()
        .trim_start_matches("release-")
        .trim_start_matches('v')
        .to_string()
}

/// Selects the appropriate Windows binary/archive asset and mandatory checksum source
/// from a GitHub `/releases/latest` JSON payload for the current target architecture.
pub fn select_release_asset(
    kind: ManagedEngineKind,
    release_json: &Value,
) -> anyhow::Result<SelectedReleaseAsset> {
    select_release_asset_for_arch(kind, release_json, cfg!(target_arch = "aarch64"))
}

/// Selects the appropriate Windows binary/archive asset and mandatory checksum source
/// from a GitHub `/releases/latest` JSON payload with explicit ARM64 preference.
///
/// On Windows ARM64, prefers native ARM64 builds for `yt-dlp` (`yt-dlp_arm64.exe`) and
/// `Deno` (`deno-aarch64-pc-windows-msvc.zip`), and falls back to x64 builds (which run
/// under Windows 11 x64 emulation) for `FFmpeg` (`GyanD/codexffmpeg`) and `aria2`, whose
/// upstream repositories do not publish Windows ARM64 releases.
pub fn select_release_asset_for_arch(
    kind: ManagedEngineKind,
    release_json: &Value,
    prefer_arm64: bool,
) -> anyhow::Result<SelectedReleaseAsset> {
    let raw_tag = release_json
        .get("tag_name")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow::anyhow!("Release JSON missing tag_name"))?;
    let tag_version = clean_release_tag(raw_tag);

    let assets = release_json
        .get("assets")
        .and_then(|a| a.as_array())
        .ok_or_else(|| anyhow::anyhow!("Release JSON missing assets array"))?;

    let asset = assets
        .iter()
        .filter_map(|a| {
            let name = a.get("name").and_then(|n| n.as_str())?;
            let score = score_component_asset(kind, name, prefer_arm64);
            (score > 0).then_some((score, a))
        })
        .max_by_key(|(score, _)| *score)
        .map(|(_, a)| a)
        .ok_or_else(|| {
            let arch = if prefer_arm64 { "ARM64/x64" } else { "x64" };
            anyhow::anyhow!(
                "No compatible Windows {arch} release asset found for {}",
                spec_for(kind).display_name
            )
        })?;

    let asset_name = asset
        .get("name")
        .and_then(|n| n.as_str())
        .ok_or_else(|| anyhow::anyhow!("Asset missing name"))?
        .to_string();

    let download_url = asset
        .get("browser_download_url")
        .and_then(|u| u.as_str())
        .ok_or_else(|| anyhow::anyhow!("Asset missing browser_download_url"))?
        .to_string();

    // Check GitHub REST API `digest` field (`sha256:<hex>`), companion `.sha256` / `SHA2-256SUMS`
    // asset, and finally MDM's pinned table for fixed legacy releases.
    let api_digest = asset
        .get("digest")
        .and_then(|d| d.as_str())
        .and_then(|d| d.strip_prefix("sha256:"))
        .map(|s| s.trim().to_string())
        .filter(|s| s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit()));

    let checksum_url = find_checksum_asset_url(kind, &asset_name, assets);
    let inline_sha256 =
        api_digest.or_else(|| trusted_pinned_sha256(kind, &asset_name).map(str::to_string));

    Ok(SelectedReleaseAsset {
        tag_version,
        asset_name,
        download_url,
        checksum_url,
        inline_sha256,
    })
}

fn score_component_asset(kind: ManagedEngineKind, name: &str, prefer_arm64: bool) -> u8 {
    let lower = name.to_ascii_lowercase();
    match kind {
        ManagedEngineKind::YtDlp => {
            if prefer_arm64 && name == "yt-dlp_arm64.exe" {
                2
            } else if name == "yt-dlp.exe" {
                1
            } else {
                0
            }
        }
        ManagedEngineKind::Ffmpeg => {
            let matches_essentials = lower.starts_with("ffmpeg-")
                && lower.ends_with("-essentials_build.zip")
                && !lower.contains("linux")
                && !lower.contains("macos");
            if !matches_essentials {
                0
            } else if lower.contains("arm64") {
                if prefer_arm64 { 2 } else { 0 }
            } else {
                1
            }
        }
        ManagedEngineKind::Aria2 => {
            if lower.starts_with("aria2-") && lower.contains("win-64bit") && lower.ends_with(".zip")
            {
                1
            } else {
                0
            }
        }
        ManagedEngineKind::Deno => {
            if prefer_arm64 && lower == "deno-aarch64-pc-windows-msvc.zip" {
                2
            } else if lower == "deno-x86_64-pc-windows-msvc.zip" {
                1
            } else {
                0
            }
        }
    }
}

fn find_checksum_asset_url(
    kind: ManagedEngineKind,
    asset_name: &str,
    assets: &[Value],
) -> Option<String> {
    let exact_sha = format!("{asset_name}.sha256");
    let exact_sha_sum = format!("{asset_name}.sha256sum");
    for a in assets {
        let Some(name) = a.get("name").and_then(|n| n.as_str()) else {
            continue;
        };
        let is_match = match kind {
            ManagedEngineKind::YtDlp => name == "SHA2-256SUMS" || name == exact_sha,
            ManagedEngineKind::Ffmpeg | ManagedEngineKind::Aria2 => {
                name.eq_ignore_ascii_case(&exact_sha)
                    || name.eq_ignore_ascii_case("SHA2-256SUMS")
                    || name.eq_ignore_ascii_case("sha256sums.txt")
            }
            ManagedEngineKind::Deno => {
                name.eq_ignore_ascii_case(&exact_sha_sum) || name.eq_ignore_ascii_case(&exact_sha)
            }
        };
        if is_match && let Some(u) = a.get("browser_download_url").and_then(|v| v.as_str()) {
            return Some(u.to_string());
        }
    }
    None
}
