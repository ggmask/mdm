use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use flate2::read::DeflateDecoder;
use reqwest::header::RANGE;
use reqwest::{Client, redirect};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::security::{SafeDnsResolver, sanitize_filename, validate_url};

const SIG_LOCAL: u32 = 0x0403_4b50;
const SIG_CENTRAL: u32 = 0x0201_4b50;
const SIG_END: u32 = 0x0605_4b50;
const SIG_ZIP64_END: u32 = 0x0606_4b50;
const SIG_ZIP64_LOCATOR: u32 = 0x0706_4b50;

const END_LEN: usize = 22;
const LOCATOR_LEN: usize = 20;
const CENTRAL_LEN: usize = 46;
const LOCAL_LEN: usize = 30;
const TAIL_LEN: u64 = (END_LEN + 0xFFFF + LOCATOR_LEN + 56) as u64;
const MAX_DIR_BYTES: u64 = 16 * 1024 * 1024;
const MAX_EXTRACT_BYTES: u64 = 4 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteZipEntry {
    pub name: String,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub method: u16,
    pub flags: u16,
    pub header_offset: u64,
    pub is_dir: bool,
}

impl RemoteZipEntry {
    pub fn encrypted(&self) -> bool {
        self.flags & 1 != 0 || self.method == 99
    }

    pub fn can_extract(&self) -> bool {
        !self.is_dir && !self.encrypted() && matches!(self.method, 0 | 8)
    }
}

fn build_range_client(allow_local_targets: bool) -> Result<Client, String> {
    let mut builder = Client::builder()
        .redirect(redirect::Policy::limited(10))
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(60));
    if !allow_local_targets {
        builder = builder.dns_resolver(Arc::new(SafeDnsResolver));
    }
    builder
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))
}

async fn fetch_range(
    client: &Client,
    url: &Url,
    start: u64,
    end_inclusive: u64,
) -> Result<Vec<u8>, String> {
    let resp = client
        .get(url.clone())
        .header(RANGE, format!("bytes={start}-{end_inclusive}"))
        .send()
        .await
        .map_err(|e| format!("Range request failed: {e}"))?;
    if !resp.status().is_success() && resp.status().as_u16() != 206 {
        return Err(format!(
            "Server returned HTTP {} for range request.",
            resp.status()
        ));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("Failed reading range body: {e}"))?;
    Ok(bytes.to_vec())
}

async fn probe_total_size(client: &Client, url: &Url) -> Result<u64, String> {
    let head = client.head(url.clone()).send().await;
    if let Ok(r) = head
        && r.status().is_success()
        && let Some(len) = r
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok())
        && len > 0
    {
        return Ok(len);
    }
    let probe = client
        .get(url.clone())
        .header(RANGE, "bytes=0-0")
        .send()
        .await
        .map_err(|e| format!("Probe failed: {e}"))?;
    if probe.status().as_u16() != 206 {
        return Err(
            "Server does not support HTTP byte-range requests (required for remote ZIP peek)."
                .into(),
        );
    }
    let cr = probe
        .headers()
        .get(reqwest::header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| "Missing Content-Range header.".to_string())?;
    let (_, total_str) = cr
        .rsplit_once('/')
        .ok_or_else(|| "Malformed Content-Range header.".to_string())?;
    total_str
        .trim()
        .parse::<u64>()
        .map_err(|_| "Remote ZIP size is unknown.".to_string())
}

/// Lists entries inside a remote HTTP/HTTPS ZIP archive using only byte-range requests.
pub async fn list_remote_zip(
    raw_url: &str,
    allow_local_targets: bool,
) -> Result<Vec<RemoteZipEntry>, String> {
    let (url, _) = validate_url(raw_url, false, allow_local_targets).map_err(|e| e.message)?;
    let client = build_range_client(allow_local_targets)?;
    let total = probe_total_size(&client, &url).await?;
    if total < END_LEN as u64 {
        return Err("Remote file is too small to be a valid ZIP archive.".into());
    }

    let read_len = total.min(TAIL_LEN);
    let tail_start = total - read_len;
    let tail = fetch_range(&client, &url, tail_start, total - 1).await?;

    let (cd_offset, cd_len) = find_central_directory(&tail, tail_start, &client, &url).await?;
    if cd_len > MAX_DIR_BYTES {
        return Err("ZIP central directory exceeds the 16 MiB safety cap.".into());
    }
    let cd_bytes =
        if cd_offset >= tail_start && cd_offset + cd_len <= tail_start + tail.len() as u64 {
            let rel = (cd_offset - tail_start) as usize;
            tail[rel..rel + cd_len as usize].to_vec()
        } else {
            fetch_range(&client, &url, cd_offset, cd_offset + cd_len - 1).await?
        };

    parse_central_directory(&cd_bytes)
}

