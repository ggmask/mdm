use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use reqwest::{Client, redirect};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::security::{SafeDnsResolver, validate_url};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrabScope {
    SameHost,
    SameDomain,
    SubPath,
    Any,
}

impl GrabScope {
    pub fn label(self) -> &'static str {
        match self {
            Self::SameHost => "Same host",
            Self::SameDomain => "Same domain",
            Self::SubPath => "Same path prefix",
            Self::Any => "Any host (depth limited)",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GrabberConfig {
    pub start_url: String,
    pub max_depth: u32,
    pub max_pages: u32,
    pub scope: GrabScope,
    pub extensions: Vec<String>,
    pub include_embedded: bool,
    pub exclude_substrings: Vec<String>,
    pub allow_local_targets: bool,
}

impl Default for GrabberConfig {
    fn default() -> Self {
        Self {
            start_url: String::new(),
            max_depth: 2,
            max_pages: 100,
            scope: GrabScope::SameHost,
            extensions: vec![
                "zip".into(),
                "7z".into(),
                "rar".into(),
                "tar".into(),
                "gz".into(),
                "pdf".into(),
                "mp4".into(),
                "mkv".into(),
                "mp3".into(),
                "png".into(),
                "jpg".into(),
            ],
            include_embedded: true,
            exclude_substrings: vec!["logout".into(), "signout".into()],
            allow_local_targets: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GrabbedItem {
    pub url: String,
    pub filename: String,
    pub extension: String,
    pub selected: bool,
}

/// Safe, SSRF-protected BFS Site Grabber using `SafeDnsResolver`.
pub async fn crawl_site(
    cfg: &GrabberConfig,
    cancel: CancellationToken,
) -> Result<Vec<GrabbedItem>, String> {
    let (start, _) =
        validate_url(&cfg.start_url, false, cfg.allow_local_targets).map_err(|e| e.message)?;

    let mut builder = Client::builder()
        .redirect(redirect::Policy::limited(5))
        .connect_timeout(Duration::from_secs(12))
        .timeout(Duration::from_secs(20))
        .user_agent("MaskDownloadManager/1.3 (SiteGrabber)");
    if !cfg.allow_local_targets {
        builder = builder.dns_resolver(Arc::new(SafeDnsResolver));
    }
    let client = builder
        .build()
        .map_err(|e| format!("Client build failed: {e}"))?;

    let exts: HashSet<String> = cfg
        .extensions
        .iter()
        .map(|s| s.trim().trim_start_matches('.').to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();

    let mut visited = HashSet::new();
    let mut found_urls = HashSet::new();
    let mut items = Vec::new();
    let mut queue = VecDeque::new();
    queue.push_back((start.clone(), 0_u32));
    visited.insert(strip_fragment(&start));

    let mut pages_fetched = 0_u32;
    while let Some((page_url, depth)) = queue.pop_front() {
        if cancel.is_cancelled() || pages_fetched >= cfg.max_pages {
            break;
        }
        pages_fetched += 1;

        let Ok(resp) = client.get(page_url.clone()).send().await else {
            continue;
        };
        if !resp.status().is_success() {
            continue;
        }
        let ct = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !ct.contains("html") {
            continue;
        }
        let Ok(body) = resp.text().await else {
            continue;
        };
        let limited_body = if body.len() > 2 * 1024 * 1024 {
            &body[..2 * 1024 * 1024]
        } else {
            &body
        };

        let links = extract_links(limited_body, cfg.include_embedded);
        for raw_link in links {
            let Ok(resolved) = page_url.join(&raw_link) else {
                continue;
            };
            if !matches!(resolved.scheme(), "http" | "https") {
                continue;
            }
            let full = resolved.to_string();
            if cfg.exclude_substrings.iter().any(|sub| {
                !sub.is_empty()
                    && full
                        .to_ascii_lowercase()
                        .contains(&sub.to_ascii_lowercase())
            }) {
                continue;
            }
            if validate_url(&full, false, cfg.allow_local_targets).is_err() {
                continue;
            }

            let ext = url_extension(&resolved);
            let is_match = if exts.is_empty() {
                !ext.is_empty()
                    && !matches!(
                        ext.as_str(),
                        "html" | "htm" | "php" | "asp" | "aspx" | "js" | "css"
                    )
            } else {
                !ext.is_empty() && exts.contains(&ext)
            };

            if is_match {
                let norm = strip_fragment(&resolved);
                if found_urls.insert(norm.clone()) {
                    let filename = resolved
                        .path_segments()
                        .and_then(|mut s| s.next_back())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("download")
                        .to_string();
                    items.push(GrabbedItem {
                        url: norm,
                        filename,
                        extension: ext,
                        selected: true,
                    });
                }
            } else if depth < cfg.max_depth && in_scope(&start, &resolved, cfg.scope) {
                let norm = strip_fragment(&resolved);
                if visited.insert(norm) {
                    queue.push_back((resolved, depth + 1));
                }
            }
        }
    }

    Ok(items)
}

fn strip_fragment(url: &Url) -> String {
    let mut u = url.clone();
    u.set_fragment(None);
    u.to_string()
}

fn url_extension(url: &Url) -> String {
    url.path()
        .rsplit('/')
        .next()
        .and_then(|f| f.rsplit_once('.'))
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default()
}

fn in_scope(start: &Url, candidate: &Url, scope: GrabScope) -> bool {
    match scope {
        GrabScope::Any => true,
        GrabScope::SameHost => start.host_str() == candidate.host_str(),
        GrabScope::SameDomain => match (start.host_str(), candidate.host_str()) {
            (Some(a), Some(b)) => registrable_suffix(a) == registrable_suffix(b),
            _ => false,
        },
        GrabScope::SubPath => {
            start.host_str() == candidate.host_str()
                && candidate
                    .path()
                    .starts_with(start.path().rsplit_once('/').map(|(p, _)| p).unwrap_or("/"))
        }
    }
}

fn registrable_suffix(host: &str) -> String {
    let parts: Vec<&str> = host.trim_end_matches('.').split('.').collect();
    if parts.len() >= 2 {
        format!("{}.{}", parts[parts.len() - 2], parts[parts.len() - 1]).to_ascii_lowercase()
    } else {
        host.to_ascii_lowercase()
    }
}

/// Pure-Rust HTML attribute link extractor (`href`, and optionally `src`).
pub fn extract_links(html: &str, include_embedded: bool) -> Vec<String> {
    let mut out = Vec::new();
    let lower = html.to_ascii_lowercase();
    let attrs: &[&str] = if include_embedded {
        &["href=", "src="]
    } else {
        &["href="]
    };

    for attr in attrs {
        let mut search_from = 0_usize;
        while let Some(rel) = lower[search_from..].find(attr) {
            let val_start = search_from + rel + attr.len();
            let rest = &html[val_start..];
            let trimmed_start = rest.len() - rest.trim_start().len();
            let slice = &rest[trimmed_start..];
            let (value, consumed) = if let Some(after_q) = slice.strip_prefix('"') {
                match after_q.find('"') {
                    Some(end) => (&after_q[..end], end + 2),
                    None => break,
                }
            } else if let Some(after_q) = slice.strip_prefix('\'') {
                match after_q.find('\'') {
                    Some(end) => (&after_q[..end], end + 2),
                    None => break,
                }
            } else {
                let end = slice
                    .find(|c: char| c.is_whitespace() || c == '>' || c == '"')
                    .unwrap_or(slice.len());
                (&slice[..end], end)
            };
            let v = value.trim();
            if !v.is_empty()
                && !v.starts_with('#')
                && !v.to_ascii_lowercase().starts_with("javascript:")
                && !v.to_ascii_lowercase().starts_with("mailto:")
                && !v.to_ascii_lowercase().starts_with("data:")
            {
                out.push(v.to_string());
            }
            search_from = val_start + trimmed_start + consumed;
            if search_from >= html.len() {
                break;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_href_and_src_links() {
        let html = r#"<a href="/files/app.zip">dl</a><img src='https://cdn.example.com/a.png'><a href="javascript:void(0)">x</a>"#;
        let links = extract_links(html, true);
        assert!(links.contains(&"/files/app.zip".to_string()));
        assert!(links.contains(&"https://cdn.example.com/a.png".to_string()));
        assert!(!links.iter().any(|l| l.starts_with("javascript:")));
    }
}
