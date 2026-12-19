use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Component, Path, PathBuf};
use std::pin::Pin;

use mdm_models::{DuplicatePolicy, StructuredError};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use url::Url;

const WINDOWS_RESERVED_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UrlKind {
    Http,
    Https,
    Ftp,
    Magnet,
}

/// Validates external URL schemes and blocks unsafe local/private targets unless
/// `allow_local_targets` is explicitly enabled (used only in local test harnesses).
pub fn validate_url(
    raw_url: &str,
    allow_ftp: bool,
    allow_local_targets: bool,
) -> Result<(Url, UrlKind), StructuredError> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return Err(StructuredError::invalid_url("URL cannot be empty."));
    }

    if trimmed.to_ascii_lowercase().starts_with("magnet:?") {
        let parsed = Url::parse(trimmed)
            .map_err(|e| StructuredError::invalid_url(format!("Malformed magnet URI: {e}")))?;
        return Ok((parsed, UrlKind::Magnet));
    }

    let parsed = Url::parse(trimmed)
        .map_err(|e| StructuredError::invalid_url(format!("URL parse error: {e}")))?;

    let kind = match parsed.scheme().to_ascii_lowercase().as_str() {
        "http" => UrlKind::Http,
        "https" => UrlKind::Https,
        "ftp" if allow_ftp => UrlKind::Ftp,
        other => {
            return Err(StructuredError::invalid_url(format!(
                "Unsupported URL scheme '{other}'."
            )));
        }
    };

    let host = parsed
        .host_str()
        .ok_or_else(|| StructuredError::invalid_url("URL is missing a host."))?;

    if !allow_local_targets {
        validate_host_safety(host)?;
    }

    Ok((parsed, kind))
}

pub fn validate_redirect_url(url: &Url, allow_local_targets: bool) -> Result<(), StructuredError> {
    let scheme = url.scheme().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(StructuredError::security_violation(format!(
            "Redirect to unsupported scheme '{scheme}' blocked."
        )));
    }
    if !allow_local_targets {
        let host = url
            .host_str()
            .ok_or_else(|| StructuredError::security_violation("Redirect URL missing host."))?;
        validate_host_safety(host)?;
    }
    Ok(())
}

fn validate_host_safety(host: &str) -> Result<(), StructuredError> {
    // Strip brackets and trailing DNS root dots so `localhost.` / `metadata.google.internal.`
    // cannot bypass hostname checks.
    let clean = host
        .trim_matches(|c| c == '[' || c == ']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if clean.is_empty()
        || clean == "localhost"
        || clean.ends_with(".localhost")
        || clean.ends_with(".local")
        || clean == "metadata.google.internal"
        || clean == "metadata.goog"
        || clean == "instance-data"
    {
        return Err(StructuredError::security_violation(format!(
            "Access to local/metadata host '{clean}' is blocked."
        )));
    }
    if let Ok(ip) = clean.parse::<IpAddr>()
        && is_non_public_ip(ip)
    {
        return Err(StructuredError::security_violation(format!(
            "Access to private/loopback IP '{ip}' is blocked."
        )));
    }
    Ok(())
}

/// DNS resolver that validates resolved IP addresses against SSRF private/loopback/link-local
/// ranges and pins the verified addresses to prevent DNS rebinding attacks.
#[derive(Debug, Default)]
pub struct SafeDnsResolver;

impl Resolve for SafeDnsResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            validate_host_safety(&host)
                .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { Box::new(e) })?;
            let resolved: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await
                .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { Box::new(e) })?
                .collect();
            if resolved.is_empty() {
                return Err(Box::new(StructuredError::network_unavailable(format!(
                    "DNS lookup returned no addresses for '{host}'."
                )))
                    as Box<dyn std::error::Error + Send + Sync>);
            }
            for addr in &resolved {
                if is_non_public_ip(addr.ip()) {
                    return Err(Box::new(StructuredError::security_violation(format!(
                        "DNS resolution for '{host}' returned non-public IP '{}' (SSRF blocked).",
                        addr.ip()
                    )))
                        as Box<dyn std::error::Error + Send + Sync>);
                }
            }
            // Prefer IPv4 over IPv6 when both are returned so NAT64 networks do not stall
            // on oversized post-quantum TLS 1.3 ClientHello packets when IPv4 is available.
            let mut sorted = resolved;
            sorted.sort_by_key(|a| a.is_ipv6());
            let iter: Addrs = Box::new(sorted.into_iter());
            Ok(iter)
        }) as Pin<Box<dyn std::future::Future<Output = Result<Addrs, _>> + Send>>
    }
}

