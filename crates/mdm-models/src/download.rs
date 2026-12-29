use std::collections::BTreeMap;
use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{ErrorCategory, StructuredError};

pub type DownloadId = String;

pub fn new_download_id() -> DownloadId {
    Uuid::new_v4().to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadEngineKind {
    Http,
    Video,
    Torrent,
}

impl DownloadEngineKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Http => "HTTP",
            Self::Video => "Video (yt-dlp)",
            Self::Torrent => "Torrent (aria2)",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Video => "video",
            Self::Torrent => "torrent",
        }
    }

    pub fn from_str_lossy(value: &str) -> Self {
        match value.to_ascii_lowercase().as_str() {
            "video" => Self::Video,
            "torrent" => Self::Torrent,
            _ => Self::Http,
        }
    }
}

/// All lifecycle states defined in PRD Section 9.2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadState {
    Pending,
    Queued,
    Extracting,
    Preparing,
    Downloading,
    Pausing,
    Paused,
    Resuming,
    Verifying,
    PostProcessing,
    Completed,
    Failed,
    Cancelled,
}

impl DownloadState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Queued => "queued",
            Self::Extracting => "extracting",
            Self::Preparing => "preparing",
            Self::Downloading => "downloading",
            Self::Pausing => "pausing",
            Self::Paused => "paused",
            Self::Resuming => "resuming",
            Self::Verifying => "verifying",
            Self::PostProcessing => "post_processing",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn from_str_lossy(value: &str) -> Self {
        match value {
            "pending" => Self::Pending,
            "queued" => Self::Queued,
            "extracting" => Self::Extracting,
            "preparing" => Self::Preparing,
            "downloading" => Self::Downloading,
            "pausing" => Self::Pausing,
            "paused" => Self::Paused,
            "resuming" => Self::Resuming,
            "verifying" => Self::Verifying,
            "post_processing" => Self::PostProcessing,
            "completed" => Self::Completed,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            _ => Self::Failed,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => "Pending",
            Self::Queued => "Queued",
            Self::Extracting => "Extracting",
            Self::Preparing => "Preparing",
            Self::Downloading => "Downloading",
            Self::Pausing => "Pausing",
            Self::Paused => "Paused",
            Self::Resuming => "Resuming",
            Self::Verifying => "Verifying",
            Self::PostProcessing => "Post-processing",
            Self::Completed => "Completed",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
        }
    }

    pub fn is_active(self) -> bool {
        matches!(
            self,
            Self::Extracting
                | Self::Preparing
                | Self::Downloading
                | Self::Pausing
                | Self::Resuming
                | Self::Verifying
                | Self::PostProcessing
        )
    }

    /// Terminal for active engine work (`Completed` or `Cancelled`).
    /// Users may still explicitly re-queue a `Cancelled` task via `can_retry()`.
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Cancelled)
    }

    pub fn can_pause(self) -> bool {
        matches!(
            self,
            Self::Queued | Self::Extracting | Self::Preparing | Self::Downloading | Self::Resuming
        )
    }

    pub fn can_resume(self) -> bool {
        matches!(self, Self::Paused | Self::Pending | Self::Queued)
    }

    pub fn can_retry(self) -> bool {
        matches!(self, Self::Failed | Self::Cancelled)
    }

    pub fn can_cancel(self) -> bool {
        !matches!(self, Self::Completed | Self::Cancelled)
    }

    /// Validates allowed state machine transitions (PRD Section 9.2).
    pub fn can_transition_to(self, next: Self) -> bool {
        if self == next {
            return true;
        }
        match self {
            Self::Pending => matches!(
                next,
                Self::Queued
                    | Self::Extracting
                    | Self::Preparing
                    | Self::Downloading
                    | Self::Paused
                    | Self::Failed
                    | Self::Cancelled
            ),
            Self::Queued => matches!(
                next,
                Self::Extracting
                    | Self::Preparing
                    | Self::Downloading
                    | Self::Paused
                    | Self::Failed
                    | Self::Cancelled
            ),
            Self::Extracting => matches!(
                next,
                Self::Preparing
                    | Self::Downloading
                    | Self::Pausing
                    | Self::Paused
                    | Self::Failed
                    | Self::Cancelled
            ),
            Self::Preparing => matches!(
                next,
                Self::Downloading
                    | Self::Pausing
                    | Self::Paused
                    | Self::Verifying
                    | Self::Failed
                    | Self::Cancelled
            ),
            Self::Downloading => matches!(
                next,
                Self::Pausing
                    | Self::Paused
                    | Self::Verifying
                    | Self::PostProcessing
                    | Self::Completed
                    | Self::Failed
                    | Self::Cancelled
            ),
            Self::Pausing => matches!(
                next,
                Self::Paused | Self::Failed | Self::Cancelled | Self::Completed
            ),
            Self::Paused => matches!(
                next,
                Self::Queued
                    | Self::Resuming
                    | Self::Preparing
                    | Self::Downloading
                    | Self::Cancelled
                    | Self::Failed
            ),
            Self::Resuming => matches!(
                next,
                Self::Preparing
                    | Self::Downloading
                    | Self::Pausing
                    | Self::Paused
                    | Self::Failed
                    | Self::Cancelled
            ),
            Self::Verifying => matches!(
                next,
                Self::PostProcessing | Self::Completed | Self::Failed | Self::Cancelled
            ),
            Self::PostProcessing => {
                matches!(next, Self::Completed | Self::Failed | Self::Cancelled)
            }
            Self::Completed => false,
            Self::Failed => matches!(
                next,
                Self::Pending | Self::Queued | Self::Resuming | Self::Preparing | Self::Cancelled
            ),
            Self::Cancelled => matches!(next, Self::Pending | Self::Queued),
        }
    }

    pub fn transition_to(&mut self, next: Self) -> Result<(), StructuredError> {
        if self.can_transition_to(next) {
            *self = next;
            Ok(())
        } else {
            Err(StructuredError::new(
                ErrorCategory::InvalidStateTransition,
                format!(
                    "Cannot transition task from {} to {}.",
                    self.label(),
                    next.label()
                ),
                format!("Invalid state transition {:?} -> {:?}", self, next),
                "Wait for the current operation to settle before retrying.",
                false,
            ))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    Low = 1,
    Normal = 2,
    High = 3,
    Critical = 4,
}

impl Priority {
    pub fn as_i32(self) -> i32 {
        self as i32
    }

    pub fn from_i32(value: i32) -> Self {
        match value {
            1 => Self::Low,
            3 => Self::High,
            4 => Self::Critical,
            _ => Self::Normal,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Normal => "Normal",
            Self::High => "High",
            Self::Critical => "Critical",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileCategory {
    Videos,
    Audio,
    Images,
    Documents,
    Archives,
    Software,
    Torrents,
    Others,
}

impl FileCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Videos => "videos",
            Self::Audio => "audio",
            Self::Images => "images",
            Self::Documents => "documents",
            Self::Archives => "archives",
            Self::Software => "software",
            Self::Torrents => "torrents",
            Self::Others => "others",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Videos => "Videos",
            Self::Audio => "Audio",
            Self::Images => "Images",
            Self::Documents => "Documents",
            Self::Archives => "Archives",
            Self::Software => "Software",
            Self::Torrents => "Torrents",
            Self::Others => "Others",
        }
    }

    pub fn all() -> &'static [Self] {
        &[
            Self::Videos,
            Self::Audio,
            Self::Images,
            Self::Documents,
            Self::Archives,
            Self::Software,
            Self::Torrents,
            Self::Others,
        ]
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "videos" => Self::Videos,
            "audio" => Self::Audio,
            "images" => Self::Images,
            "documents" => Self::Documents,
            "archives" => Self::Archives,
            "software" => Self::Software,
            "torrents" => Self::Torrents,
            _ => Self::Others,
        }
    }

    pub fn detect(engine: DownloadEngineKind, filename: &str) -> Self {
        Self::detect_with_rules(&[], engine, filename)
    }

    pub fn detect_with_rules(
        rules: &[crate::settings::CategoryRule],
        engine: DownloadEngineKind,
        filename: &str,
    ) -> Self {
        if engine == DownloadEngineKind::Torrent {
            return Self::Torrents;
        }
        let ext = std::path::Path::new(filename)
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .trim_start_matches('.')
            .to_ascii_lowercase();
        if !ext.is_empty() {
            for rule in rules {
                if rule
                    .extensions
                    .iter()
                    .any(|e| e.trim().trim_start_matches('.').eq_ignore_ascii_case(&ext))
                {
                    return rule.category;
                }
            }
        }
        match ext.as_str() {
            "mp4" | "mkv" | "webm" | "avi" | "mov" | "flv" | "wmv" | "m4v" => Self::Videos,
            "mp3" | "m4a" | "wav" | "flac" | "ogg" | "opus" | "aac" | "wma" => Self::Audio,
            "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp" | "svg" | "ico" => Self::Images,
            "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "csv" | "md" => {
                Self::Documents
            }
            "zip" | "7z" | "rar" | "tar" | "gz" | "bz2" | "xz" | "zst" => Self::Archives,
            "exe" | "msi" | "msix" | "appx" | "bat" | "cmd" | "ps1" | "iso" => Self::Software,
            "torrent" => Self::Torrents,
            _ if engine == DownloadEngineKind::Video => Self::Videos,
            _ => Self::Others,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChecksumAlgorithm {
    Md5,
    Sha1,
    Sha256,
}

impl ChecksumAlgorithm {
    pub fn label(self) -> &'static str {
        match self {
            Self::Md5 => "MD5",
            Self::Sha1 => "SHA-1",
            Self::Sha256 => "SHA-256",
        }
    }

    /// Detects the hash algorithm from a hex digest string (`32` = MD5, `40` = SHA-1, `64` = SHA-256).
    pub fn detect_from_hex(raw: &str) -> Option<Self> {
        let clean = raw
            .trim()
            .strip_prefix("sha256:")
            .or_else(|| raw.trim().strip_prefix("SHA256:"))
            .or_else(|| raw.trim().strip_prefix("sha1:"))
            .or_else(|| raw.trim().strip_prefix("SHA1:"))
            .or_else(|| raw.trim().strip_prefix("md5:"))
            .or_else(|| raw.trim().strip_prefix("MD5:"))
            .unwrap_or(raw.trim());
        if !clean.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        match clean.len() {
            32 => Some(Self::Md5),
            40 => Some(Self::Sha1),
            64 => Some(Self::Sha256),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadTask {
    pub id: DownloadId,
    pub name: String,
    pub url: String,
    pub engine: DownloadEngineKind,
    pub status: DownloadState,
    pub category: FileCategory,
    pub save_dir: PathBuf,
    pub file_path: PathBuf,
    pub total_size: Option<u64>,
    pub downloaded_size: u64,
    pub speed_bps: u64,
    pub average_speed_bps: u64,
    pub upload_speed_bps: u64,
    pub uploaded_size: u64,
    pub eta_seconds: Option<u64>,
    pub connections: u16,
    pub max_speed_bps: Option<u64>,
    pub priority: Priority,
    pub retry_count: u32,
    pub max_retries: u32,
    pub checksum_sha256: Option<String>,
    pub checksum_verified: Option<bool>,
    pub file_missing: bool,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub trashed: bool,
    #[serde(default)]
    pub mirrors: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub completed_at: Option<DateTime<Utc>>,
    pub error: Option<StructuredError>,
    pub metadata: EngineMetadata,
}

impl DownloadTask {
    pub fn progress_fraction(&self) -> f32 {
        match self.total_size {
            Some(total) if total > 0 => {
                (self.downloaded_size as f64 / total as f64).clamp(0.0, 1.0) as f32
            }
            _ if self.status == DownloadState::Completed => 1.0,
            _ => 0.0,
        }
    }

    pub fn partial_path(&self) -> PathBuf {
        if let EngineMetadata::Http(ref http) = self.metadata
            && !http.use_partial_extension
        {
            return self.file_path.clone();
        }
        let mut p = self.file_path.as_os_str().to_os_string();
        p.push(".mdm-partial");
        PathBuf::from(p)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SegmentState {
    Pending,
    Downloading,
    Paused,
    Completed,
    Failed,
}

impl SegmentState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Downloading => "downloading",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Failed => "failed",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "downloading" => Self::Downloading,
            "paused" => Self::Paused,
            "completed" => Self::Completed,
            "failed" => Self::Failed,
            _ => Self::Pending,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadSegment {
    pub id: i64,
    pub task_id: DownloadId,
    pub segment_index: u16,
    pub start_byte: u64,
    pub end_byte: u64,
    pub downloaded_bytes: u64,
    pub state: SegmentState,
}

impl DownloadSegment {
    pub fn total_bytes(&self) -> u64 {
        if self.end_byte < self.start_byte {
            return 0;
        }
        self.end_byte
            .saturating_sub(self.start_byte)
            .saturating_add(1)
    }

    pub fn progress_fraction(&self) -> f32 {
        let total = self.total_bytes();
        if total == 0 {
            0.0
        } else {
            (self.downloaded_bytes as f64 / total as f64).clamp(0.0, 1.0) as f32
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EngineMetadata {
    Http(HttpTaskMetadata),
    Video(VideoTaskMetadata),
    Torrent(TorrentTaskMetadata),
}

impl Default for EngineMetadata {
    fn default() -> Self {
        Self::Http(HttpTaskMetadata::default())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HttpTaskMetadata {
    pub custom_headers: BTreeMap<String, String>,
    pub user_agent: Option<String>,
    pub referer: Option<String>,
    /// DPAPI-encrypted cookie string reference or runtime-only token (never exported in plain text).
    pub cookies_protected: Option<String>,
    pub auth_username: Option<String>,
    /// DPAPI-encrypted password blob (base64).
    pub auth_password_protected: Option<String>,
    /// DPAPI-encrypted Authorization header value (base64).
    pub auth_header_protected: Option<String>,
    pub proxy_url: Option<String>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub accept_ranges: bool,
    pub content_type: Option<String>,
    pub requested_connections: u16,
    pub connect_timeout_secs: Option<u64>,
    pub read_timeout_secs: Option<u64>,
    pub auto_extract_archive: bool,
    #[serde(default = "default_true_http")]
    pub use_partial_extension: bool,
    #[serde(default)]
    pub http_version: Option<crate::settings::HttpVersionMode>,
    #[serde(default)]
    pub preserve_server_timestamp: Option<bool>,
    #[serde(default)]
    pub mirrors: Vec<String>,
}

impl Default for HttpTaskMetadata {
    fn default() -> Self {
        Self {
            custom_headers: BTreeMap::new(),
            user_agent: None,
            referer: None,
            cookies_protected: None,
            auth_username: None,
            auth_password_protected: None,
            auth_header_protected: None,
            proxy_url: None,
            etag: None,
            last_modified: None,
            accept_ranges: false,
            content_type: None,
            requested_connections: 0,
            connect_timeout_secs: None,
            read_timeout_secs: None,
            auto_extract_archive: false,
            use_partial_extension: true,
            http_version: None,
            preserve_server_timestamp: None,
            mirrors: Vec::new(),
        }
    }
}

fn default_true_http() -> bool {
    true
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VideoTaskMetadata {
    pub quality_label: String,
    #[serde(default)]
    pub quality_preset: Option<crate::video::VideoQualityPreset>,
    pub format_id: Option<String>,
    pub output_format: String,
    pub audio_only: bool,
    pub audio_format: Option<String>,
    pub audio_bitrate_kbps: Option<u32>,
    pub embed_subtitles: bool,
    pub external_subtitles: bool,
    pub auto_subtitles: bool,
    pub subtitle_lang: String,
    pub embed_thumbnail: bool,
    pub embed_metadata: bool,
    pub embed_chapters: bool,
    pub playlist_title: Option<String>,
    pub playlist_index: Option<u32>,
    pub playlist_items_spec: Option<String>,
    pub uploader: Option<String>,
    pub duration_secs: Option<u64>,
    pub thumbnail_url: Option<String>,
    pub cookies_from_browser: Option<String>,
    pub cookies_file_path: Option<String>,
    pub custom_headers: BTreeMap<String, String>,
    pub child_pid: Option<u32>,
    #[serde(default)]
    pub duplicate_policy: Option<crate::settings::DuplicatePolicy>,
    #[serde(default)]
    pub sponsorblock: crate::settings::SponsorBlockMode,
    #[serde(default)]
    pub preferred_codec: crate::settings::PreferredVideoCodec,
    #[serde(default)]
    pub section_start: Option<String>,
    #[serde(default)]
    pub section_end: Option<String>,
    #[serde(default)]
    pub remux_to_mp4: bool,
    #[serde(default)]
    pub remove_after_remux: bool,
    #[serde(default)]
    pub number_playlist_videos: bool,
    #[serde(default)]
    pub accelerate_http: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TorrentTaskMetadata {
    pub aria2_gid: Option<String>,
    pub info_hash: Option<String>,
    pub torrent_file_path: Option<String>,
    pub selected_file_indices: Vec<usize>,
    pub files: Vec<crate::torrent::TorrentFileEntry>,
    pub seed_ratio_limit: Option<f64>,
    pub seed_time_limit_mins: Option<u64>,
    pub seeding_enabled: bool,
    pub is_seeding: bool,
    pub peers: u32,
    pub seeds: u32,
    pub ratio: f64,
    pub max_upload_bps: Option<u64>,
    pub trackers: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewHttpDownloadRequest {
    pub url: String,
    pub filename: Option<String>,
    pub save_dir: Option<PathBuf>,
    pub connections: Option<u16>,
    pub priority: Priority,
    pub max_speed_bps: Option<u64>,
    pub checksum_sha256: Option<String>,
    pub custom_headers: BTreeMap<String, String>,
    pub user_agent: Option<String>,
    pub referer: Option<String>,
    pub cookies: Option<String>,
    pub auth_username: Option<String>,
    pub auth_password: Option<String>,
    pub auth_header: Option<String>,
    pub proxy_url: Option<String>,
    pub auto_start: bool,
    pub auto_extract_archive: bool,
    #[serde(default)]
    pub duplicate_override: Option<crate::settings::DuplicatePolicy>,
    #[serde(default)]
    pub mirrors: Vec<String>,
}

impl NewHttpDownloadRequest {
    pub fn simple(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            filename: None,
            save_dir: None,
            connections: None,
            priority: Priority::Normal,
            max_speed_bps: None,
            checksum_sha256: None,
            custom_headers: BTreeMap::new(),
            user_agent: None,
            referer: None,
            cookies: None,
            auth_username: None,
            auth_password: None,
            auth_header: None,
            proxy_url: None,
            auto_start: true,
            auto_extract_archive: false,
            duplicate_override: None,
            mirrors: Vec::new(),
        }
    }
}
