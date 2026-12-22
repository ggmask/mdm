use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::Response;
use axum::routing::get;
use mdm_engines::components::registry::spec_for;
use mdm_engines::components::storage::{
    check_component_health, install_or_update_component_with_base, repair_component_with_base,
    rollback_component, uninstall_component,
};
use mdm_engines::components::verify::{
    MAX_ARCHIVE_UNCOMPRESSED_BYTES, extract_zip_safely, parse_sha256_manifest,
    validate_component_url,
};
use mdm_models::{ComponentInstallSource, ComponentLifecycleState, ManagedEngineKind};
use serde_json::json;
use sha2::{Digest, Sha256};
use tempfile::tempdir;
use tokio::net::TcpListener;

#[derive(Clone)]
struct MockReleaseState {
    tag: Arc<tokio::sync::RwLock<String>>,
    asset_name: Arc<tokio::sync::RwLock<String>>,
    asset_bytes: Arc<tokio::sync::RwLock<Vec<u8>>>,
    sums_text: Arc<tokio::sync::RwLock<Option<String>>>,
    base_url: Arc<tokio::sync::RwLock<String>>,
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    hex::encode(h.finalize())
}

fn compile_stub_exe(dir: &Path, name: &str, version_output: &str) -> PathBuf {
    let rs_path = dir.join(format!("{name}.rs"));
    let exe_path = dir.join(format!("{name}.exe"));
    let src = format!(
        "fn main() {{ println!(\"{}\"); }}",
        version_output.replace('\\', "\\\\").replace('"', "\\\"")
    );
    std::fs::write(&rs_path, src).expect("write stub rs");
    let status = std::process::Command::new("rustc")
        .arg("--edition")
        .arg("2021")
        .arg("-O")
        .arg(&rs_path)
        .arg("-o")
        .arg(&exe_path)
        .status()
        .expect("spawn rustc");
    assert!(status.success(), "rustc failed building stub {name}");
    exe_path
}

/// Builds a minimal valid Stored-mode (method 0) ZIP archive with accurate CRC-32s.
fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut cd = Vec::new();

    for (name, data) in entries {
        let local_offset = out.len() as u32;
        let mut crc = flate2::Crc::new();
        crc.update(data);
        let crc_val = crc.sum();
        let name_bytes = name.as_bytes();
        let size = data.len() as u32;

        // Local file header
        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&20_u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0_u16.to_le_bytes()); // flags
        out.extend_from_slice(&0_u16.to_le_bytes()); // method 0 (stored)
        out.extend_from_slice(&0_u16.to_le_bytes()); // mod time
        out.extend_from_slice(&0_u16.to_le_bytes()); // mod date
        out.extend_from_slice(&crc_val.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes()); // extra len
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        // Central directory header
        cd.extend_from_slice(b"PK\x01\x02");
        cd.extend_from_slice(&20_u16.to_le_bytes()); // version made by
        cd.extend_from_slice(&20_u16.to_le_bytes()); // version needed
        cd.extend_from_slice(&0_u16.to_le_bytes()); // flags
        cd.extend_from_slice(&0_u16.to_le_bytes()); // method 0
        cd.extend_from_slice(&0_u16.to_le_bytes()); // time
        cd.extend_from_slice(&0_u16.to_le_bytes()); // date
        cd.extend_from_slice(&crc_val.to_le_bytes());
        cd.extend_from_slice(&size.to_le_bytes());
        cd.extend_from_slice(&size.to_le_bytes());
        cd.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        cd.extend_from_slice(&0_u16.to_le_bytes()); // extra len
        cd.extend_from_slice(&0_u16.to_le_bytes()); // comment len
        cd.extend_from_slice(&0_u16.to_le_bytes()); // disk start
        cd.extend_from_slice(&0_u16.to_le_bytes()); // internal attrs
        cd.extend_from_slice(&0_u32.to_le_bytes()); // external attrs
        cd.extend_from_slice(&local_offset.to_le_bytes());
        cd.extend_from_slice(name_bytes);
    }

    let cd_offset = out.len() as u32;
    let cd_size = cd.len() as u32;
    out.extend_from_slice(&cd);

    // End of central directory
    out.extend_from_slice(b"PK\x05\x06");
    out.extend_from_slice(&0_u16.to_le_bytes()); // disk
    out.extend_from_slice(&0_u16.to_le_bytes()); // cd disk
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes()); // comment len

    out
}