pub fn is_non_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_non_public_v4(v4),
        IpAddr::V6(v6) => is_non_public_v6(v6),
    }
}

fn is_non_public_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_unspecified()
        || ip.is_multicast()
        || o[0] == 0 // 0.0.0.0/8 "This network"
        || (o[0] == 100 && (o[1] & 0b1100_0000) == 64) // 100.64.0.0/10 CGNAT
        || (o[0] == 192 && o[1] == 0 && o[2] == 0) // 192.0.0.0/24 IETF protocol assignments
        || (o[0] == 192 && o[1] == 0 && o[2] == 2) // 192.0.2.0/24 TEST-NET-1
        || (o[0] == 198 && (o[1] == 18 || o[1] == 19)) // 198.18.0.0/15 benchmarking
        || (o[0] == 198 && o[1] == 51 && o[2] == 100) // 198.51.100.0/24 TEST-NET-2
        || (o[0] == 203 && o[1] == 0 && o[2] == 113) // 203.0.113.0/24 TEST-NET-3
        || o[0] >= 240 // 240.0.0.0/4 reserved
}

fn is_non_public_v6(ip: Ipv6Addr) -> bool {
    if let Some(mapped) = ip.to_ipv4_mapped() {
        return is_non_public_v4(mapped);
    }
    let s = ip.segments();
    // RFC 6052 well-known NAT64 prefix (`64:ff9b::/96`) embeds an IPv4 address in the
    // trailing 32 bits. Validate the embedded IPv4 so NAT64 ISP connections work while
    // still blocking loopback, private, link-local, and cloud-metadata targets.
    if s[0] == 0x0064 && s[1] == 0xff9b && s[2] == 0 && s[3] == 0 && s[4] == 0 && s[5] == 0 {
        let embedded = Ipv4Addr::from((u32::from(s[6]) << 16) | u32::from(s[7]));
        return is_non_public_v4(embedded);
    }
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (s[0] & 0xfe00) == 0xfc00 // ULA fc00::/7
        || (s[0] & 0xffc0) == 0xfe80 // Link-local fe80::/10
        || (s[0] == 0 && s[1] == 0 && s[2] == 0 && s[3] == 0 && s[4] == 0 && s[5] == 0) // ::/96 IPv4-compatible
        || s[0] == 0x2002 // 2002::/16 6to4
        || (s[0] == 0x2001 && s[1] == 0x0000) // 2001::/32 Teredo
        || (s[0] == 0x2001 && s[1] == 0x0db8) // 2001:db8::/32 documentation
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut idx = max_bytes;
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    &s[..idx]
}

/// Sanitizes remote or user-supplied filenames to prevent path traversal,
/// illegal Windows characters, UTF-8 byte overflows, and reserved device names.
pub fn sanitize_filename(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw).trim();

    let mut cleaned: String = base
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();

    cleaned = cleaned.trim_matches(|c| c == '.' || c == ' ').to_string();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        cleaned = "download.bin".to_string();
    }

    let stem = cleaned
        .split('.')
        .next()
        .unwrap_or(&cleaned)
        .to_ascii_uppercase();
    if WINDOWS_RESERVED_NAMES.contains(&stem.as_str()) {
        cleaned = format!("_{cleaned}");
    }

    const MAX_BYTES: usize = 200;
    if cleaned.len() > MAX_BYTES {
        if let Some((name, ext)) = cleaned.rsplit_once('.')
            && ext.len() < 40
        {
            let max_stem = MAX_BYTES.saturating_sub(ext.len() + 1);
            let truncated = truncate_utf8_bytes(name, max_stem).trim_end_matches(['.', ' ']);
            let safe_stem = if truncated.is_empty() {
                "file"
            } else {
                truncated
            };
            cleaned = format!("{safe_stem}.{ext}");
        } else {
            cleaned = truncate_utf8_bytes(&cleaned, MAX_BYTES)
                .trim_end_matches(['.', ' '])
                .to_string();
        }
    }

    if cleaned.is_empty() {
        "download.bin".to_string()
    } else {
        cleaned
    }
}

