use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use futures_util::{StreamExt, future::join_all};
use mdm_models::{ComponentInstallSource, ComponentLifecycleState, EngineBinaryInfo};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

/// Awaits `fut`, returning a cancellation error immediately if `cancel_token` fires.
async fn await_cancellable<T>(
    fut: impl std::future::Future<Output = T>,
    cancel_token: Option<&CancellationToken>,
    display_name: &str,
) -> Result<T> {
    match cancel_token {
        Some(token) => tokio::select! {
            _ = token.cancelled() => anyhow::bail!("{display_name} cancelled by user"),
            val = fut => Ok(val),
        },
        None => Ok(fut.await),
    }
}

use super::registry::{
    ComponentSpec, PackageFormat, clean_release_tag, select_release_asset, spec_for,
};
use super::verify::{
    MAX_ARCHIVE_UNCOMPRESSED_BYTES, extract_zip_safely, normalize_sha256, parse_sha256_manifest,
    probe_binary_health, sha256_file, validate_component_url, verify_pe_header, verify_sha256_file,
};

struct TempDirGuard(PathBuf);
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        if self.0.exists() {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

pub(crate) fn build_component_client(
    allow_local_test_http: bool,
    total_timeout: Option<Duration>,
    read_timeout_secs: u64,
) -> Result<Client> {
    let mut b = Client::builder()
        .user_agent("MaskDownloadManager/1.0")
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(read_timeout_secs))
        // Avoid oversized post-quantum TLS 1.3 ClientHello packets being silently dropped
        // by NAT64 IPv6 middleboxes while keeping HTTP/2.0 and full HTTPS verification.
        .max_tls_version(reqwest::tls::Version::TLS_1_2)
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= 8 {
                return attempt.error("Too many redirects");
            }
            if let Err(err) = validate_component_url(attempt.url().as_str(), allow_local_test_http)
            {
                return attempt.error(err.to_string());
            }
            attempt.follow()
        }));
    if let Some(t) = total_timeout {
        b = b.timeout(t);
    }
    if allow_local_test_http {
        b = b.no_proxy();
    } else {
        b = b.dns_resolver(Arc::new(crate::security::SafeDnsResolver));
    }
    b.build().context("Failed to build component HTTP client")
}

pub type ProgressCallback = Arc<dyn Fn(Option<f32>, String) + Send + Sync>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComponentManifest {
    pub id: String,
    pub active_version: String,
    pub previous_version: Option<String>,
    pub sha256: String,
    pub size_bytes: u64,
    pub installed_at: DateTime<Utc>,
    pub binary_rel_paths: BTreeMap<String, String>,
    pub binary_hashes: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct ResolvedComponent {
    pub path: PathBuf,
    pub source: ComponentInstallSource,
    pub manifest: Option<ComponentManifest>,
}

pub fn components_root_dir(managed_engines_dir: &Path) -> PathBuf {
    if managed_engines_dir
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("engines"))
        && let Some(parent) = managed_engines_dir.parent()
    {
        return parent.join("components");
    }
    managed_engines_dir.join("components")
}

pub fn component_dir(managed_engines_dir: &Path, spec: &ComponentSpec) -> PathBuf {
    components_root_dir(managed_engines_dir).join(spec.id)
}

pub fn manifest_path(managed_engines_dir: &Path, spec: &ComponentSpec) -> PathBuf {
    component_dir(managed_engines_dir, spec).join("manifest.json")
}

pub fn load_manifest(
    managed_engines_dir: &Path,
    spec: &ComponentSpec,
) -> Option<ComponentManifest> {
    let p = manifest_path(managed_engines_dir, spec);
    let raw = std::fs::read_to_string(p).ok()?;
    serde_json::from_str(&raw).ok()
}

fn save_manifest_atomic(
    managed_engines_dir: &Path,
    spec: &ComponentSpec,
    manifest: &ComponentManifest,
) -> Result<()> {
    use std::io::Write;
    let dir = component_dir(managed_engines_dir, spec);
    std::fs::create_dir_all(&dir)?;
    let target = dir.join("manifest.json");
    let tmp = dir.join("manifest.json.tmp");
    let json = serde_json::to_string_pretty(manifest)?;
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(json.as_bytes())?;
        f.sync_all()?;
    }
    if let Err(err) = crate::process::atomic_replace_file(&tmp, &target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err.into());
    }
    Ok(())
}