/// Extracts a single non-encrypted entry from a remote ZIP archive directly into `dest_dir`.
pub async fn extract_remote_zip_entry(
    raw_url: &str,
    entry: &RemoteZipEntry,
    dest_dir: &Path,
    allow_local_targets: bool,
) -> Result<std::path::PathBuf, String> {
    if !entry.can_extract() {
        return Err("Entry cannot be extracted remotely (directory, encrypted, or unsupported compression method).".into());
    }
    if entry.uncompressed_size > MAX_EXTRACT_BYTES {
        return Err("Entry exceeds the 4 GiB remote extraction safety cap.".into());
    }
    let (url, _) = validate_url(raw_url, false, allow_local_targets).map_err(|e| e.message)?;
    let client = build_range_client(allow_local_targets)?;

    // Fetch local header to compute exact payload offset.
    let lh_end = entry.header_offset + LOCAL_LEN as u64 - 1;
    let lh = fetch_range(&client, &url, entry.header_offset, lh_end).await?;
    if lh.len() < LOCAL_LEN || read_u32(&lh, 0) != SIG_LOCAL {
        return Err("Invalid local file header in remote ZIP.".into());
    }
    let name_len = read_u16(&lh, 26) as u64;
    let extra_len = read_u16(&lh, 28) as u64;
    let data_start = entry.header_offset + LOCAL_LEN as u64 + name_len + extra_len;
    let data_end = data_start
        .checked_add(entry.compressed_size)
        .ok_or_else(|| "Compressed size overflow.".to_string())?;
    let payload = if entry.compressed_size == 0 {
        Vec::new()
    } else {
        fetch_range(&client, &url, data_start, data_end - 1).await?
    };

    let base_name = entry
        .name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("extracted_file");
    let safe_name = sanitize_filename(base_name);
    std::fs::create_dir_all(dest_dir).map_err(|e| format!("Failed creating output dir: {e}"))?;
    let dest_path = dest_dir.join(safe_name);

    let mut out =
        File::create(&dest_path).map_err(|e| format!("Failed creating output file: {e}"))?;
    match entry.method {
        0 => out
            .write_all(&payload)
            .map_err(|e| format!("Write failed: {e}"))?,
        8 => {
            let mut decoder = DeflateDecoder::new(io::Cursor::new(payload));
            let mut copied: u64 = 0;
            let mut buf = [0_u8; 64 * 1024];
            loop {
                let n = decoder
                    .read(&mut buf)
                    .map_err(|e| format!("Deflate decode failed: {e}"))?;
                if n == 0 {
                    break;
                }
                copied = copied.saturating_add(n as u64);
                if copied > MAX_EXTRACT_BYTES {
                    return Err("Decompressed data exceeded safety limit.".into());
                }
                out.write_all(&buf[..n])
                    .map_err(|e| format!("Write failed: {e}"))?;
            }
        }
        m => return Err(format!("Unsupported compression method {m}.")),
    }
    Ok(dest_path)
}