async fn spawn_mock_release_server(
    repo_path: &str,
    tag: &str,
    asset_name: &str,
    asset_bytes: Vec<u8>,
    sums_text: Option<String>,
) -> (SocketAddr, MockReleaseState) {
    let state = MockReleaseState {
        tag: Arc::new(tokio::sync::RwLock::new(tag.to_string())),
        asset_name: Arc::new(tokio::sync::RwLock::new(asset_name.to_string())),
        asset_bytes: Arc::new(tokio::sync::RwLock::new(asset_bytes)),
        sums_text: Arc::new(tokio::sync::RwLock::new(sums_text)),
        base_url: Arc::new(tokio::sync::RwLock::new(String::new())),
    };

    let latest_route = format!("/repos/{repo_path}/releases/latest");
    let app = Router::new()
        .route(
            &latest_route,
            get(|State(st): State<MockReleaseState>| async move {
                let base = st.base_url.read().await.clone();
                let tag = st.tag.read().await.clone();
                let name = st.asset_name.read().await.clone();
                let has_sums = st.sums_text.read().await.is_some();
                let mut assets = vec![json!({
                    "name": name,
                    "browser_download_url": format!("{base}/download/{name}"),
                })];
                if has_sums {
                    assets.push(json!({
                        "name": format!("{name}.sha256"),
                        "browser_download_url": format!("{base}/download/checksums.sha256"),
                    }));
                }
                axum::Json(json!({
                    "tag_name": tag,
                    "assets": assets,
                }))
            }),
        )
        .route(
            "/download/{file}",
            get(
                |State(st): State<MockReleaseState>,
                 axum::extract::Path(file): axum::extract::Path<String>| async move {
                    if file == "checksums.sha256" {
                        let guard = st.sums_text.read().await;
                        if let Some(ref txt) = *guard {
                            return Response::builder()
                                .status(StatusCode::OK)
                                .body(Body::from(txt.clone()))
                                .expect("resp");
                        }
                        return Response::builder()
                            .status(StatusCode::NOT_FOUND)
                            .body(Body::empty())
                            .expect("resp");
                    }
                    let bytes = st.asset_bytes.read().await.clone();
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(header::CONTENT_LENGTH, bytes.len())
                        .body(Body::from(bytes))
                        .expect("resp")
                },
            ),
        )
        .with_state(state.clone());

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    *state.base_url.write().await = format!("http://{addr}");
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve");
    });
    (addr, state)
}

#[test]
fn component_url_allowlist_and_checksum_parser() {
    assert!(
        validate_component_url(
            "https://api.github.com/repos/yt-dlp/yt-dlp/releases/latest",
            false
        )
        .is_ok()
    );
    assert!(
        validate_component_url("https://objects.githubusercontent.com/file.zip", false).is_ok()
    );
    assert!(validate_component_url("http://github.com/yt-dlp/yt-dlp", false).is_err());
    assert!(validate_component_url("https://evil.example.com/yt-dlp.exe", false).is_err());
    assert!(validate_component_url("http://127.0.0.1:8080/test", false).is_err());
    assert!(validate_component_url("http://127.0.0.1:8080/test", true).is_ok());

    let h = "a".repeat(64);
    let multi = format!("{}  other.zip\n{} *yt-dlp.exe\n", "b".repeat(64), h);
    assert_eq!(
        parse_sha256_manifest(&multi, "yt-dlp.exe").as_deref(),
        Some(h.as_str())
    );
    assert_eq!(
        parse_sha256_manifest(&h, "anything.zip").as_deref(),
        Some(h.as_str())
    );
}