pub fn resolve_component(
    spec: &ComponentSpec,
    configured_override: Option<&Path>,
    managed_engines_dir: &Path,
) -> Option<ResolvedComponent> {
    if let Some(p) = configured_override
        && p.exists()
    {
        let manifest = load_manifest(managed_engines_dir, spec);
        // Recognize if the persisted override points directly to our managed versioned binary.
        if let Some(ref mf) = manifest
            && let Some(rel) = mf.binary_rel_paths.get(spec.primary_binary)
        {
            let managed_bin = component_dir(managed_engines_dir, spec)
                .join("versions")
                .join(&mf.active_version)
                .join(rel);
            if paths_match(p, &managed_bin) {
                return Some(ResolvedComponent {
                    path: managed_bin,
                    source: ComponentInstallSource::MdmManaged,
                    manifest: Some(mf.clone()),
                });
            }
        }
        return Some(ResolvedComponent {
            path: p.to_path_buf(),
            source: ComponentInstallSource::CustomOverride,
            manifest,
        });
    }

    if let Some(mf) = load_manifest(managed_engines_dir, spec)
        && let Some(rel) = mf.binary_rel_paths.get(spec.primary_binary)
    {
        let managed_bin = component_dir(managed_engines_dir, spec)
            .join("versions")
            .join(&mf.active_version)
            .join(rel);
        if managed_bin.exists() {
            return Some(ResolvedComponent {
                path: managed_bin,
                source: ComponentInstallSource::MdmManaged,
                manifest: Some(mf),
            });
        }
    }

    let legacy = managed_engines_dir.join(spec.primary_binary);
    if legacy.exists() {
        return Some(ResolvedComponent {
            path: legacy,
            source: ComponentInstallSource::LegacyManaged,
            manifest: load_manifest(managed_engines_dir, spec),
        });
    }

    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(spec.primary_binary);
            if candidate.exists() {
                return Some(ResolvedComponent {
                    path: candidate,
                    source: ComponentInstallSource::SystemPath,
                    manifest: load_manifest(managed_engines_dir, spec),
                });
            }
        }
    }

    #[cfg(windows)]
    if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
        let links = PathBuf::from(&local_app)
            .join("Microsoft")
            .join("WinGet")
            .join("Links")
            .join(spec.primary_binary);
        if links.exists() {
            return Some(ResolvedComponent {
                path: links,
                source: ComponentInstallSource::WinGet,
                manifest: load_manifest(managed_engines_dir, spec),
            });
        }
        let pkgs = PathBuf::from(&local_app)
            .join("Microsoft")
            .join("WinGet")
            .join("Packages");
        if let Some(found) = find_file_recursive(&pkgs, spec.primary_binary, 4) {
            return Some(ResolvedComponent {
                path: found,
                source: ComponentInstallSource::WinGet,
                manifest: load_manifest(managed_engines_dir, spec),
            });
        }
    }

    None
}

fn paths_match(a: &Path, b: &Path) -> bool {
    a.to_string_lossy()
        .eq_ignore_ascii_case(&b.to_string_lossy())
}