async fn find_central_directory(
    tail: &[u8],
    tail_start: u64,
    client: &Client,
    url: &Url,
) -> Result<(u64, u64), String> {
    if tail.len() < END_LEN {
        return Err("ZIP end-of-central-directory record not found.".into());
    }
    let mut eocd_pos = None;
    let max_pos = tail.len() - END_LEN;
    for i in (0..=max_pos).rev() {
        if read_u32(tail, i) == SIG_END {
            let comment_len = read_u16(tail, i + 20) as usize;
            if i + END_LEN + comment_len == tail.len() {
                eocd_pos = Some(i);
                break;
            }
        }
    }
    let pos =
        eocd_pos.ok_or_else(|| "File does not appear to be a valid ZIP archive.".to_string())?;
    let disk_no = read_u16(tail, pos + 4);
    let cd_disk = read_u16(tail, pos + 6);
    if disk_no != 0 || cd_disk != 0 {
        return Err("Multi-disk / split ZIP archives are not supported for remote peek.".into());
    }
    let cd_size_32 = read_u32(tail, pos + 12);
    let cd_off_32 = read_u32(tail, pos + 16);

    if cd_off_32 == u32::MAX || cd_size_32 == u32::MAX {
        if pos < LOCATOR_LEN {
            return Err("ZIP64 locator missing.".into());
        }
        let loc_pos = pos - LOCATOR_LEN;
        if read_u32(tail, loc_pos) != SIG_ZIP64_LOCATOR {
            return Err("Invalid ZIP64 locator signature.".into());
        }
        let z64_off = read_u64(tail, loc_pos + 8);
        let z64 = if z64_off >= tail_start && z64_off + 56 <= tail_start + tail.len() as u64 {
            let rel = (z64_off - tail_start) as usize;
            tail[rel..rel + 56].to_vec()
        } else {
            fetch_range(client, url, z64_off, z64_off + 55).await?
        };
        if z64.len() < 56 || read_u32(&z64, 0) != SIG_ZIP64_END {
            return Err("Invalid ZIP64 EOCD record.".into());
        }
        Ok((read_u64(&z64, 48), read_u64(&z64, 40)))
    } else {
        Ok((u64::from(cd_off_32), u64::from(cd_size_32)))
    }
}

fn parse_central_directory(cd: &[u8]) -> Result<Vec<RemoteZipEntry>, String> {
    let mut entries = Vec::new();
    let mut off = 0_usize;
    while off + CENTRAL_LEN <= cd.len() {
        if read_u32(cd, off) != SIG_CENTRAL {
            break;
        }
        let flags = read_u16(cd, off + 8);
        let method = read_u16(cd, off + 10);
        let mut comp = u64::from(read_u32(cd, off + 20));
        let mut uncomp = u64::from(read_u32(cd, off + 24));
        let name_len = read_u16(cd, off + 28) as usize;
        let extra_len = read_u16(cd, off + 30) as usize;
        let comment_len = read_u16(cd, off + 32) as usize;
        let mut header_off = u64::from(read_u32(cd, off + 42));

        let name_start = off + CENTRAL_LEN;
        let extra_start = name_start + name_len;
        let next = extra_start + extra_len + comment_len;
        if next > cd.len() {
            break;
        }
        let name = String::from_utf8_lossy(&cd[name_start..extra_start]).to_string();

        // Parse ZIP64 extra field if needed.
        if comp == u32::MAX as u64 || uncomp == u32::MAX as u64 || header_off == u32::MAX as u64 {
            let extra = &cd[extra_start..extra_start + extra_len];
            let mut ep = 0_usize;
            while ep + 4 <= extra.len() {
                let tag = read_u16(extra, ep);
                let sz = read_u16(extra, ep + 2) as usize;
                ep += 4;
                if tag == 0x0001 && ep + sz <= extra.len() {
                    let mut p = ep;
                    if uncomp == u32::MAX as u64 && p + 8 <= ep + sz {
                        uncomp = read_u64(extra, p);
                        p += 8;
                    }
                    if comp == u32::MAX as u64 && p + 8 <= ep + sz {
                        comp = read_u64(extra, p);
                        p += 8;
                    }
                    if header_off == u32::MAX as u64 && p + 8 <= ep + sz {
                        header_off = read_u64(extra, p);
                    }
                    break;
                }
                ep += sz;
            }
        }

        entries.push(RemoteZipEntry {
            is_dir: name.ends_with('/'),
            name,
            compressed_size: comp,
            uncompressed_size: uncomp,
            method,
            flags,
            header_offset: header_off,
        });
        if entries.len() >= 100_000 {
            break;
        }
        off = next;
    }
    Ok(entries)
}

fn read_u16(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}
fn read_u32(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}
fn read_u64(b: &[u8], i: usize) -> u64 {
    u64::from_le_bytes([
        b[i],
        b[i + 1],
        b[i + 2],
        b[i + 3],
        b[i + 4],
        b[i + 5],
        b[i + 6],
        b[i + 7],
    ])
}