#[test]
fn zip_extractor_rejects_zip_slip_and_crc_corruption() {
    let tmp = tempdir().expect("tmp");

    // 1. Zip-Slip path traversal attempt
    let evil_zip = build_stored_zip(&[("../../evil.exe", b"MZbad")]);
    let evil_path = tmp.path().join("evil.zip");
    std::fs::write(&evil_path, evil_zip).expect("write");
    let err = extract_zip_safely(
        &evil_path,
        &tmp.path().join("out1"),
        MAX_ARCHIVE_UNCOMPRESSED_BYTES,
    )
    .expect_err("must reject path traversal");
    assert!(err.to_string().contains("Unsafe path traversal"));

    // 2. CRC-32 corruption check
    let mut good_zip = build_stored_zip(&[("bin/test.txt", b"hello world")]);
    // Corrupt last byte of payload inside archive
    if let Some(pos) = good_zip.windows(5).position(|w| w == b"world") {
        good_zip[pos] = b'X';
    }
    let bad_crc_path = tmp.path().join("badcrc.zip");
    std::fs::write(&bad_crc_path, good_zip).expect("write");
    let crc_err = extract_zip_safely(
        &bad_crc_path,
        &tmp.path().join("out2"),
        MAX_ARCHIVE_UNCOMPRESSED_BYTES,
    )
    .expect_err("must reject crc mismatch");
    assert!(crc_err.to_string().contains("CRC-32 mismatch"));
}

#[tokio::test]
async fn ffmpeg_full_lifecycle_install_update_rollback_repair_uninstall() {
    let tmp = tempdir().expect("tmp");
    let stub_dir = tmp.path().join("stubs");
    let engines_dir = tmp.path().join("data").join("engines");
    std::fs::create_dir_all(&stub_dir).expect("mkdir");
    std::fs::create_dir_all(&engines_dir).expect("mkdir");

    // Build real Windows PE stub binaries for v7.0 and v7.1
    let ff70 = std::fs::read(compile_stub_exe(
        &stub_dir,
        "ff70",
        "ffmpeg version 7.0-essentials_build",
    ))
    .expect("read");
    let fp70 = std::fs::read(compile_stub_exe(
        &stub_dir,
        "fp70",
        "ffprobe version 7.0-essentials_build",
    ))
    .expect("read");
    let zip70 = build_stored_zip(&[
        ("ffmpeg-7.0-essentials_build/bin/ffmpeg.exe", &ff70),
        ("ffmpeg-7.0-essentials_build/bin/ffprobe.exe", &fp70),
    ]);
    let sha70 = sha256_hex(&zip70);

    let ff71 = std::fs::read(compile_stub_exe(
        &stub_dir,
        "ff71",
        "ffmpeg version 7.1-essentials_build",
    ))
    .expect("read");
    let fp71 = std::fs::read(compile_stub_exe(
        &stub_dir,
        "fp71",
        "ffprobe version 7.1-essentials_build",
    ))
    .expect("read");
    let zip71 = build_stored_zip(&[
        ("ffmpeg-7.1-essentials_build/bin/ffmpeg.exe", &ff71),
        ("ffmpeg-7.1-essentials_build/bin/ffprobe.exe", &fp71),
    ]);
    let sha71 = sha256_hex(&zip71);

    let (addr, server) = spawn_mock_release_server(
        "GyanD/codexffmpeg",
        "7.0",
        "ffmpeg-7.0-essentials_build.zip",
        zip70,
        Some(format!("{sha70}  ffmpeg-7.0-essentials_build.zip")),
    )
    .await;
    let base = format!("http://{addr}");
    let spec = spec_for(ManagedEngineKind::Ffmpeg);

    // 1. Fail-closed test: missing checksum must abort!
    *server.sums_text.write().await = None;
    let fail_no_sum =
        install_or_update_component_with_base(spec, &engines_dir, Some(&base), true, None, None)
            .await
            .expect_err("missing checksum must fail closed");
    assert!(
        fail_no_sum.to_string().contains("Refusing unverified"),
        "unexpected error: {fail_no_sum:#}"
    );

    // 2. Fail-closed test: wrong checksum must abort!
    *server.sums_text.write().await = Some(format!(
        "{}  ffmpeg-7.0-essentials_build.zip",
        "0".repeat(64)
    ));
    let fail_bad_sum =
        install_or_update_component_with_base(spec, &engines_dir, Some(&base), true, None, None)
            .await
            .expect_err("bad checksum must fail closed");
    assert!(
        fail_bad_sum
            .to_string()
            .contains("SHA-256 verification failed")
    );

    // 3. Install v7.0 with valid checksum
    *server.sums_text.write().await = Some(format!("{sha70}  ffmpeg-7.0-essentials_build.zip"));
    let info70 =
        install_or_update_component_with_base(spec, &engines_dir, Some(&base), true, None, None)
            .await
            .expect("install 7.0");
    assert!(info70.installed);
    assert!(info70.healthy);
    assert!(info70.secondary_binaries_ok);
    assert_eq!(info70.version.as_deref(), Some("7.0"));
    assert_eq!(info70.install_source, ComponentInstallSource::MdmManaged);
    assert!(info70.previous_version.is_none());

    // 4. Update to v7.1
    *server.tag.write().await = "7.1".into();
    *server.asset_name.write().await = "ffmpeg-7.1-essentials_build.zip".into();
    *server.asset_bytes.write().await = zip71;
    *server.sums_text.write().await = Some(format!("{sha71}  ffmpeg-7.1-essentials_build.zip"));

    let info71 =
        install_or_update_component_with_base(spec, &engines_dir, Some(&base), true, None, None)
            .await
            .expect("update 7.1");
    assert_eq!(info71.version.as_deref(), Some("7.1"));
    assert_eq!(info71.previous_version.as_deref(), Some("7.0"));

    // 5. Rollback to v7.0
    let rolled = rollback_component(spec, &engines_dir)
        .await
        .expect("rollback");
    assert_eq!(rolled.version.as_deref(), Some("7.0"));
    assert_eq!(rolled.previous_version.as_deref(), Some("7.1"));

    // 6. Simulate missing ffprobe.exe -> check detects Corrupted, Repair restores cleanly
    let active_bin = rolled.path.expect("active path");
    let ffprobe_path = active_bin.parent().expect("bin").join("ffprobe.exe");
    std::fs::remove_file(&ffprobe_path).expect("delete ffprobe");
    let broken = check_component_health(spec, None, &engines_dir).await;
    assert!(!broken.healthy);
    assert!(!broken.secondary_binaries_ok);
    assert_eq!(broken.lifecycle, ComponentLifecycleState::Corrupted);

    let repaired = repair_component_with_base(spec, &engines_dir, Some(&base), true, None, None)
        .await
        .expect("repair");
    assert!(repaired.healthy);
    assert!(repaired.secondary_binaries_ok);
    assert!(
        repaired
            .path
            .as_ref()
            .unwrap()
            .parent()
            .unwrap()
            .join("ffprobe.exe")
            .exists()
    );

    // 7. Uninstall removes managed files completely (may fall back to WinGet/PATH if present on host)
    uninstall_component(spec, &engines_dir)
        .await
        .expect("uninstall");
    let comp_ffmpeg_dir = engines_dir
        .parent()
        .expect("parent")
        .join("components")
        .join("ffmpeg");
    assert!(!comp_ffmpeg_dir.exists());
    let after = check_component_health(spec, None, &engines_dir).await;
    assert_ne!(after.install_source, ComponentInstallSource::MdmManaged);
    assert_ne!(after.install_source, ComponentInstallSource::LegacyManaged);
    let _ = std::fs::File::create(tmp.path().join("done")).and_then(|mut f| f.write_all(b"ok"));
}