pub async fn check_component_health(
    spec: &ComponentSpec,
    configured_override: Option<&Path>,
    managed_engines_dir: &Path,
) -> EngineBinaryInfo {
    let required_by: Vec<String> = spec.required_by.iter().map(|s| s.to_string()).collect();
    let existing_manifest = load_manifest(managed_engines_dir, spec);

    let Some(resolved) = resolve_component(spec, configured_override, managed_engines_dir) else {
        let (prev_ver, corrupted_manifest) = match existing_manifest {
            Some(ref mf) => (mf.previous_version.clone(), true),
            None => (None, false),
        };
        return EngineBinaryInfo {
            kind: spec.kind,
            installed: false,
            healthy: false,
            path: None,
            version: None,
            latest_version: None,
            update_available: false,
            last_checked: Some(Utc::now()),
            error: Some(if corrupted_manifest {
                format!(
                    "{} managed files are missing; run Repair or Install.",
                    spec.display_name
                )
            } else {
                format!(
                    "{} not found in managed components or PATH.",
                    spec.primary_binary
                )
            }),
            previous_version: prev_ver,
            install_source: ComponentInstallSource::NotFound,
            lifecycle: if corrupted_manifest {
                ComponentLifecycleState::Corrupted
            } else {
                ComponentLifecycleState::NotInstalled
            },
            sha256: None,
            size_bytes: None,
            installed_at: None,
            secondary_binaries_ok: spec.secondary_binaries.is_empty(),
            secondary_status: None,
            license: spec.license.to_string(),
            upstream_url: spec.upstream_url.to_string(),
            required_by,
            active_op: None,
            op_progress: None,
        };
    };

    let mf_ref = resolved.manifest.as_ref();
    let prev_ver = mf_ref.and_then(|m| m.previous_version.clone());
    let mf_sha = mf_ref.map(|m| m.sha256.clone());
    let mf_size = mf_ref.map(|m| m.size_bytes);
    let mf_installed_at = mf_ref.map(|m| m.installed_at);

    let probe_res = probe_binary_health(&resolved.path, spec.version_arg, spec.kind).await;
    let (primary_ok, version, primary_err) = match probe_res {
        Ok(ver) => (true, ver, None),
        Err(e) => (false, None, Some(e.to_string())),
    };

    let (secondary_ok, secondary_status) = check_secondary_binaries(spec, &resolved.path).await;

    let healthy = primary_ok && secondary_ok;
    let combined_err = match (primary_err, &secondary_status, secondary_ok) {
        (Some(e), _, _) => Some(e),
        (None, Some(s), false) => Some(s.clone()),
        _ => None,
    };

    let lifecycle = if !healthy {
        ComponentLifecycleState::Corrupted
    } else if matches!(
        resolved.source,
        ComponentInstallSource::CustomOverride
            | ComponentInstallSource::SystemPath
            | ComponentInstallSource::WinGet
    ) {
        ComponentLifecycleState::ExternalOverride
    } else {
        ComponentLifecycleState::Installed
    };

    let size_bytes = if resolved.source == ComponentInstallSource::MdmManaged {
        mf_size.or_else(|| std::fs::metadata(&resolved.path).ok().map(|m| m.len()))
    } else {
        std::fs::metadata(&resolved.path).ok().map(|m| m.len())
    };
    let sha256 = if resolved.source == ComponentInstallSource::MdmManaged {
        mf_sha
    } else {
        None
    };

    EngineBinaryInfo {
        kind: spec.kind,
        installed: true,
        healthy,
        path: Some(resolved.path),
        version,
        latest_version: None,
        update_available: false,
        last_checked: Some(Utc::now()),
        error: combined_err,
        previous_version: prev_ver,
        install_source: resolved.source,
        lifecycle,
        sha256,
        size_bytes,
        installed_at: mf_installed_at,
        secondary_binaries_ok: secondary_ok,
        secondary_status,
        license: spec.license.to_string(),
        upstream_url: spec.upstream_url.to_string(),
        required_by,
        active_op: None,
        op_progress: None,
    }
}

async fn check_secondary_binaries(
    spec: &ComponentSpec,
    primary_path: &Path,
) -> (bool, Option<String>) {
    if spec.secondary_binaries.is_empty() {
        return (true, None);
    }
    let Some(parent) = primary_path.parent() else {
        return (
            false,
            Some("Cannot resolve component binary directory".to_string()),
        );
    };
    for sec in spec.secondary_binaries {
        let sec_path = parent.join(sec);
        if !sec_path.exists() {
            return (
                false,
                Some(format!("{sec} missing alongside {}", spec.primary_binary)),
            );
        }
        if let Err(e) = probe_binary_health(&sec_path, spec.version_arg, spec.kind).await {
            return (false, Some(format!("{sec} failed health check: {e}")));
        }
    }
    (
        true,
        Some(format!("{} verified", spec.secondary_binaries.join(", "))),
    )
}

pub async fn check_latest_releases_with_base(
    infos: &mut [EngineBinaryInfo],
    api_base_url: Option<&str>,
    allow_local_test_http: bool,
) -> Result<()> {
    let base = api_base_url
        .unwrap_or("https://api.github.com")
        .trim_end_matches('/');
    validate_component_url(base, allow_local_test_http)?;

    let client = build_component_client(allow_local_test_http, Some(Duration::from_secs(15)), 15)?;

    let futs = infos.iter().map(|info| {
        let spec = spec_for(info.kind);
        let url = format!("{base}/repos/{}/releases/latest", spec.github_repo);
        let client = client.clone();
        async move {
            let resp = client.get(&url).send().await?;
            if resp.status() == reqwest::StatusCode::FORBIDDEN
                || resp.status() == reqwest::StatusCode::TOO_MANY_REQUESTS
            {
                anyhow::bail!("GitHub API rate limit reached (HTTP {})", resp.status());
            }
            if !resp.status().is_success() {
                anyhow::bail!("Release check returned HTTP {}", resp.status());
            }
            let val = resp.json::<serde_json::Value>().await?;
            Ok::<_, anyhow::Error>(
                val.get("tag_name")
                    .and_then(|v| v.as_str())
                    .map(clean_release_tag),
            )
        }
    });

    let results = join_all(futs).await;
    let mut first_err: Option<anyhow::Error> = None;
    for (info, res) in infos.iter_mut().zip(results) {
        match res {
            Ok(Some(clean_tag)) => {
                info.update_available = info
                    .version
                    .as_deref()
                    .is_some_and(|cur| !versions_match(cur, &clean_tag));
                info.latest_version = Some(clean_tag);
                if info.update_available && info.healthy {
                    info.lifecycle = ComponentLifecycleState::Outdated;
                }
            }
            Ok(None) => {}
            Err(e) => {
                tracing::warn!(component = %info.kind.as_str(), error = %format!("{e:#}"), "release check failed");
                if first_err.is_none() {
                    first_err = Some(e);
                }
            }
        }
    }
    if infos.iter().all(|i| i.latest_version.is_none())
        && let Some(err) = first_err
    {
        return Err(err);
    }
    Ok(())
}

