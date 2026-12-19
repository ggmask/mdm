pub mod registry;
pub mod storage;
pub mod verify;

use std::path::Path;

use anyhow::Result;
use mdm_models::{EngineBinaryInfo, EngineSettings, ManagedEngineKind};
use tokio_util::sync::CancellationToken;

pub use registry::{ComponentSpec, all_component_specs, spec_for};
pub use storage::{
    ComponentManifest, ProgressCallback, ResolvedComponent, check_component_health,
    check_latest_releases_with_base, components_root_dir, install_or_update_component_with_base,
    load_manifest, repair_component_with_base, resolve_component, rollback_component,
    uninstall_component,
};

pub async fn check_all_components(
    settings: &EngineSettings,
    managed_engines_dir: &Path,
) -> Vec<EngineBinaryInfo> {
    let futures = all_component_specs().iter().map(|spec| {
        let override_path = match spec.kind {
            ManagedEngineKind::YtDlp => settings.ytdlp_path.as_deref(),
            ManagedEngineKind::Ffmpeg => settings.ffmpeg_path.as_deref(),
            ManagedEngineKind::Aria2 => settings.aria2_path.as_deref(),
            ManagedEngineKind::Deno => settings.deno_path.as_deref(),
        };
        check_component_health(spec, override_path, managed_engines_dir)
    });
    futures_util::future::join_all(futures).await
}

pub async fn install_or_update_component(
    kind: ManagedEngineKind,
    managed_engines_dir: &Path,
    progress: Option<ProgressCallback>,
    cancel_token: Option<CancellationToken>,
) -> Result<EngineBinaryInfo> {
    install_or_update_component_with_base(
        spec_for(kind),
        managed_engines_dir,
        None,
        false,
        progress,
        cancel_token,
    )
    .await
}

pub async fn repair_component(
    kind: ManagedEngineKind,
    managed_engines_dir: &Path,
    progress: Option<ProgressCallback>,
    cancel_token: Option<CancellationToken>,
) -> Result<EngineBinaryInfo> {
    repair_component_with_base(
        spec_for(kind),
        managed_engines_dir,
        None,
        false,
        progress,
        cancel_token,
    )
    .await
}

pub async fn rollback_managed_component(
    kind: ManagedEngineKind,
    managed_engines_dir: &Path,
) -> Result<EngineBinaryInfo> {
    rollback_component(spec_for(kind), managed_engines_dir).await
}

pub async fn uninstall_managed_component(
    kind: ManagedEngineKind,
    managed_engines_dir: &Path,
) -> Result<()> {
    uninstall_component(spec_for(kind), managed_engines_dir).await
}
