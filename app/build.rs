use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn find_rc_exe() -> Option<PathBuf> {
    if let Ok(path_var) = env::var("PATH") {
        for dir in env::split_paths(&path_var) {
            let candidate = dir.join("rc.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    let host_subdirs: &[&str] = match env::consts::ARCH {
        "aarch64" => &["arm64", "x64", "x86"],
        "x86" => &["x86"],
        _ => &["x64", "x86", "arm64"],
    };

    let kits_bin = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(kits_bin)
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            host_subdirs
                .iter()
                .any(|sub| p.join(sub).join("rc.exe").is_file())
        })
        .collect();
    versions.sort();
    let latest = versions.pop()?;
    host_subdirs
        .iter()
        .map(|sub| latest.join(sub).join("rc.exe"))
        .find(|p| p.is_file())
}

fn main() {
    println!("cargo:rerun-if-changed=mdm.rc");
    println!("cargo:rerun-if-changed=../assets/icons/icon.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let rc = find_rc_exe().expect("Windows SDK rc.exe not found; install Windows 10/11 SDK");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let res_path = out_dir.join("mdm.res");

    let status = Command::new(rc)
        .args(["/nologo", "/fo"])
        .arg(&res_path)
        .arg("mdm.rc")
        .status()
        .expect("Failed to execute rc.exe");
    assert!(status.success(), "rc.exe failed with status {status}");

    // Pass compiled .res directly to the MSVC linker so Explorer, Taskbar, shortcuts,
    // and Add/Remove Programs all display the embedded icon and version metadata.
    println!("cargo:rustc-link-arg-bins={}", res_path.display());
}