fn versions_match(installed: &str, latest_tag: &str) -> bool {
    let a = installed.trim().trim_start_matches('v');
    let b = latest_tag.trim().trim_start_matches('v');
    a == b
}

pub async fn install_or_update_component_with_base(
    spec: &ComponentSpec,
    managed_engines_dir: &Path,
    api_base_url: Option<&str>,
    allow_local_test_http: bool,
    progress: Option<ProgressCallback>,
    cancel_token: Option<CancellationToken>,
) -> Result<EngineBinaryInfo> {
    if cancel_token
        .as_ref()
        .is_some_and(CancellationToken::is_cancelled)
    {
        anyhow::bail!("{} cancelled by user", spec.display_name);
    }
    let base = api_base_url
        .unwrap_or("https://api.github.com")
        .trim_end_matches('/');
    validate_component_url(base, allow_local_test_http)?;

    let root = components_root_dir(managed_engines_dir);
    let staging_root =
        root.join("staging")
            .join(format!("{}-{}", spec.id, uuid::Uuid::new_v4().simple()));
    tokio::fs::create_dir_all(&staging_root).await?;
    let _staging_guard = TempDirGuard(staging_root.clone());

    if let Some(ref cb) = progress {
        cb(
            Some(0.05),
            format!("Fetching {} release metadata...", spec.display_name),
        );
    }

    // Use connect + idle read timeouts (no total wall-clock cap) so large archives like
    // FFmpeg (~115 MB) never get killed mid-download on moderate internet connections.
    let client = build_component_client(allow_local_test_http, None, 45)?;

    let release_url = format!("{base}/repos/{}/releases/latest", spec.github_repo);
    let release_resp = await_cancellable(
        client.get(&release_url).send(),
        cancel_token.as_ref(),
        spec.display_name,
    )
    .await??
    .error_for_status()?;
    let release_json: serde_json::Value = await_cancellable(
        release_resp.json(),
        cancel_token.as_ref(),
        spec.display_name,
    )
    .await?
    .context("Failed to parse GitHub release JSON")?;

    let selected = select_release_asset(spec.kind, &release_json)?;
    validate_component_url(&selected.download_url, allow_local_test_http)?;

    // Mandatory fail-closed SHA-256 resolution BEFORE keeping any downloaded file.
    let expected_sha256 = resolve_mandatory_sha256(
        &client,
        &selected.asset_name,
        selected.checksum_url.as_deref(),
        selected.inline_sha256.as_deref(),
        allow_local_test_http,
        cancel_token.as_ref(),
        spec.display_name,
    )
    .await?;

    let staged_download = staging_root.join(&selected.asset_name);
    stream_verified_download(
        &client,
        &selected.download_url,
        &staged_download,
        &expected_sha256,
        progress.as_ref(),
        spec.display_name,
        cancel_token.as_ref(),
    )
    .await?;

    if let Some(ref cb) = progress {
        cb(
            Some(0.80),
            format!("Verifying & preparing {}...", spec.display_name),
        );
    }

    let staged_extract = staging_root.join(format!("extract-{}", uuid::Uuid::new_v4().simple()));
    tokio::fs::create_dir_all(&staged_extract).await?;

    match spec.package_format {
        PackageFormat::Executable => {
            let dst = staged_extract.join(spec.primary_binary);
            tokio::fs::copy(&staged_download, &dst).await?;
        }
        PackageFormat::ZipArchive => {
            let zip_p = staged_download.clone();
            let ext_p = staged_extract.clone();
            tokio::task::spawn_blocking(move || {
                extract_zip_safely(&zip_p, &ext_p, MAX_ARCHIVE_UNCOMPRESSED_BYTES)
            })
            .await
            .context("ZIP extraction task panicked")??;
        }
    }

    // Locate primary & secondary binaries inside extracted tree, verify PE headers + run health checks.
    let primary_extracted = find_file_recursive(&staged_extract, spec.primary_binary, 6)
        .with_context(|| {
            format!(
                "Archive for {} did not contain {}",
                spec.display_name, spec.primary_binary
            )
        })?;
    let bin_dir = primary_extracted
        .parent()
        .context("Extracted binary missing parent directory")?
        .to_path_buf();

    verify_pe_header(&primary_extracted)?;
    let probed_version =
        probe_binary_health(&primary_extracted, spec.version_arg, spec.kind).await?;

    let mut binary_rel_paths = BTreeMap::new();
    let mut binary_hashes = BTreeMap::new();

    let primary_rel = primary_extracted
        .strip_prefix(&staged_extract)
        .unwrap_or(&primary_extracted)
        .to_string_lossy()
        .replace('\\', "/");
    binary_rel_paths.insert(spec.primary_binary.to_string(), primary_rel);
    let hash_path = primary_extracted.clone();
    let primary_hash = tokio::task::spawn_blocking(move || sha256_file(&hash_path))
        .await
        .context("hash task panicked")??;
    binary_hashes.insert(spec.primary_binary.to_string(), primary_hash);

    for &sec_name in spec.secondary_binaries {
        let sec_path = bin_dir.join(sec_name);
        if !sec_path.exists() {
            anyhow::bail!(
                "Expected paired binary {} missing alongside {} in {}",
                sec_name,
                spec.primary_binary,
                bin_dir.display()
            );
        }
        let sec_verify = sec_path.clone();
        tokio::task::spawn_blocking(move || verify_pe_header(&sec_verify))
            .await
            .context("PE check task panicked")??;
        let _ = probe_binary_health(&sec_path, spec.version_arg, spec.kind).await?;
        let rel = sec_path
            .strip_prefix(&staged_extract)
            .unwrap_or(&sec_path)
            .to_string_lossy()
            .replace('\\', "/");
        binary_rel_paths.insert(sec_name.to_string(), rel);
        let sec_hash_path = sec_path.clone();
        let sec_hash = tokio::task::spawn_blocking(move || sha256_file(&sec_hash_path))
            .await
            .context("hash task panicked")??;
        binary_hashes.insert(sec_name.to_string(), sec_hash);
    }

    let version_id = probed_version
        .clone()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| selected.tag_version.clone());
    let safe_ver_dir_name = sanitize_version_dir_name(&version_id);

    let comp_dir = component_dir(managed_engines_dir, spec);
    let versions_dir = comp_dir.join("versions");
    tokio::fs::create_dir_all(&versions_dir).await?;
    let target_ver_dir = versions_dir.join(&safe_ver_dir_name);

    // Swap version directories safely: move existing dir to `.bak` so a failure
    // during move_dir_clean restores the working installation instead of wiping it.
    let backup_dir = versions_dir.join(format!("{safe_ver_dir_name}.replace-bak"));
    if backup_dir.exists() {
        let _ = tokio::fs::remove_dir_all(&backup_dir).await;
    }
    let had_existing = target_ver_dir.exists();
    if had_existing {
        tokio::fs::rename(&target_ver_dir, &backup_dir)
            .await
            .with_context(|| {
                format!(
                    "Cannot replace existing {} version folder (close any running processes using it)",
                    spec.display_name
                )
            })?;
    }
    if let Err(err) = move_dir_clean(&staged_extract, &target_ver_dir).await {
        if had_existing && backup_dir.exists() {
            let _ = tokio::fs::rename(&backup_dir, &target_ver_dir).await;
        }
        return Err(err);
    }
    if had_existing && backup_dir.exists() {
        let _ = tokio::fs::remove_dir_all(&backup_dir).await;
    }

    let existing_manifest = load_manifest(managed_engines_dir, spec);
    let previous_version = existing_manifest.and_then(|old| {
        if old.active_version != safe_ver_dir_name {
            let old_dir = versions_dir.join(&old.active_version);
            old_dir.exists().then_some(old.active_version)
        } else {
            old.previous_version
                .filter(|pv| pv != &safe_ver_dir_name && versions_dir.join(pv).exists())
        }
    });

    let size_bytes = tokio::fs::metadata(&staged_download)
        .await
        .map(|m| m.len())
        .unwrap_or(0);

    let new_manifest = ComponentManifest {
        id: spec.id.to_string(),
        active_version: safe_ver_dir_name.clone(),
        previous_version: previous_version.clone(),
        sha256: expected_sha256,
        size_bytes,
        installed_at: Utc::now(),
        binary_rel_paths,
        binary_hashes,
    };
    save_manifest_atomic(managed_engines_dir, spec, &new_manifest)?;

    prune_old_versions(
        &versions_dir,
        &safe_ver_dir_name,
        previous_version.as_deref(),
    );
    let _ = tokio::fs::remove_dir_all(&staging_root).await;

    if let Some(ref cb) = progress {
        cb(
            Some(1.0),
            format!("{} v{} ready", spec.display_name, safe_ver_dir_name),
        );
    }

    Ok(check_component_health(spec, None, managed_engines_dir).await)
}

