use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result};
use flate2::Crc;
use flate2::read::DeflateDecoder;
use mdm_models::ManagedEngineKind;
use url::Url;

pub use crate::process::sha256_file;

const MAX_CENTRAL_DIR_BYTES: u64 = 16 * 1024 * 1024;

const ALLOWED_DOWNLOAD_HOSTS: &[&str] = &[
    "api.github.com",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "codeload.github.com",
];

pub const MAX_ARCHIVE_UNCOMPRESSED_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_ZIP_ENTRIES: usize = 10_000;

/// Ensures component downloads only use HTTPS from official GitHub/release hosts
/// (with an explicit opt-in flag strictly for local test harnesses).
pub fn validate_component_url(raw_url: &str, allow_local_test_http: bool) -> Result<()> {
    let parsed = Url::parse(raw_url).context("Invalid component URL")?;
    let host = parsed
        .host_str()
        .context("Component URL missing host")?
        .to_ascii_lowercase();

    if allow_local_test_http
        && parsed.scheme().eq_ignore_ascii_case("http")
        && (host == "127.0.0.1" || host == "localhost")
    {
        return Ok(());
    }

    if !parsed.scheme().eq_ignore_ascii_case("https") {
        anyhow::bail!(
            "Component downloads require HTTPS (got '{}')",
            parsed.scheme()
        );
    }

    if !ALLOWED_DOWNLOAD_HOSTS
        .iter()
        .any(|allowed| host == *allowed || host.ends_with(&format!(".{allowed}")))
    {
        anyhow::bail!("Untrusted component download host '{host}' blocked");
    }

    Ok(())
}

pub fn verify_sha256_file(path: &Path, expected_hex: &str) -> Result<String> {
    let expected =
        normalize_sha256(expected_hex).context("Expected SHA-256 checksum is malformed")?;
    let actual = sha256_file(path)?;
    if !actual.eq_ignore_ascii_case(&expected) {
        anyhow::bail!(
            "SHA-256 mismatch for {}: expected {expected}, got {actual}",
            path.display()
        );
    }
    Ok(actual)
}

pub fn normalize_sha256(raw: &str) -> Option<String> {
    let clean = raw.trim().strip_prefix("sha256:").unwrap_or(raw.trim());
    if clean.len() == 64 && clean.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(clean.to_ascii_lowercase())
    } else {
        None
    }
}

/// Parses either a multi-entry `SHA2-256SUMS` file or a single-hash `.sha256` file.
pub fn parse_sha256_manifest(sums_text: &str, target_filename: &str) -> Option<String> {
    let target_lower = target_filename.to_ascii_lowercase();
    let lines: Vec<&str> = sums_text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();

    for line in &lines {
        let mut parts = line.split_whitespace();
        let Some(first) = parts.next() else {
            continue;
        };
        if let Some(hash) = normalize_sha256(first) {
            if let Some(file_part) = parts.next() {
                let clean_name = file_part
                    .trim_start_matches('*')
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or(file_part)
                    .to_ascii_lowercase();
                if clean_name == target_lower {
                    return Some(hash);
                }
            } else if lines.len() == 1 {
                return Some(hash);
            }
        }
    }

    // Fallback: PowerShell `Get-FileHash` format (used by Deno Windows releases):
    //   Algorithm : SHA256
    //   Hash      : <HEX>
    //   Path      : C:\...\target.zip
    let mut ps_hash: Option<String> = None;
    let mut ps_path_matches = false;
    for line in &lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if key == "hash" {
                ps_hash = normalize_sha256(val);
            } else if key == "path" {
                let fname = val
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or(val)
                    .to_ascii_lowercase();
                if fname == target_lower {
                    ps_path_matches = true;
                }
            }
        }
    }
    if ps_path_matches {
        return ps_hash;
    }

    None
}

/// Verifies a Windows executable begins with the `MZ` DOS header and valid `PE\0\0` NT signature.
/// On Windows ARM64, accepts both native ARM64 (`0xaa64`) and x64 (`0x8664`, emulated) binaries.
pub fn verify_pe_header(path: &Path) -> Result<()> {
    verify_pe_header_windows(path, false)
}

/// Verifies a Windows PE executable header for the current target architecture.
/// When `allow_x86` is `true`, also accepts x86 (`0x014c`, used by Inno Setup installer stubs).
/// On `aarch64`, accepts both native ARM64 (`0xaa64`) and x64 (`0x8664`) binaries.
pub fn verify_pe_header_windows(path: &Path, allow_x86: bool) -> Result<()> {
    verify_pe_header_for_arch(path, allow_x86, cfg!(target_arch = "aarch64"))
}

