use std::path::{Path, PathBuf};

use anyhow::Result;
use mdm_models::{EngineBinaryInfo, EngineSettings, ManagedEngineKind};

use crate::components;

/// Discovers installed `yt-dlp`, `ffmpeg`/`ffprobe`, and `aria2c` executables across
/// configured paths, MDM's versioned `components/` store, legacy `engines/` directory,
/// `PATH`, and WinGet packages, then runs health checks.
pub async fn check_all_engines(
    settings: &EngineSettings,
    managed_engines_dir: &Path,
) -> Vec<EngineBinaryInfo> {
    components::check_all_components(settings, managed_engines_dir).await
}

pub async fn check_one_engine(
    kind: ManagedEngineKind,
    configured: Option<&Path>,
    managed_engines_dir: &Path,
) -> EngineBinaryInfo {
    components::check_component_health(components::spec_for(kind), configured, managed_engines_dir)
        .await
}

/// Checks GitHub official releases for latest version tags for yt-dlp / ffmpeg / aria2.
pub async fn check_latest_releases(infos: &mut [EngineBinaryInfo]) -> Result<()> {
    components::check_latest_releases_with_base(infos, None, false).await
}

/// Downloads and verifies `yt-dlp.exe` into MDM's versioned component store with mandatory SHA-256.
pub async fn install_or_update_ytdlp(managed_engines_dir: &Path) -> Result<PathBuf> {
    let info = components::install_or_update_component(
        ManagedEngineKind::YtDlp,
        managed_engines_dir,
        None,
    )
    .await?;
    info.path
        .ok_or_else(|| anyhow::anyhow!("yt-dlp installed but binary path was not resolved"))
}

/// Rolls back a managed component to its previous verified version.
pub async fn rollback_engine(
    kind: ManagedEngineKind,
    managed_engines_dir: &Path,
) -> Result<PathBuf> {
    let info = components::rollback_managed_component(kind, managed_engines_dir).await?;
    info.path
        .ok_or_else(|| anyhow::anyhow!("Rollback succeeded but binary path was not resolved"))
}