pub async fn repair_component_with_base(
    spec: &ComponentSpec,
    managed_engines_dir: &Path,
    api_base_url: Option<&str>,
    allow_local_test_http: bool,
    progress: Option<ProgressCallback>,
    cancel_token: Option<CancellationToken>,
) -> Result<EngineBinaryInfo> {
    if cancel_token
        .as_ref()
        .is_some_and(CancellationToken::is_cancelled)
    {
        anyhow::bail!("{} cancelled by user", spec.display_name);
    }
    if let Some(ref cb) = progress {
        cb(
            Some(0.1),
            format!("Verifying {} files on disk...", spec.display_name),
        );
    }

    if let Some(mf) = load_manifest(managed_engines_dir, spec) {
        let ver_dir = component_dir(managed_engines_dir, spec)
            .join("versions")
            .join(&mf.active_version);
        if verify_manifest_version_integrity(spec, &mf, &ver_dir)
            .await
            .is_ok()
        {
            if let Some(ref cb) = progress {
                cb(Some(1.0), format!("{} verified healthy", spec.display_name));
            }
            return Ok(check_component_health(spec, None, managed_engines_dir).await);
        }
    }

    if let Some(ref cb) = progress {
        cb(
            Some(0.2),
            format!("Re-downloading {} cleanly...", spec.display_name),
        );
    }
    install_or_update_component_with_base(
        spec,
        managed_engines_dir,
        api_base_url,
        allow_local_test_http,
        progress,
        cancel_token,
    )
    .await
}