/// Verifies a Windows PE executable header with explicit architecture allowances.
pub fn verify_pe_header_for_arch(path: &Path, allow_x86: bool, allow_arm64: bool) -> Result<()> {
    let mut f = File::open(path).with_context(|| format!("Cannot open {}", path.display()))?;
    let mut dos = [0_u8; 64];
    f.read_exact(&mut dos).with_context(|| {
        format!(
            "File {} is too small to be a valid executable",
            path.display()
        )
    })?;
    if &dos[0..2] != b"MZ" {
        anyhow::bail!(
            "{} is not a valid Windows PE executable (missing MZ header)",
            path.display()
        );
    }
    let pe_offset = u32::from_le_bytes([dos[60], dos[61], dos[62], dos[63]]) as u64;
    if pe_offset < 64 {
        anyhow::bail!(
            "{} has invalid PE header offset ({pe_offset})",
            path.display()
        );
    }
    f.seek(SeekFrom::Start(pe_offset))
        .with_context(|| format!("{} has invalid PE header offset", path.display()))?;
    let mut pe_hdr = [0_u8; 6];
    f.read_exact(&mut pe_hdr)
        .with_context(|| format!("{} is truncated before PE signature", path.display()))?;
    if &pe_hdr[0..4] != b"PE\0\0" {
        anyhow::bail!(
            "{} is not a valid Windows PE executable (missing PE\\0\\0 signature)",
            path.display()
        );
    }
    let machine = u16::from_le_bytes([pe_hdr[4], pe_hdr[5]]);
    let valid_machine =
        machine == 0x8664 || (allow_x86 && machine == 0x014c) || (allow_arm64 && machine == 0xaa64);
    if !valid_machine {
        let expected = match (allow_x86, allow_arm64) {
            (true, true) => "x86/x64/ARM64",
            (false, true) => "x64/ARM64",
            (true, false) => "x86/x64",
            (false, false) => "x64",
        };
        anyhow::bail!(
            "{} is not a Windows {expected} executable (machine {machine:#06x})",
            path.display()
        );
    }
    Ok(())
}

/// Executes `<bin> <version_arg>` silently with a timeout and returns the parsed version string.
pub async fn probe_binary_health(
    bin_path: &Path,
    version_arg: &str,
    kind: ManagedEngineKind,
) -> Result<Option<String>> {
    let check_path = bin_path.to_path_buf();
    tokio::task::spawn_blocking(move || verify_pe_header(&check_path))
        .await
        .context("PE verification task panicked")??;

    let mut cmd = crate::process::silent_command(bin_path);
    cmd.arg(version_arg)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let output = tokio::time::timeout(Duration::from_secs(12), cmd.output())
        .await
        .context("Health check timed out")?
        .with_context(|| format!("Failed to spawn {}", bin_path.display()))?;

    if !output.status.success() {
        let err_txt = String::from_utf8_lossy(&output.stderr).trim().to_string();
        anyhow::bail!(
            "{}",
            if err_txt.is_empty() {
                "Health check exited with non-zero status".to_string()
            } else {
                err_txt
            }
        );
    }

    let text = String::from_utf8_lossy(&output.stdout);
    Ok(parse_version_line(kind, &text))
}

pub fn parse_version_line(kind: ManagedEngineKind, output: &str) -> Option<String> {
    let first_line = output.lines().next()?.trim();
    match kind {
        ManagedEngineKind::YtDlp => Some(first_line.to_string()),
        ManagedEngineKind::Aria2 => first_line.split_whitespace().last().map(String::from),
        ManagedEngineKind::Ffmpeg => {
            // Examples: "ffmpeg version 7.1-essentials_build-www.gyan.dev ..." or "ffmpeg version N-123456-g..."
            let raw = first_line.split_whitespace().nth(2).unwrap_or(first_line);
            let clean = if raw.starts_with("N-") {
                raw.split('-').take(2).collect::<Vec<_>>().join("-")
            } else {
                raw.split('-')
                    .next()
                    .unwrap_or(raw)
                    .trim_start_matches('n')
                    .to_string()
            };
            Some(clean)
        }
        ManagedEngineKind::Deno => {
            // Example: "deno 2.3.1 (stable, release, x86_64-pc-windows-msvc)"
            first_line.split_whitespace().nth(1).map(String::from)
        }
    }
}

