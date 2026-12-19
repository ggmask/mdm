use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::download::FileCategory;
use crate::video::{AudioOutputFormat, VideoOutputFormat, VideoQualityPreset};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    Dark,
    Light,
    System,
}

impl ThemeMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
            Self::System => "System",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccentColor {
    Cyan,
    Indigo,
    Emerald,
    Amber,
    Rose,
}

impl AccentColor {
    pub fn label(self) -> &'static str {
        match self {
            Self::Cyan => "Cyan",
            Self::Indigo => "Indigo",
            Self::Emerald => "Emerald",
            Self::Amber => "Amber",
            Self::Rose => "Rose",
        }
    }

    pub fn rgb(self) -> [u8; 3] {
        match self {
            Self::Cyan => [34, 211, 238],
            Self::Indigo => [99, 102, 241],
            Self::Emerald => [16, 185, 129],
            Self::Amber => [245, 158, 11],
            Self::Rose => [244, 63, 94],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CategoryRule {
    pub category: FileCategory,
    pub directory: PathBuf,
    pub extensions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeneralSettings {
    pub start_minimized: bool,
    pub minimize_to_tray: bool,
    pub start_with_windows: bool,
    pub language: String,
    pub default_download_dir: PathBuf,
    pub confirm_before_download: bool,
    pub confirm_before_exit_with_active: bool,
    pub notifications_enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadSettings {
    pub default_connections: u16,
    pub max_simultaneous_downloads: usize,
    pub max_simultaneous_video: usize,
    pub max_simultaneous_torrent: usize,
    pub max_concurrent_connections: usize,
    pub default_category: FileCategory,
    pub auto_categorize: bool,
    pub auto_retry: bool,
    pub max_retries: u32,
    pub retry_delay_secs: u64,
    pub filename_template: String,
    pub use_mdm_partial_extension: bool,
    pub duplicate_policy: DuplicatePolicy,
    pub verify_tls: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DuplicatePolicy {
    AutoRename,
    Ask,
    Skip,
    Overwrite,
}

impl DuplicatePolicy {
    pub fn label(self) -> &'static str {
        match self {
            Self::AutoRename => "Auto-rename (file (1).ext)",
            Self::Ask => "Warn / Confirm",
            Self::Skip => "Skip duplicate",
            Self::Overwrite => "Overwrite existing",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoSettings {
    pub default_quality: VideoQualityPreset,
    pub default_video_format: VideoOutputFormat,
    pub default_audio_format: AudioOutputFormat,
    pub default_audio_bitrate_kbps: u32,
    pub download_subtitles_by_default: bool,
    pub subtitle_language: String,
    pub embed_thumbnail: bool,
    pub embed_metadata: bool,
    pub organize_playlists_in_folders: bool,
    pub extra_ytdlp_args: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TorrentSettings {
    pub download_dir: PathBuf,
    pub global_upload_limit_bps: Option<u64>,
    pub global_download_limit_bps: Option<u64>,
    pub enable_dht: bool,
    pub enable_pex: bool,
    pub max_peers_per_torrent: u32,
    pub seed_after_completion: bool,
    pub default_seed_ratio: Option<f64>,
    pub rpc_port: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkSettings {
    pub proxy_enabled: bool,
    pub proxy_url: String,
    pub proxy_username: String,
    #[serde(default)]
    pub proxy_password_protected: Option<String>,
    pub connect_timeout_secs: u64,
    pub read_timeout_secs: u64,
    pub retry_count: u32,
    pub user_agent: String,
    pub global_download_limit_bps: Option<u64>,
    pub global_upload_limit_bps: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppearanceSettings {
    pub theme: ThemeMode,
    pub accent: AccentColor,
    pub compact_mode: bool,
    pub animations_enabled: bool,
    pub ui_updates_per_sec: u8,
    pub graph_window_secs: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineSettings {
    pub ytdlp_path: Option<PathBuf>,
    pub aria2_path: Option<PathBuf>,
    pub ffmpeg_path: Option<PathBuf>,
    #[serde(default)]
    pub deno_path: Option<PathBuf>,
    pub auto_check_updates: bool,
    pub auto_update_engines: bool,
    #[serde(default)]
    pub last_update_check_utc: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdvancedSettings {
    pub log_level: String,
    pub data_dir: PathBuf,
    pub shutdown_delay_secs: u32,
    pub ftp_enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipboardSettings {
    pub enabled: bool,
    pub auto_add_direct_links: bool,
    pub ask_before_downloading: bool,
    pub ignore_duplicate_urls: bool,
    pub ignored_domains: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    pub general: GeneralSettings,
    pub downloads: DownloadSettings,
    pub video: VideoSettings,
    pub torrent: TorrentSettings,
    pub network: NetworkSettings,
    pub appearance: AppearanceSettings,
    pub engines: EngineSettings,
    pub advanced: AdvancedSettings,
    pub clipboard: ClipboardSettings,
    pub categories: Vec<CategoryRule>,
}

impl AppSettings {
    pub fn default_with_dirs(downloads_dir: PathBuf, data_dir: PathBuf) -> Self {
        let categories = FileCategory::all()
            .iter()
            .map(|&cat| {
                let subdir = if cat == FileCategory::Others {
                    downloads_dir.clone()
                } else {
                    downloads_dir.join(cat.label())
                };
                CategoryRule {
                    category: cat,
                    directory: subdir,
                    extensions: default_extensions_for(cat),
                }
            })
            .collect();

        Self {
            general: GeneralSettings {
                start_minimized: false,
                minimize_to_tray: true,
                start_with_windows: false,
                language: "en-US".to_string(),
                default_download_dir: downloads_dir.clone(),
                confirm_before_download: false,
                confirm_before_exit_with_active: true,
                notifications_enabled: true,
            },
            downloads: DownloadSettings {
                default_connections: 8,
                max_simultaneous_downloads: 4,
                max_simultaneous_video: 2,
                max_simultaneous_torrent: 3,
                max_concurrent_connections: 32,
                default_category: FileCategory::Others,
                auto_categorize: true,
                auto_retry: true,
                max_retries: 3,
                retry_delay_secs: 5,
                filename_template: "{filename}.{ext}".to_string(),
                use_mdm_partial_extension: true,
                duplicate_policy: DuplicatePolicy::AutoRename,
                verify_tls: true,
            },
            video: VideoSettings {
                default_quality: VideoQualityPreset::Fhd1080p,
                default_video_format: VideoOutputFormat::Mp4,
                default_audio_format: AudioOutputFormat::Mp3,
                default_audio_bitrate_kbps: 192,
                download_subtitles_by_default: false,
                subtitle_language: "en".to_string(),
                embed_thumbnail: true,
                embed_metadata: true,
                organize_playlists_in_folders: true,
                extra_ytdlp_args: String::new(),
            },
            torrent: TorrentSettings {
                download_dir: downloads_dir.join("Torrents"),
                global_upload_limit_bps: None,
                global_download_limit_bps: None,
                enable_dht: true,
                enable_pex: true,
                max_peers_per_torrent: 60,
                seed_after_completion: true,
                default_seed_ratio: Some(1.0),
                rpc_port: 16800,
            },
            network: NetworkSettings {
                proxy_enabled: false,
                proxy_url: String::new(),
                proxy_username: String::new(),
                proxy_password_protected: None,
                connect_timeout_secs: 20,
                read_timeout_secs: 60,
                retry_count: 3,
                user_agent: "MaskDownloadManager/1.0".to_string(),
                global_download_limit_bps: None,
                global_upload_limit_bps: None,
            },
            appearance: AppearanceSettings {
                theme: ThemeMode::Dark,
                accent: AccentColor::Emerald,
                compact_mode: false,
                animations_enabled: true,
                ui_updates_per_sec: 8,
                graph_window_secs: 60,
            },
            engines: EngineSettings {
                ytdlp_path: None,
                aria2_path: None,
                ffmpeg_path: None,
                deno_path: None,
                auto_check_updates: true,
                auto_update_engines: false,
                last_update_check_utc: None,
            },
            advanced: AdvancedSettings {
                log_level: "info".to_string(),
                data_dir,
                shutdown_delay_secs: 5,
                ftp_enabled: true,
            },
            clipboard: ClipboardSettings {
                enabled: false,
                auto_add_direct_links: false,
                ask_before_downloading: true,
                ignore_duplicate_urls: true,
                ignored_domains: vec!["localhost".into(), "127.0.0.1".into()],
            },
            categories,
        }
    }

    pub fn redacted_for_backup(&self) -> Self {
        let mut copy = self.clone();
        copy.network.proxy_password_protected = None;
        copy.network.proxy_username.clear();
        copy.network.proxy_url = redact_proxy_url_userinfo(&copy.network.proxy_url);
        copy.video.extra_ytdlp_args = redact_ytdlp_args(&copy.video.extra_ytdlp_args);
        copy
    }
}

fn redact_proxy_url_userinfo(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some((scheme, rest)) = trimmed.split_once("://")
        && let Some((_, after_at)) = rest.rsplit_once('@')
    {
        return format!("{scheme}://REDACTED@{after_at}");
    }
    trimmed.to_string()
}

fn redact_ytdlp_args(raw: &str) -> String {
    let sensitive_flags = [
        "--password",
        "-p",
        "--username",
        "-u",
        "--video-password",
        "--ap-password",
        "--ap-username",
        "--cookies",
        "--cookies-from-browser",
        "--add-header",
        "--proxy",
        "--netrc-cmd",
    ];
    let mut out = Vec::new();
    let mut skip_next = false;
    for tok in raw.split_whitespace() {
        if skip_next {
            out.push("[REDACTED]".to_string());
            skip_next = false;
            continue;
        }
        let lower = tok.to_ascii_lowercase();
        if let Some((flag, _)) = lower.split_once('=') {
            if sensitive_flags.contains(&flag) {
                let orig_flag = tok.split('=').next().unwrap_or(tok);
                out.push(format!("{orig_flag}=[REDACTED]"));
                continue;
            }
        } else if sensitive_flags.contains(&lower.as_str()) {
            out.push(tok.to_string());
            skip_next = true;
            continue;
        }
        out.push(tok.to_string());
    }
    out.join(" ")
}

fn default_extensions_for(cat: FileCategory) -> Vec<String> {
    match cat {
        FileCategory::Videos => vec!["mp4", "mkv", "webm", "avi", "mov", "flv", "wmv", "m4v"],
        FileCategory::Audio => vec!["mp3", "m4a", "wav", "flac", "ogg", "opus", "aac", "wma"],
        FileCategory::Images => vec!["jpg", "jpeg", "png", "webp", "gif", "bmp", "svg", "ico"],
        FileCategory::Documents => {
            vec![
                "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "csv", "md",
            ]
        }
        FileCategory::Archives => vec!["zip", "7z", "rar", "tar", "gz", "bz2", "xz", "zst"],
        FileCategory::Software => vec!["exe", "msi", "msix", "appx", "bat", "cmd", "ps1", "iso"],
        FileCategory::Torrents => vec!["torrent"],
        FileCategory::Others => vec![],
    }
    .into_iter()
    .map(String::from)
    .collect()
}