pub async fn rollback_component(
    spec: &ComponentSpec,
    managed_engines_dir: &Path,
) -> Result<EngineBinaryInfo> {
    if let Some(mut mf) = load_manifest(managed_engines_dir, spec) {
        let prev = mf
            .previous_version
            .clone()
            .context("No previous version available to roll back to")?;
        let versions_dir = component_dir(managed_engines_dir, spec).join("versions");
        let prev_dir = versions_dir.join(&prev);
        if !prev_dir.exists() {
            anyhow::bail!("Previous version directory '{}' no longer exists", prev);
        }

        let primary_path =
            find_file_recursive(&prev_dir, spec.primary_binary, 5).with_context(|| {
                format!(
                    "Previous version '{}' missing {}",
                    prev, spec.primary_binary
                )
            })?;
        let _ = probe_binary_health(&primary_path, spec.version_arg, spec.kind).await?;

        let mut new_rels = BTreeMap::new();
        let mut new_hashes = BTreeMap::new();
        let primary_rel = primary_path
            .strip_prefix(&prev_dir)
            .unwrap_or(&primary_path)
            .to_string_lossy()
            .replace('\\', "/");
        new_rels.insert(spec.primary_binary.to_string(), primary_rel);
        new_hashes.insert(spec.primary_binary.to_string(), sha256_file(&primary_path)?);

        if let Some(parent) = primary_path.parent() {
            for &sec in spec.secondary_binaries {
                let sec_path = parent.join(sec);
                if !sec_path.exists() {
                    anyhow::bail!("Previous version '{}' missing paired {}", prev, sec);
                }
                let _ = probe_binary_health(&sec_path, spec.version_arg, spec.kind).await?;
                let rel = sec_path
                    .strip_prefix(&prev_dir)
                    .unwrap_or(&sec_path)
                    .to_string_lossy()
                    .replace('\\', "/");
                new_rels.insert(sec.to_string(), rel);
                new_hashes.insert(sec.to_string(), sha256_file(&sec_path)?);
            }
        }

        let old_active = mf.active_version.clone();
        let rolled_size = std::fs::metadata(&primary_path)
            .ok()
            .map(|m| m.len())
            .unwrap_or(0);
        mf.active_version = prev;
        mf.previous_version = versions_dir
            .join(&old_active)
            .exists()
            .then_some(old_active);
        mf.sha256 = new_hashes
            .get(spec.primary_binary)
            .cloned()
            .unwrap_or_default();
        mf.size_bytes = rolled_size;
        mf.binary_rel_paths = new_rels;
        mf.binary_hashes = new_hashes;
        mf.installed_at = Utc::now();
        save_manifest_atomic(managed_engines_dir, spec, &mf)?;

        return Ok(check_component_health(spec, None, managed_engines_dir).await);
    }

    // Legacy `.bak` rollback compatibility for pre-Component-Manager `engines/` folder.
    let legacy_target = managed_engines_dir.join(spec.primary_binary);
    let legacy_bak = managed_engines_dir.join(format!("{}.bak", spec.primary_binary));
    if !legacy_bak.exists() {
        anyhow::bail!("No rollback backup found for {}", spec.display_name);
    }
    let _ = probe_binary_health(&legacy_bak, spec.version_arg, spec.kind).await?;
    tokio::fs::copy(&legacy_bak, &legacy_target).await?;
    Ok(check_component_health(spec, None, managed_engines_dir).await)
}