/// Pure-Rust, Zip-Slip-safe and zip-bomb-bounded `.zip` extractor using `flate2`.
/// Supports Stored (method 0) and Deflate (method 8) entries and verifies CRC-32 checksums.
pub fn extract_zip_safely(
    zip_path: &Path,
    dest_dir: &Path,
    max_uncompressed_bytes: u64,
) -> Result<Vec<PathBuf>> {
    std::fs::create_dir_all(dest_dir)?;
    let mut file = File::open(zip_path)
        .with_context(|| format!("Failed to open archive {}", zip_path.display()))?;
    let file_len = file.metadata()?.len();
    if file_len < 22 {
        anyhow::bail!("Archive {} is truncated", zip_path.display());
    }

    // Locate End of Central Directory (EOCD) within trailing 64 KiB + 22 bytes.
    let search_len = file_len.min(65_557) as usize;
    file.seek(SeekFrom::Start(file_len - search_len as u64))?;
    let mut tail = vec![0_u8; search_len];
    file.read_exact(&mut tail)?;

    let eocd_pos = tail
        .windows(4)
        .rposition(|w| w == [0x50, 0x4b, 0x05, 0x06])
        .context("Invalid ZIP archive: missing End of Central Directory")?;
    if eocd_pos + 22 > tail.len() {
        anyhow::bail!("Truncated ZIP End of Central Directory");
    }
    let eocd = &tail[eocd_pos..];
    let disk_num = read_u16_le(&eocd[4..6]);
    let cd_disk = read_u16_le(&eocd[6..8]);
    if disk_num != 0 || cd_disk != 0 {
        anyhow::bail!("Multi-disk ZIP archives are not supported");
    }
    let total_entries_raw = read_u16_le(&eocd[10..12]);
    let cd_size_raw = read_u32_le(&eocd[12..16]);
    let cd_offset_raw = read_u32_le(&eocd[16..20]);
    if total_entries_raw == u16::MAX || cd_size_raw == u32::MAX || cd_offset_raw == u32::MAX {
        anyhow::bail!("ZIP64 archives are not supported");
    }
    let total_entries = total_entries_raw as usize;
    if total_entries > MAX_ZIP_ENTRIES {
        anyhow::bail!("ZIP archive exceeds maximum entry limit ({MAX_ZIP_ENTRIES})");
    }
    let cd_size = cd_size_raw as u64;
    let cd_offset = cd_offset_raw as u64;
    if cd_size > MAX_CENTRAL_DIR_BYTES {
        anyhow::bail!("ZIP central directory exceeds limit ({MAX_CENTRAL_DIR_BYTES} bytes)");
    }

    if cd_offset + cd_size > file_len {
        anyhow::bail!("Corrupted ZIP central directory bounds");
    }

    file.seek(SeekFrom::Start(cd_offset))?;
    let mut cd_buf = vec![0_u8; cd_size as usize];
    file.read_exact(&mut cd_buf)?;

    let mut extracted_files = Vec::new();
    let mut total_written: u64 = 0;
    let mut cursor = 0_usize;

    for _ in 0..total_entries {
        if cursor + 46 > cd_buf.len() || &cd_buf[cursor..cursor + 4] != b"PK\x01\x02" {
            anyhow::bail!("Invalid ZIP central directory header");
        }
        let hdr = &cd_buf[cursor..];
        let version_made_by = read_u16_le(&hdr[4..6]);
        let flags = read_u16_le(&hdr[8..10]);
        let method = read_u16_le(&hdr[10..12]);
        let expected_crc = read_u32_le(&hdr[16..20]);
        let comp_size = read_u32_le(&hdr[20..24]) as u64;
        let uncomp_size = read_u32_le(&hdr[24..28]) as u64;
        let name_len = read_u16_le(&hdr[28..30]) as usize;
        let extra_len = read_u16_le(&hdr[30..32]) as usize;
        let comment_len = read_u16_le(&hdr[32..34]) as usize;
        let external_attrs = read_u32_le(&hdr[38..42]);
        let local_offset = read_u32_le(&hdr[42..46]) as u64;

        let entry_end = cursor + 46 + name_len + extra_len + comment_len;
        if entry_end > cd_buf.len() {
            anyhow::bail!("Truncated ZIP central directory entry");
        }

        let raw_name = String::from_utf8_lossy(&hdr[46..46 + name_len]).to_string();
        cursor = entry_end;

        // Reject Unix symlinks (`S_IFLNK = 0o120000` in upper 16 bits when created on Unix).
        let made_by_os = version_made_by >> 8;
        let unix_mode = (external_attrs >> 16) & 0o170000;
        if made_by_os == 3 && unix_mode == 0o120000 {
            anyhow::bail!("Refusing symlink entry in ZIP archive: {raw_name}");
        }
        if (flags & 0x0001) != 0 {
            anyhow::bail!("Encrypted ZIP entries are not supported: {raw_name}");
        }

        let rel_path = sanitize_zip_rel_path(&raw_name)?;
        if raw_name.ends_with('/') || raw_name.ends_with('\\') {
            std::fs::create_dir_all(dest_dir.join(&rel_path))?;
            continue;
        }

        total_written = total_written
            .checked_add(uncomp_size)
            .context("ZIP uncompressed size overflow")?;
        if total_written > max_uncompressed_bytes {
            anyhow::bail!(
                "ZIP archive exceeds maximum uncompressed size limit ({max_uncompressed_bytes} bytes)"
            );
        }

        // Read local file header to find exact compressed payload start.
        file.seek(SeekFrom::Start(local_offset))?;
        let mut lfh = [0_u8; 30];
        file.read_exact(&mut lfh)?;
        if &lfh[0..4] != b"PK\x03\x04" {
            anyhow::bail!("Invalid ZIP local file header for {raw_name}");
        }
        let lfh_name_len = read_u16_le(&lfh[26..28]) as u64;
        let lfh_extra_len = read_u16_le(&lfh[28..30]) as u64;
        let data_start = local_offset + 30 + lfh_name_len + lfh_extra_len;
        if data_start + comp_size > file_len {
            anyhow::bail!("ZIP entry payload out of bounds: {raw_name}");
        }
        file.seek(SeekFrom::Start(data_start))?;

        let out_path = dest_dir.join(&rel_path);
        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let mut out_file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&out_path)?;

        let bounded = (&file).take(comp_size);
        let (written, actual_crc) = match method {
            0 => copy_with_crc(bounded, &mut out_file, uncomp_size)?,
            8 => {
                let decoder = DeflateDecoder::new(bounded);
                copy_with_crc(decoder, &mut out_file, uncomp_size)?
            }
            other => anyhow::bail!("Unsupported ZIP compression method {other} for {raw_name}"),
        };

        if written != uncomp_size {
            anyhow::bail!(
                "ZIP size mismatch for {raw_name}: expected {uncomp_size}, wrote {written}"
            );
        }
        if actual_crc != expected_crc {
            anyhow::bail!(
                "ZIP CRC-32 mismatch for {raw_name}: expected {expected_crc:#010x}, got {actual_crc:#010x}"
            );
        }
        extracted_files.push(out_path);
    }

    Ok(extracted_files)
}