/// Resolves a destination path safely inside `save_dir`, handling duplicate policies.
pub fn resolve_safe_destination(
    save_dir: &Path,
    raw_filename: &str,
    duplicate_policy: DuplicatePolicy,
) -> Result<PathBuf, StructuredError> {
    let safe_name = sanitize_filename(raw_filename);
    let rel = Path::new(&safe_name);
    for comp in rel.components() {
        if !matches!(comp, Component::Normal(_)) {
            return Err(StructuredError::security_violation(
                "Filename contains unsafe path components.",
            ));
        }
    }

    let mut candidate = save_dir.join(&safe_name);
    if !candidate.exists() {
        return Ok(candidate);
    }

    match duplicate_policy {
        DuplicatePolicy::Overwrite => Ok(candidate),
        DuplicatePolicy::Skip => Err(StructuredError::new(
            mdm_models::ErrorCategory::FileIntegrityFailure,
            format!("File '{}' already exists.", candidate.display()),
            "Duplicate policy is set to skip existing files.",
            "Rename the output file or change duplicate handling in Settings.",
            false,
        )),
        DuplicatePolicy::Ask => Err(StructuredError::new(
            mdm_models::ErrorCategory::DuplicateConflict,
            format!("File '{}' already exists.", candidate.display()),
            candidate.to_string_lossy().to_string(),
            "Choose Auto-Rename, Overwrite, or Cancel.",
            false,
        )),
        DuplicatePolicy::AutoRename => {
            let path_obj = Path::new(&safe_name);
            let stem = path_obj
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("download");
            let ext = path_obj.extension().and_then(|s| s.to_str());
            for idx in 1..10_000 {
                let suffix = format!(" ({idx})");
                let max_stem =
                    200_usize.saturating_sub(suffix.len() + ext.map_or(0, |e| e.len() + 1));
                let trimmed_stem = truncate_utf8_bytes(stem, max_stem);
                let next_name = match ext {
                    Some(e) if !e.is_empty() => format!("{trimmed_stem}{suffix}.{e}"),
                    _ => format!("{trimmed_stem}{suffix}"),
                };
                candidate = save_dir.join(next_name);
                if !candidate.exists() {
                    return Ok(candidate);
                }
            }
            Ok(save_dir.join(format!("{}.bin", uuid::Uuid::new_v4())))
        }
    }
}

/// Applies a user-configured filename template (`{filename}`, `{ext}`, `{category}`, `{date}`)
/// in a single pass so values cannot trigger double-substitution, and sanitizes the result.
pub fn apply_filename_template(template: &str, raw_filename: &str, category_label: &str) -> String {
    let clean_raw = sanitize_filename(raw_filename);
    let trimmed_tpl = template.trim();
    if trimmed_tpl.is_empty() || trimmed_tpl == "{filename}.{ext}" {
        return clean_raw;
    }
    let path_obj = Path::new(&clean_raw);
    let stem = path_obj
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("download");
    let ext = path_obj.extension().and_then(|s| s.to_str()).unwrap_or("");
    let date = chrono::Local::now().format("%Y-%m-%d").to_string();

    let mut out = String::with_capacity(trimmed_tpl.len() + clean_raw.len());
    let mut rest = trimmed_tpl;
    while let Some(pos) = rest.find('{') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos..];
        if let Some(end) = after.find('}') {
            let token = &after[..=end];
            match token {
                "{filename}" => out.push_str(stem),
                "{category}" => out.push_str(category_label),
                "{date}" => out.push_str(&date),
                "{ext}" => {
                    if ext.is_empty() && out.ends_with('.') {
                        out.pop();
                    } else {
                        out.push_str(ext);
                    }
                }
                _ => out.push_str(token),
            }
            rest = &after[end + 1..];
        } else {
            out.push_str(after);
            rest = "";
        }
    }
    out.push_str(rest);

    sanitize_filename(&out)
}

/// Splits a header value on `;` outside double quotes so quoted semicolons are preserved.
fn split_header_params(header_val: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut in_quotes = false;
    let mut escaped = false;
    let mut start = 0;
    for (idx, ch) in header_val.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_quotes => escaped = true,
            '"' => in_quotes = !in_quotes,
            ';' if !in_quotes => {
                parts.push(header_val[start..idx].trim());
                start = idx + 1;
            }
            _ => {}
        }
    }
    parts.push(header_val[start..].trim());
    parts
}

fn unquote_header_value(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(inner) = trimmed.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\'
                && let Some(next) = chars.next()
            {
                out.push(next);
            } else {
                out.push(c);
            }
        }
        out
    } else {
        trimmed.trim_matches('\'').to_string()
    }
}

