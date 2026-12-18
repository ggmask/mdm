pub mod registry;
pub mod storage;
pub mod verify;

use std::path::Path;

use anyhow::Result;
use mdm_models::{EngineBinaryInfo, EngineSettings, ManagedEngineKind};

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
    let mut out = Vec::with_capacity(all_component_specs().len());
    for spec in all_component_specs() {
        let override_path = match spec.kind {
            ManagedEngineKind::YtDlp => settings.ytdlp_path.as_deref(),
            ManagedEngineKind::Ffmpeg => settings.ffmpeg_path.as_deref(),
            ManagedEngineKind::Aria2 => settings.aria2_path.as_deref(),
            ManagedEngineKind::Deno => settings.deno_path.as_deref(),
        };
        out.push(check_component_health(spec, override_path, managed_engines_dir).await);
    }
    out
}

pub async fn install_or_update_component(
    kind: ManagedEngineKind,
    managed_engines_dir: &Path,
    progress: Option<ProgressCallback>,
) -> Result<EngineBinaryInfo> {
    install_or_update_component_with_base(
        spec_for(kind),
        managed_engines_dir,
        None,
        false,
        progress,
    )
    .await
}

pub async fn repair_component(
    kind: ManagedEngineKind,
    managed_engines_dir: &Path,
    progress: Option<ProgressCallback>,
) -> Result<EngineBinaryInfo> {
    repair_component_with_base(spec_for(kind), managed_engines_dir, None, false, progress).await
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