fn sanitize_zip_rel_path(raw: &str) -> Result<PathBuf> {
    let normalized = raw.replace('\\', "/");
    let trimmed = normalized.trim_end_matches('/');
    if trimmed.is_empty() {
        return Ok(PathBuf::new());
    }
    if trimmed.starts_with('/') || trimmed.contains(':') {
        anyhow::bail!("Unsafe absolute/drive path in ZIP archive: {raw}");
    }
    let mut clean = PathBuf::new();
    for comp in Path::new(trimmed).components() {
        match comp {
            Component::Normal(seg) => clean.push(seg),
            _ => anyhow::bail!("Unsafe path traversal component in ZIP archive: {raw}"),
        }
    }
    if clean.as_os_str().is_empty() {
        anyhow::bail!("Empty path in ZIP archive");
    }
    Ok(clean)
}

fn copy_with_crc<R: Read, W: Write>(
    mut reader: R,
    writer: &mut W,
    max_bytes: u64,
) -> Result<(u64, u32)> {
    let mut crc = Crc::new();
    let mut buf = [0_u8; 32 * 1024];
    let mut total = 0_u64;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > max_bytes {
            anyhow::bail!("ZIP entry decompressed beyond declared size");
        }
        crc.update(&buf[..n]);
        writer.write_all(&buf[..n])?;
    }
    Ok((total, crc.sum()))
}

fn read_u16_le(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}

fn read_u32_le(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}