#[test]
fn aria2_pinned_sha256_and_registry_selection() {
    let release = serde_json::json!({
        "tag_name": "release-1.37.0",
        "assets": [
            {
                "name": "aria2-1.37.0-win-64bit-build1.zip",
                "browser_download_url": "https://github.com/aria2/aria2/releases/download/release-1.37.0/aria2-1.37.0-win-64bit-build1.zip"
            }
        ]
    });
    let sel =
        mdm_engines::components::registry::select_release_asset(ManagedEngineKind::Aria2, &release)
            .expect("select aria2");
    assert_eq!(sel.tag_version, "1.37.0");
    assert_eq!(
        sel.inline_sha256.as_deref(),
        Some("67d015301eef0b612191212d564c5bb0a14b5b9c4796b76454276a4d28d9b288")
    );
}

#[test]
fn ffmpeg_version_parser_handles_release_and_git_builds() {
    assert_eq!(
        mdm_engines::components::verify::parse_version_line(
            ManagedEngineKind::Ffmpeg,
            "ffmpeg version 7.1-essentials_build-www.gyan.dev Copyright (c) 2000-2024",
        )
        .as_deref(),
        Some("7.1")
    );
    assert_eq!(
        mdm_engines::components::verify::parse_version_line(
            ManagedEngineKind::Ffmpeg,
            "ffmpeg version N-129398-g8b1234abcd-20261201 Copyright (c) 2000-2026",
        )
        .as_deref(),
        Some("N-129398")
    );
}