pub async fn uninstall_component(spec: &ComponentSpec, managed_engines_dir: &Path) -> Result<()> {
    let comp_dir = component_dir(managed_engines_dir, spec);
    if comp_dir.exists() {
        tokio::fs::remove_dir_all(&comp_dir).await.with_context(|| {
            format!(
                "Failed to uninstall {} (ensure no active downloads or background processes are locking files)",
                spec.display_name
            )
        })?;
    }

    let legacy_bin = managed_engines_dir.join(spec.primary_binary);
    if legacy_bin.exists() {
        let _ = tokio::fs::remove_file(&legacy_bin).await;
    }
    let legacy_bak = managed_engines_dir.join(format!("{}.bak", spec.primary_binary));
    if legacy_bak.exists() {
        let _ = tokio::fs::remove_file(&legacy_bak).await;
    }
    Ok(())
}

async fn verify_manifest_version_integrity(
    spec: &ComponentSpec,
    mf: &ComponentManifest,
    ver_dir: &Path,
) -> Result<()> {
    if !ver_dir.exists() {
        anyhow::bail!("Version directory missing");
    }
    for bin_name in std::iter::once(&spec.primary_binary).chain(spec.secondary_binaries.iter()) {
        let rel = mf
            .binary_rel_paths
            .get(*bin_name)
            .with_context(|| format!("Manifest missing {bin_name}"))?;
        let bin_path = ver_dir.join(rel);
        if !bin_path.exists() {
            anyhow::bail!("Binary missing: {}", bin_path.display());
        }
        if let Some(expected_hash) = mf.binary_hashes.get(*bin_name) {
            verify_sha256_file(&bin_path, expected_hash)?;
        }
        probe_binary_health(&bin_path, spec.version_arg, spec.kind).await?;
    }
    Ok(())
}

async fn resolve_mandatory_sha256(
    client: &Client,
    asset_name: &str,
    checksum_url: Option<&str>,
    inline_sha256: Option<&str>,
    allow_local_test_http: bool,
    cancel_token: Option<&CancellationToken>,
    display_name: &str,
) -> Result<String> {
    // Prefer validated inline SHA-256 (GitHub API `digest` or trusted pin) to avoid
    // an extra round-trip and format drift in companion `.sha256sum` files (e.g. Deno).
    if let Some(inline) = inline_sha256
        && let Some(norm) = normalize_sha256(inline)
    {
        return Ok(norm);
    }

    if let Some(c_url) = checksum_url {
        validate_component_url(c_url, allow_local_test_http)?;
        let resp = await_cancellable(client.get(c_url).send(), cancel_token, display_name)
            .await?
            .context("Failed to fetch upstream SHA-256 checksum manifest")?
            .error_for_status()
            .context("Upstream SHA-256 checksum manifest returned HTTP error")?;
        const MAX_SUMS_BYTES: usize = 1024 * 1024;
        let bytes = await_cancellable(resp.bytes(), cancel_token, display_name).await??;
        if bytes.len() > MAX_SUMS_BYTES {
            anyhow::bail!("Checksum manifest exceeds maximum size limit (1 MiB)");
        }
        let sums_text = String::from_utf8_lossy(&bytes);

        if let Some(parsed) = parse_sha256_manifest(&sums_text, asset_name) {
            return Ok(parsed);
        }
        anyhow::bail!("SHA-256 manifest did not contain an entry for {asset_name}");
    }

    anyhow::bail!(
        "Refusing unverified installation of {asset_name}: no SHA-256 checksum manifest, API digest, or trusted pin was found"
    );
}