pub fn parse_content_disposition_filename(header_val: &str) -> Option<String> {
    let parts = split_header_params(header_val);
    for trimmed in &parts {
        if let Some((k, rest)) = trimmed.split_once('=')
            && k.trim().eq_ignore_ascii_case("filename*")
        {
            let rest = rest.trim().trim_matches('"');
            // RFC 5987 format: charset'lang'value (split strictly twice so '' inside filename survives).
            let mut segs = rest.splitn(3, '\'');
            let val = match (segs.next(), segs.next(), segs.next()) {
                (Some(_), Some(_), Some(v)) => v,
                _ => rest,
            };
            let decoded = percent_decode_lossy(val);
            if !decoded.is_empty() {
                return Some(sanitize_filename(&decoded));
            }
        }
    }
    for trimmed in &parts {
        if let Some((k, rest)) = trimmed.split_once('=')
            && k.trim().eq_ignore_ascii_case("filename")
        {
            let val = unquote_header_value(rest);
            if !val.is_empty() {
                return Some(sanitize_filename(&val));
            }
        }
    }
    None
}

pub fn percent_decode_lossy(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            )
        {
            out.push(((h << 4) | l) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

pub fn infer_filename_from_url(url: &Url, content_type: Option<&str>) -> String {
    let candidate = url
        .path_segments()
        .and_then(|mut segs| segs.next_back())
        .filter(|s| !s.is_empty())
        .map(percent_decode_lossy)
        .unwrap_or_else(|| "download".to_string());

    let mut clean = sanitize_filename(&candidate);
    if !clean.contains('.')
        && let Some(ct) = content_type
    {
        let mime_only = ct.split(';').next().unwrap_or("").trim();
        if let Some(exts) = mime_guess::get_mime_extensions_str(mime_only)
            && let Some(first) = exts.first()
        {
            clean = format!("{clean}.{first}");
        }
    }
    clean
}

/// Redacts sensitive query parameters and header secrets before writing logs or diagnostic exports.
pub fn redact_url_for_logs(raw: &str) -> String {
    let Ok(mut parsed) = Url::parse(raw) else {
        return raw.to_string();
    };
    if !parsed.username().is_empty() || parsed.password().is_some() {
        let _ = parsed.set_username("REDACTED");
        let _ = parsed.set_password(Some("REDACTED"));
    }
    let sensitive_keys = [
        "token",
        "access_token",
        "auth",
        "bearer",
        "jwt",
        "session",
        "key",
        "api_key",
        "apikey",
        "secret",
        "sig",
        "signature",
        "expires",
        "password",
        "passwd",
        "cookie",
        "x-amz-signature",
        "x-amz-security-token",
        "awsaccesskeyid",
    ];
    let pairs: Vec<(String, String)> = parsed
        .query_pairs()
        .map(|(k, v)| {
            let kl = k.to_ascii_lowercase();
            if sensitive_keys.iter().any(|s| kl.contains(s)) {
                (k.into_owned(), "REDACTED".to_string())
            } else {
                (k.into_owned(), v.into_owned())
            }
        })
        .collect();
    if !pairs.is_empty() {
        parsed.query_pairs_mut().clear().extend_pairs(pairs);
    }
    parsed.to_string()
}

pub fn redact_sensitive_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let lower = line.to_ascii_lowercase();
        if lower.contains("authorization:")
            || lower.contains("cookie:")
            || lower.contains("set-cookie:")
            || lower.contains("proxy-authorization:")
            || lower.contains("x-api-key:")
            || lower.contains("x-auth-token:")
            || lower.contains("bearer ")
            || lower.contains("rpc-secret")
            || lower.contains("--password")
            || lower.contains("--cookies")
            || lower.contains("--all-proxy")
        {
            out.push_str("[REDACTED SENSITIVE LINE]\n");
            continue;
        }
        // Scrub any embedded URLs containing userinfo or sensitive query parameters.
        let mut first = true;
        for token in line.split_whitespace() {
            if !first {
                out.push(' ');
            }
            first = false;
            if token.starts_with("http://")
                || token.starts_with("https://")
                || token.starts_with("ftp://")
                || token.starts_with("socks5://")
            {
                out.push_str(&redact_url_for_logs(token));
            } else {
                out.push_str(token);
            }
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nat64_validates_embedded_ipv4_address() {
        // GitHub API public IPv4 (20.207.73.85) via NAT64 must be allowed.
        let public_nat64: IpAddr = "64:ff9b::14cf:4955".parse().unwrap();
        assert!(!is_non_public_ip(public_nat64));

        // Loopback, private, and cloud metadata via NAT64 must remain blocked.
        let loopback_nat64: IpAddr = "64:ff9b::7f00:1".parse().unwrap();
        let private_nat64: IpAddr = "64:ff9b::a00:1".parse().unwrap();
        let metadata_nat64: IpAddr = "64:ff9b::a9fe:a9fe".parse().unwrap();
        assert!(is_non_public_ip(loopback_nat64));
        assert!(is_non_public_ip(private_nat64));
        assert!(is_non_public_ip(metadata_nat64));
    }
}