#[test]
fn sha256_manifest_parser_supports_powershell_get_filehash_format() {
    let manifest = "\
Algorithm : SHA256
Hash      : EFDEB5D780FABA02B4AF2DDDAAAE6B360C188F97F0E43774DF56E0240B7AEADE
Path      : C:\\a\\deno\\deno\\target\\release\\deno-x86_64-pc-windows-msvc.zip
";
    assert_eq!(
        mdm_engines::components::verify::parse_sha256_manifest(
            manifest,
            "deno-x86_64-pc-windows-msvc.zip",
        )
        .as_deref(),
        Some("efdeb5d780faba02b4af2dddaaae6b360c188f97f0e43774df56e0240b7aeade")
    );
    assert!(
        mdm_engines::components::verify::parse_sha256_manifest(manifest, "other.zip").is_none()
    );
}

#[test]
fn component_registry_selects_native_arm64_when_available() {
    let ytdlp_release = serde_json::json!({
        "tag_name": "2026.12.01",
        "assets": [
            {
                "name": "yt-dlp.exe",
                "browser_download_url": "https://github.com/yt-dlp/yt-dlp/releases/download/2026.12.01/yt-dlp.exe"
            },
            {
                "name": "yt-dlp_arm64.exe",
                "browser_download_url": "https://github.com/yt-dlp/yt-dlp/releases/download/2026.12.01/yt-dlp_arm64.exe"
            }
        ]
    });
    let x64_yt = mdm_engines::components::registry::select_release_asset_for_arch(
        ManagedEngineKind::YtDlp,
        &ytdlp_release,
        false,
    )
    .expect("yt-dlp x64");
    assert_eq!(x64_yt.asset_name, "yt-dlp.exe");
    let arm_yt = mdm_engines::components::registry::select_release_asset_for_arch(
        ManagedEngineKind::YtDlp,
        &ytdlp_release,
        true,
    )
    .expect("yt-dlp arm64");
    assert_eq!(arm_yt.asset_name, "yt-dlp_arm64.exe");

    let deno_release = serde_json::json!({
        "tag_name": "v2.3.1",
        "assets": [
            {
                "name": "deno-x86_64-pc-windows-msvc.zip",
                "browser_download_url": "https://github.com/denoland/deno/releases/download/v2.3.1/deno-x86_64-pc-windows-msvc.zip"
            },
            {
                "name": "deno-aarch64-pc-windows-msvc.zip",
                "browser_download_url": "https://github.com/denoland/deno/releases/download/v2.3.1/deno-aarch64-pc-windows-msvc.zip"
            }
        ]
    });
    let x64_deno = mdm_engines::components::registry::select_release_asset_for_arch(
        ManagedEngineKind::Deno,
        &deno_release,
        false,
    )
    .expect("deno x64");
    assert_eq!(x64_deno.asset_name, "deno-x86_64-pc-windows-msvc.zip");
    let arm_deno = mdm_engines::components::registry::select_release_asset_for_arch(
        ManagedEngineKind::Deno,
        &deno_release,
        true,
    )
    .expect("deno arm64");
    assert_eq!(arm_deno.asset_name, "deno-aarch64-pc-windows-msvc.zip");

    // aria2 falls back to win-64bit on ARM64 because upstream has no Windows ARM64 asset.
    let aria2_release = serde_json::json!({
        "tag_name": "release-1.37.0",
        "assets": [
            {
                "name": "aria2-1.37.0-win-64bit-build1.zip",
                "browser_download_url": "https://github.com/aria2/aria2/releases/download/release-1.37.0/aria2-1.37.0-win-64bit-build1.zip"
            }
        ]
    });
    let arm_aria2 = mdm_engines::components::registry::select_release_asset_for_arch(
        ManagedEngineKind::Aria2,
        &aria2_release,
        true,
    )
    .expect("aria2 arm64 fallback");
    assert_eq!(arm_aria2.asset_name, "aria2-1.37.0-win-64bit-build1.zip");
}