async fn stream_verified_download(
    client: &Client,
    url: &str,
    dest: &Path,
    expected_sha256: &str,
    progress: Option<&ProgressCallback>,
    display_name: &str,
    cancel_token: Option<&CancellationToken>,
) -> Result<()> {
    tracing::info!(component = %display_name, "Starting component download");
    let resp = await_cancellable(client.get(url).send(), cancel_token, display_name)
        .await??
        .error_for_status()?;
    let total_len = resp.content_length();
    let mut stream = resp.bytes_stream();
    let raw_file = tokio::fs::File::create(dest).await?;
    let mut file = tokio::io::BufWriter::with_capacity(256 * 1024, raw_file);
    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;
    let mut last_cb = std::time::Instant::now() - Duration::from_secs(1);

    loop {
        let next_chunk = await_cancellable(stream.next(), cancel_token, display_name).await?;
        let Some(chunk_res) = next_chunk else {
            break;
        };
        let chunk = chunk_res?;
        file.write_all(&chunk).await?;
        hasher.update(&chunk);
        downloaded += chunk.len() as u64;

        if let Some(cb) = progress
            && last_cb.elapsed() >= Duration::from_millis(150)
        {
            last_cb = std::time::Instant::now();
            let dl_mb = downloaded as f64 / (1024.0 * 1024.0);
            let (frac, msg) = match total_len.filter(|&t| t > 0) {
                Some(t) => {
                    let tot_mb = t as f64 / (1024.0 * 1024.0);
                    let pct = (downloaded as f32 / t as f32).clamp(0.0, 1.0);
                    (
                        Some(0.1 + 0.65 * pct),
                        format!("Downloading {display_name} ({dl_mb:.1} / {tot_mb:.1} MB)..."),
                    )
                }
                None => (
                    None,
                    format!("Downloading {display_name} ({dl_mb:.1} MB)..."),
                ),
            };
            cb(frac, msg);
        }
    }
    file.flush().await?;
    drop(file);

    let actual = hex::encode(hasher.finalize());
    if !actual.eq_ignore_ascii_case(expected_sha256) {
        let _ = tokio::fs::remove_file(dest).await;
        anyhow::bail!(
            "SHA-256 verification failed for {display_name}: expected {expected_sha256}, got {actual}"
        );
    }
    tracing::info!(component = %display_name, bytes = downloaded, "Component download verified");
    Ok(())
}

async fn move_dir_clean(src: &Path, dst: &Path) -> Result<()> {
    if tokio::fs::rename(src, dst).await.is_ok() {
        return Ok(());
    }
    let src_owned = src.to_path_buf();
    let dst_owned = dst.to_path_buf();
    tokio::task::spawn_blocking(move || copy_dir_recursive(&src_owned, &dst_owned)).await??;
    let _ = tokio::fs::remove_dir_all(src).await;
    Ok(())
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let p = entry.path();
        let target = dst.join(entry.file_name());
        if p.is_dir() {
            copy_dir_recursive(&p, &target)?;
        } else {
            std::fs::copy(&p, &target)?;
        }
    }
    Ok(())
}

fn prune_old_versions(versions_dir: &Path, active: &str, previous: Option<&str>) {
    let Ok(entries) = std::fs::read_dir(versions_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str != active && previous != Some(name_str.as_ref()) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

fn sanitize_version_dir_name(raw: &str) -> String {
    let cleaned = crate::security::sanitize_filename(raw);
    if cleaned.is_empty() || cleaned == "download.bin" {
        "latest".to_string()
    } else {
        cleaned
    }
}

fn find_file_recursive(dir: &Path, target: &str, depth: usize) -> Option<PathBuf> {
    if depth == 0 || !dir.is_dir() {
        return None;
    }
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_file()
            && p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case(target))
        {
            return Some(p);
        }
        if p.is_dir()
            && let Some(found) = find_file_recursive(&p, target, depth - 1)
        {
            return Some(found);
        }
    }
    None
}
