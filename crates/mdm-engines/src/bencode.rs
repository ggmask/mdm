use std::collections::BTreeMap;
use std::path::{Component, Path};

use anyhow::{Context, Result};
use mdm_models::{TorrentFileEntry, TorrentPreview};

#[derive(Debug, Clone)]
enum BValue<'a> {
    Int(i64),
    Bytes(&'a [u8]),
    List(Vec<BValue<'a>>),
    Dict(BTreeMap<&'a [u8], BValue<'a>>, &'a [u8]),
}

const MAX_BENCODE_DEPTH: usize = 64;

/// Parses a local `.torrent` file (bencode) strictly to inspect files, total size,
/// trackers, real BitTorrent v1 SHA-1 `info_hash`, and executable warnings.
pub fn parse_torrent_file(bytes: &[u8], source: &str) -> Result<TorrentPreview> {
    let (val, rest) = parse_bvalue(bytes, 0).context("invalid bencode in .torrent file")?;
    if !rest.is_empty() {
        anyhow::bail!("torrent file contains {} trailing bytes", rest.len());
    }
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

    // BitTorrent v1 info_hash is the 20-byte SHA-1 digest of the bencoded `info` dict.
    let info_hash = hex::encode(sha1_digest(raw_info));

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
                    Some(BValue::Int(_)) => anyhow::bail!("torrent file length cannot be negative"),
                    _ => 0,
                };
                let path = match fd.get(b"path".as_slice()) {
                    Some(BValue::List(parts)) => {
                        let mut segs = Vec::with_capacity(parts.len());
                        for p in parts {
                            if let BValue::Bytes(b) = p {
                                let s = String::from_utf8_lossy(b);
                                validate_torrent_path_component(&s)?;
                                segs.push(s.into_owned());
                            }
                        }
                        if segs.is_empty() {
                            format!("file_{idx}")
                        } else {
                            segs.join("/")
                        }
                    }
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
        if *len < 0 {
            anyhow::bail!("torrent length cannot be negative");
        }
        let size = *len as u64;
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
        info_hash: Some(info_hash),
        source: source.to_string(),
        is_torrent_file: true,
        total_size,
        files,
        trackers,
        executable_warnings,
    })
}

fn validate_torrent_path_component(seg: &str) -> Result<()> {
    if seg.is_empty() || seg == "." || seg == ".." || seg.contains(['/', '\\', ':']) {
        anyhow::bail!("unsafe path component in torrent metadata: '{seg}'");
    }
    for comp in Path::new(seg).components() {
        if !matches!(comp, Component::Normal(_)) {
            anyhow::bail!("unsafe path component in torrent metadata: '{seg}'");
        }
    }
    Ok(())
}

pub fn parse_magnet_preview(magnet_uri: &str) -> TorrentPreview {
    let mut name = "Magnet Torrent".to_string();
    let mut info_hash = None;
    let mut trackers = Vec::new();

    if let Some((scheme, query)) = magnet_uri.trim().split_once('?')
        && scheme.eq_ignore_ascii_case("magnet:")
    {
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                let decoded = percent_decode(v);
                match k.to_ascii_lowercase().as_str() {
                    "dn" if !decoded.is_empty() => name = decoded,
                    "xt" => {
                        let lower = decoded.to_ascii_lowercase();
                        if let Some(hash) = lower.strip_prefix("urn:btih:") {
                            info_hash = Some(hash.to_string());
                        } else if let Some(hash) = lower.strip_prefix("urn:btmh:")
                            && info_hash.is_none()
                        {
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
            if num_str.is_empty()
                || num_str.starts_with('+')
                || num_str == "-0"
                || (num_str.len() > 1 && num_str.starts_with('0'))
                || (num_str.len() > 2 && num_str.starts_with("-0"))
            {
                anyhow::bail!("non-canonical bencode integer '{num_str}'");
            }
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
            let mut prev_key: Option<&[u8]> = None;
            while !rest.is_empty() && rest[0] != b'e' {
                let (k_val, after_k) = parse_bvalue(rest, depth + 1)?;
                let BValue::Bytes(k) = k_val else {
                    anyhow::bail!("dict key must be byte string");
                };
                if let Some(prev) = prev_key
                    && k <= prev
                {
                    anyhow::bail!("bencode dictionary keys must be strictly sorted and unique");
                }
                prev_key = Some(k);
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
            let len_str = std::str::from_utf8(&input[..colon])?;
            if len_str.len() > 1 && len_str.starts_with('0') {
                anyhow::bail!("non-canonical byte string length '{len_str}'");
            }
            let len: usize = len_str.parse()?;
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

/// Pure-Rust RFC 3174 SHA-1 digest used solely for BitTorrent v1 `info_hash`
/// computation (not for security signatures).
pub fn sha1_digest(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xEFCD_AB89;
    let mut h2: u32 = 0x98BA_DCFE;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xC3D2_E1F0;

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity(data.len() + 72);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0_u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0_u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_matches_rfc3174_vector() {
        assert_eq!(
            hex::encode(sha1_digest(b"abc")),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
    }

    #[test]
    fn bencode_rejects_non_canonical_and_trailing_bytes() {
        // Multi-file torrent with `..` traversal component in `info.files[0].path`.
        assert!(
            parse_torrent_file(
                b"d4:infod5:filesld6:lengthi1e4:pathl2:..eee4:name1:aee",
                "x"
            )
            .is_err()
        );
        assert!(parse_torrent_file(b"d4:infod6:lengthi+1e4:name1:aee", "x").is_err());
        assert!(parse_torrent_file(b"d4:infod6:lengthi1e4:name1:aeeX", "x").is_err());
        assert!(parse_torrent_file(b"d4:name1:a4:infod6:lengthi1e4:name1:aee", "x").is_err());
    }

    #[test]
    fn magnet_parser_is_case_insensitive() {
        let p = parse_magnet_preview(
            "MAGNET:?XT=URN:BTIH:0123456789ABCDEF0123456789ABCDEF01234567&DN=Test+File",
        );
        assert_eq!(p.name, "Test File");
        assert_eq!(
            p.info_hash.as_deref(),
            Some("0123456789abcdef0123456789abcdef01234567")
        );
    }
}
