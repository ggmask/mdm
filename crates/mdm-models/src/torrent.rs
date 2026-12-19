use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TorrentFileEntry {
    pub index: usize,
    pub path: String,
    pub size_bytes: u64,
    pub selected: bool,
    pub priority: u8,
    pub is_executable: bool,
    pub completed_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TorrentPreview {
    pub name: String,
    pub info_hash: Option<String>,
    pub source: String,
    pub is_torrent_file: bool,
    pub total_size: u64,
    pub files: Vec<TorrentFileEntry>,
    pub trackers: Vec<String>,
    pub executable_warnings: Vec<String>,
}

impl TorrentPreview {
    pub fn is_executable_name(path: &str) -> bool {
        // Strip trailing dots and spaces because Windows normalizes them away on execution.
        let normalized = path.trim_end_matches(['.', ' ']).to_ascii_lowercase();
        [
            ".exe",
            ".msi",
            ".msix",
            ".msixbundle",
            ".appx",
            ".appxbundle",
            ".bat",
            ".cmd",
            ".ps1",
            ".psm1",
            ".vbs",
            ".vbe",
            ".js",
            ".jse",
            ".wsf",
            ".wsh",
            ".scr",
            ".com",
            ".pif",
            ".hta",
            ".dll",
            ".sys",
            ".lnk",
            ".jar",
            ".reg",
            ".msc",
            ".cpl",
        ]
        .iter()
        .any(|ext| normalized.ends_with(ext))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewTorrentDownloadRequest {
    pub source: String,
    pub is_torrent_file: bool,
    pub name: Option<String>,
    pub save_dir: Option<PathBuf>,
    pub selected_file_indices: Vec<usize>,
    pub files: Vec<TorrentFileEntry>,
    pub max_download_bps: Option<u64>,
    pub max_upload_bps: Option<u64>,
    pub seed_ratio_limit: Option<f64>,
    pub seed_time_limit_mins: Option<u64>,
    pub auto_start: bool,
}
