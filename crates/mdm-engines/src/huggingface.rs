use std::sync::Arc;
use std::time::Duration;

use reqwest::header::AUTHORIZATION;
use reqwest::{Client, redirect};
use serde::{Deserialize, Serialize};

use crate::security::{SafeDnsResolver, validate_url};

pub const DEFAULT_HF_ENDPOINT: &str = "https://huggingface.co";
pub const MIRROR_HF_ENDPOINT: &str = "https://hf-mirror.com";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HfFileEntry {
    pub rfilename: String,
    pub size: Option<u64>,
    pub sha256: Option<String>,
    pub download_url: String,
    pub selected: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HfModelSummary {
    pub id: String,
    pub downloads: u64,
    pub likes: u64,
    pub gated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HfRepoDetails {
    pub id: String,
    pub files: Vec<HfFileEntry>,
}

/// Parses `owner/repo` or a full Hugging Face URL (`https://huggingface.co/owner/repo/...`).
pub fn parse_repo_id(input: &str) -> Option<String> {
    let t = input.trim();
    if t.is_empty() {
        return None;
    }
    let path = if t.starts_with("http://") || t.starts_with("https://") {
        let u = url::Url::parse(t).ok()?;
        let segs: Vec<&str> = u.path_segments()?.filter(|s| !s.is_empty()).collect();
        if segs.len() >= 2 {
            let start = if segs[0] == "datasets" { 1 } else { 0 };
            if segs.len() >= start + 2 {
                format!("{}/{}", segs[start], segs[start + 1])
            } else {
                return None;
            }
        } else {
            return None;
        }
    } else {
        t.trim_matches('/').to_string()
    };
    let (owner, name) = path.split_once('/')?;
    if owner.is_empty() || name.is_empty() || name.contains('/') {
        return None;
    }
    Some(format!("{owner}/{name}"))
}

fn effective_endpoint(configured: &str) -> String {
    let trimmed = configured.trim().trim_end_matches('/');
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    if let Ok(env_ep) = std::env::var("HF_ENDPOINT")
        && !env_ep.trim().is_empty()
    {
        return env_ep.trim().trim_end_matches('/').to_string();
    }
    DEFAULT_HF_ENDPOINT.to_string()
}

fn build_hf_client() -> Result<Client, String> {
    Client::builder()
        .redirect(redirect::Policy::limited(5))
        .dns_resolver(Arc::new(SafeDnsResolver))
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(30))
        .user_agent("MaskDownloadManager/1.3 (HuggingFace)")
        .build()
        .map_err(|e| format!("Failed building HF client: {e}"))
}

/// Searches public Hugging Face models by keyword.
pub async fn search_models(
    query: &str,
    endpoint: &str,
    token: Option<&str>,
) -> Result<Vec<HfModelSummary>, String> {
    let base = effective_endpoint(endpoint);
    let url = format!(
        "{base}/api/models?search={}&limit=20&sort=downloads&direction=-1",
        encode_query(query)
    );
    validate_url(&url, false, false).map_err(|e| e.message)?;
    let client = build_hf_client()?;
    let mut req = client.get(&url);
    if let Some(tok) = token.filter(|s| !s.trim().is_empty()) {
        req = req.header(AUTHORIZATION, format!("Bearer {}", tok.trim()));
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("HF search failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Hugging Face API returned HTTP {}.", resp.status()));
    }
    let raw: Vec<serde_json::Value> = resp
        .json()
        .await
        .map_err(|e| format!("Invalid HF JSON: {e}"))?;
    Ok(raw
        .into_iter()
        .filter_map(|v| {
            Some(HfModelSummary {
                id: v.get("id")?.as_str()?.to_string(),
                downloads: v.get("downloads").and_then(|d| d.as_u64()).unwrap_or(0),
                likes: v.get("likes").and_then(|d| d.as_u64()).unwrap_or(0),
                gated: v.get("gated").and_then(|g| g.as_bool()).unwrap_or(false),
            })
        })
        .collect())
}

/// Lists all files (with sizes & LFS SHA-256 digests) inside a Hugging Face model repository.
pub async fn fetch_model_files(
    repo_input: &str,
    endpoint: &str,
    token: Option<&str>,
) -> Result<HfRepoDetails, String> {
    let repo_id = parse_repo_id(repo_input).ok_or_else(|| {
        "Enter a valid Hugging Face repo id like 'owner/model' or URL.".to_string()
    })?;
    let base = effective_endpoint(endpoint);
    let url = format!("{base}/api/models/{repo_id}?blobs=true");
    validate_url(&url, false, false).map_err(|e| e.message)?;
    let client = build_hf_client()?;
    let mut req = client.get(&url);
    if let Some(tok) = token.filter(|s| !s.trim().is_empty()) {
        req = req.header(AUTHORIZATION, format!("Bearer {}", tok.trim()));
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("HF repo lookup failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!(
            "Hugging Face API returned HTTP {} for {repo_id}.",
            resp.status()
        ));
    }
    let json: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("Invalid HF repo JSON: {e}"))?;
    let siblings = json
        .get("siblings")
        .and_then(|s| s.as_array())
        .ok_or_else(|| "No files found in repository response.".to_string())?;

    let mut files = Vec::new();
    let mut auto_selected_gguf = false;
    for sib in siblings {
        let Some(name) = sib.get("rfilename").and_then(|r| r.as_str()) else {
            continue;
        };
        let size = sib.get("size").and_then(|s| s.as_u64()).or_else(|| {
            sib.get("lfs")
                .and_then(|l| l.get("size"))
                .and_then(|s| s.as_u64())
        });
        let sha256 = sib
            .get("lfs")
            .and_then(|l| l.get("sha256"))
            .and_then(|s| s.as_str())
            .map(String::from);
        let lower = name.to_ascii_lowercase();
        let selected = if lower.ends_with(".gguf") {
            if !auto_selected_gguf && lower.contains("q4_k_m") {
                auto_selected_gguf = true;
                true
            } else {
                false
            }
        } else {
            matches!(
                lower.as_str(),
                "config.json" | "tokenizer.json" | "tokenizer_config.json"
            )
        };
        let download_url = format!("{base}/{repo_id}/resolve/main/{name}?download=true");
        files.push(HfFileEntry {
            rfilename: name.to_string(),
            size,
            sha256,
            download_url,
            selected,
        });
    }

    Ok(HfRepoDetails { id: repo_id, files })
}

fn encode_query(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.trim().bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_repo_ids_and_urls() {
        assert_eq!(
            parse_repo_id("Qwen/Qwen3-8B").as_deref(),
            Some("Qwen/Qwen3-8B")
        );
        assert_eq!(
            parse_repo_id("https://huggingface.co/Qwen/Qwen3-8B/tree/main").as_deref(),
            Some("Qwen/Qwen3-8B")
        );
        assert_eq!(parse_repo_id("invalid"), None);
    }
}
