use std::collections::BTreeMap;

use anyhow::{Context, Result};
use mdm_models::{TorrentFileEntry, TorrentPreview};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone)]
enum BValue<'a> {
    Int(i64),
    Bytes(&'a [u8]),
    List(Vec<BValue<'a>>),
    Dict(BTreeMap<&'a [u8], BValue<'a>>, &'a [u8]),
}

const MAX_BENCODE_DEPTH: usize = 64;

/// Parses a local `.torrent` file (bencode) to inspect files, total size, trackers,
/// and executable warnings BEFORE starting any download (PRD Section 8.3 & 8.5).
pub fn parse_torrent_file(bytes: &[u8], source: &str) -> Result<TorrentPreview> {
    let (val, _) = parse_bvalue(bytes, 0).context("invalid bencode in .torrent file")?;
    let BValue::Dict(root, _) = val else {
        anyhow::bail!("torrent root is not a bencode dictionary");
    };

    let mut trackers = Vec::new();
    if let Some(BValue::Bytes(announce)) = root.get(b"announce".as_slice()) {
        trackers.push(String::from_utf8_lossy(announce).to_string());
    }
    if let Some(BValue::List(tiers)) = root.get(b"announce-list".as_slice()) {
        for tier in tiers {
            if let BValue::List(urls) = tier {
                for u in urls {
                    if let BValue::Bytes(b) = u {
                        let s = String::from_utf8_lossy(b).to_string();
                        if !trackers.contains(&s) {
                            trackers.push(s);
                        }
                    }
                }
            }
        }
    }

    let info_val = root
        .get(b"info".as_slice())
        .context("torrent missing 'info' dictionary")?;
    let BValue::Dict(info, raw_info) = info_val else {
        anyhow::bail!("torrent 'info' is not a dictionary");
    };

    // Note: BitTorrent v1 uses SHA-1 for info_hash; we compute a short deterministic fingerprint
    // or SHA-256 preview tag if v2; aria2 computes exact BTIH internally when loaded.
    let mut hasher = Sha256::new();
    hasher.update(raw_info);
    let info_fingerprint = hex::encode(&hasher.finalize()[..20]);

    let name = info
        .get(b"name".as_slice())
        .and_then(|v| match v {
            BValue::Bytes(b) => Some(String::from_utf8_lossy(b).to_string()),
            _ => None,
        })
        .unwrap_or_else(|| "Unnamed Torrent".to_string());

    let mut files = Vec::new();
    let mut total_size = 0_u64;

    if let Some(BValue::List(file_list)) = info.get(b"files".as_slice()) {
        for (idx, item) in file_list.iter().enumerate() {
            if let BValue::Dict(fd, _) = item {
                let size = match fd.get(b"length".as_slice()) {
                    Some(BValue::Int(n)) if *n >= 0 => *n as u64,
                    _ => 0,
                };
                let path = match fd.get(b"path".as_slice()) {
                    Some(BValue::List(parts)) => parts
                        .iter()
                        .filter_map(|p| match p {
                            BValue::Bytes(b) => Some(String::from_utf8_lossy(b).to_string()),
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                        .join("/"),
                    _ => format!("file_{idx}"),
                };
                let is_executable = TorrentPreview::is_executable_name(&path);
                total_size = total_size.saturating_add(size);
                files.push(TorrentFileEntry {
                    index: idx + 1,
                    path,
                    size_bytes: size,
                    selected: true,
                    priority: 1,
                    is_executable,
                    completed_bytes: 0,
                });
            }
        }
    } else if let Some(BValue::Int(len)) = info.get(b"length".as_slice()) {
        let size = (*len).max(0) as u64;
        total_size = size;
        let is_executable = TorrentPreview::is_executable_name(&name);
        files.push(TorrentFileEntry {
            index: 1,
            path: name.clone(),
            size_bytes: size,
            selected: true,
            priority: 1,
            is_executable,
            completed_bytes: 0,
        });
    }

    let executable_warnings: Vec<String> = files
        .iter()
        .filter(|f| f.is_executable)
        .map(|f| f.path.clone())
        .collect();

    Ok(TorrentPreview {
        name,
        info_hash: Some(info_fingerprint),
        source: source.to_string(),
        is_torrent_file: true,
        total_size,
        files,
        trackers,
        executable_warnings,
    })
}

pub fn parse_magnet_preview(magnet_uri: &str) -> TorrentPreview {
    let mut name = "Magnet Torrent".to_string();
    let mut info_hash = None;
    let mut trackers = Vec::new();

    if let Some(query) = magnet_uri.split_once('?').map(|(_, q)| q) {
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                let decoded = percent_decode(v);
                match k {
                    "dn" if !decoded.is_empty() => name = decoded,
                    "xt" => {
                        if let Some(hash) = decoded.strip_prefix("urn:btih:") {
                            info_hash = Some(hash.to_string());
                        }
                    }
                    "tr" if !decoded.is_empty() => trackers.push(decoded),
                    _ => {}
                }
            }
        }
    }

    TorrentPreview {
        name,
        info_hash,
        source: magnet_uri.to_string(),
        is_torrent_file: false,
        total_size: 0,
        files: Vec::new(),
        trackers,
        executable_warnings: Vec::new(),
    }
}

fn percent_decode(s: &str) -> String {
    let replaced = s.replace('+', " ");
    crate::security::percent_decode_lossy(&replaced)
}

fn parse_bvalue(input: &[u8], depth: usize) -> Result<(BValue<'_>, &[u8])> {
    if depth > MAX_BENCODE_DEPTH {
        anyhow::bail!("bencode nesting exceeds maximum depth ({MAX_BENCODE_DEPTH})");
    }
    if input.is_empty() {
        anyhow::bail!("unexpected EOF");
    }
    match input[0] {
        b'i' => {
            let end = input
                .iter()
                .position(|&b| b == b'e')
                .context("unterminated integer")?;
            let num_str = std::str::from_utf8(&input[1..end])?;
            let num = num_str.parse::<i64>()?;
            Ok((BValue::Int(num), &input[end + 1..]))
        }
        b'l' => {
            let mut rest = &input[1..];
            let mut items = Vec::new();
            while !rest.is_empty() && rest[0] != b'e' {
                let (v, next) = parse_bvalue(rest, depth + 1)?;
                items.push(v);
                rest = next;
            }
            if rest.is_empty() {
                anyhow::bail!("unterminated list");
            }
            Ok((BValue::List(items), &rest[1..]))
        }
        b'd' => {
            let mut rest = &input[1..];
            let mut map = BTreeMap::new();
            while !rest.is_empty() && rest[0] != b'e' {
                let (k_val, after_k) = parse_bvalue(rest, depth + 1)?;
                let BValue::Bytes(k) = k_val else {
                    anyhow::bail!("dict key must be byte string");
                };
                let (v, next) = parse_bvalue(after_k, depth + 1)?;
                map.insert(k, v);
                rest = next;
            }
            if rest.is_empty() {
                anyhow::bail!("unterminated dict");
            }
            let consumed = input.len() - (rest.len() - 1);
            Ok((BValue::Dict(map, &input[..consumed]), &rest[1..]))
        }
        b'0'..=b'9' => {
            let colon = input
                .iter()
                .position(|&b| b == b':')
                .context("missing colon in byte string")?;
            let len: usize = std::str::from_utf8(&input[..colon])?.parse()?;
            let start = colon + 1;
            let end = start
                .checked_add(len)
                .context("byte string length overflow")?;
            if end > input.len() {
                anyhow::bail!("byte string exceeds input length");
            }
            Ok((BValue::Bytes(&input[start..end]), &input[end..]))
        }
        other => anyhow::bail!("unexpected bencode byte {other}"),
    }
}
