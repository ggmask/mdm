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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HttpVersionMode {
    /// Separate HTTP/1.1 TCP connection per worker (best for multi-connection acceleration).
    #[default]
    Http1PerWorker,
    /// Allow HTTP/2 negotiation when the server advertises it.
    AutoHttp2,
}

impl HttpVersionMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Http1PerWorker => "HTTP/1.1 per connection (fastest)",
            Self::AutoHttp2 => "Auto (HTTP/2 allowed)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SponsorBlockMode {
    #[default]
    Off,
    Mark,
    Remove,
}

impl SponsorBlockMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Mark => "Mark as chapters",
            Self::Remove => "Remove segments",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PreferredVideoCodec {
    #[default]
    Auto,
    H264,
    Vp9,
    Av1,
}

impl PreferredVideoCodec {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::H264 => "H.264 (AVC)",
            Self::Vp9 => "VP9",
            Self::Av1 => "AV1",
        }
    }

    pub fn ytdlp_token(self) -> Option<&'static str> {
        match self {
            Self::Auto => None,
            Self::H264 => Some("avc"),
            Self::Vp9 => Some("vp9"),
            Self::Av1 => Some("av01"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PostQueueAction {
    #[default]
    None,
    ExitApp,
    Sleep,
    Hibernate,
    Shutdown,
    Lock,
    PlaySound,
    RunCommand,
}

impl PostQueueAction {
    pub fn all() -> &'static [Self] {
        &[
            Self::None,
            Self::ExitApp,
            Self::Sleep,
            Self::Hibernate,
            Self::Shutdown,
            Self::Lock,
            Self::PlaySound,
            Self::RunCommand,
        ]
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "Do nothing",
            Self::ExitApp => "Exit MDM",
            Self::Sleep => "Sleep PC",
            Self::Hibernate => "Hibernate PC",
            Self::Shutdown => "Shut down PC",
            Self::Lock => "Lock PC",
            Self::PlaySound => "Play sound",
            Self::RunCommand => "Run custom command",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AntivirusKind {
    #[default]
    Auto,
    Defender,
    ClamAv,
    Custom,
}

impl AntivirusKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto-detect (Windows Defender)",
            Self::Defender => "Windows Defender",
            Self::ClamAv => "ClamAV (clamscan)",
            Self::Custom => "Custom command",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AntivirusSettings {
    pub enabled: bool,
    pub kind: AntivirusKind,
    pub command: String,
    pub args: String,
    pub extensions: Vec<String>,
}

impl Default for AntivirusSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            kind: AntivirusKind::Auto,
            command: String::new(),
            args: "{file}".to_string(),
            extensions: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AutomationSettings {
    /// Local loopback HTTP control API (`127.0.0.1` + 256-bit Bearer token). Off by default.
    pub ipc_enabled: bool,
    /// Allow AI agents / scripts via `mdm --mcp` and `mdm add|list|...`. Off by default.
    pub mcp_enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct HuggingFaceSettings {
    /// Empty uses `HF_ENDPOINT` env var or `https://huggingface.co`.
    pub endpoint: String,
    /// DPAPI-encrypted access token for gated/private models.
    pub token_protected: Option<String>,
    /// Optional override directory for downloaded models (default: `<downloads>/Models`).
    pub folder: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SoundSettings {
    pub enabled: bool,
    pub on_complete: bool,
    pub on_failed: bool,
    pub on_queue_done: bool,
    pub volume: f32,
}

impl Default for SoundSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            on_complete: true,
            on_failed: true,
            on_queue_done: true,
            volume: 0.6,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ArchiveSettings {
    pub auto_extract: bool,
    pub delete_after: bool,
    /// DPAPI-encrypted passwords tried in order for encrypted archives.
    pub passwords_protected: Vec<String>,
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
    #[serde(default = "default_true")]
    pub mark_of_the_web: bool,
    #[serde(default)]
    pub use_server_timestamp: bool,
    #[serde(default)]
    pub http_version: HttpVersionMode,
    #[serde(default)]
    pub max_connections_per_host: u32,
    #[serde(default)]
    pub open_when_finished: bool,
    #[serde(default = "default_open_extensions")]
    pub open_allowed_extensions: Vec<String>,
    #[serde(default)]
    pub auto_remove_finished_days: u32,
    #[serde(default)]
    pub auto_remove_deleted_files: bool,
    #[serde(default = "default_speed_presets")]
    pub speed_limit_presets_bps: Vec<u64>,
    #[serde(default = "default_true")]
    pub continue_on_start: bool,
}

fn default_true() -> bool {
    true
}

fn default_open_extensions() -> Vec<String> {
    vec!["pdf".to_string()]
}

fn default_speed_presets() -> Vec<u64> {
    vec![10 << 20, 2 << 20, 512 << 10, 256 << 10]
}

fn default_true_opt() -> Option<bool> {
    Some(true)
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
    #[serde(default)]
    pub sponsorblock: SponsorBlockMode,
    #[serde(default)]
    pub preferred_codec: PreferredVideoCodec,
    #[serde(default)]
    pub write_subtitles_file: bool,
    #[serde(default)]
    pub auto_subtitles: bool,
    #[serde(default = "default_true")]
    pub embed_chapters: bool,
    #[serde(default)]
    pub remux_to_mp4: bool,
    #[serde(default)]
    pub remove_after_remux: bool,
    #[serde(default)]
    pub number_playlist_videos: bool,
    #[serde(default = "default_true")]
    pub accelerate_http: bool,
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
    #[serde(default)]
    pub watch_folder: Option<PathBuf>,
    #[serde(default)]
    pub extra_trackers: Vec<String>,
    #[serde(default)]
    pub no_wrapper_folder: bool,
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
    #[serde(default)]
    pub proxy_bypass: Vec<String>,
    #[serde(default)]
    pub proxy_only_for: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppearanceSettings {
    pub theme: ThemeMode,
    pub accent: AccentColor,
    pub compact_mode: bool,
    pub animations_enabled: bool,
    pub ui_updates_per_sec: u8,
    pub graph_window_secs: u32,
    #[serde(default = "default_ui_scale")]
    pub ui_scale_percent: u32,
    #[serde(default)]
    pub custom_accent_hex: Option<String>,
}

fn default_ui_scale() -> u32 {
    100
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
    #[serde(default)]
    pub antivirus: AntivirusSettings,
    #[serde(default)]
    pub archives: ArchiveSettings,
    #[serde(default)]
    pub automation: AutomationSettings,
    #[serde(default)]
    pub hugging_face: HuggingFaceSettings,
    #[serde(default)]
    pub sounds: SoundSettings,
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
                mark_of_the_web: true,
                use_server_timestamp: false,
                http_version: HttpVersionMode::Http1PerWorker,
                max_connections_per_host: 0,
                open_when_finished: false,
                open_allowed_extensions: default_open_extensions(),
                auto_remove_finished_days: 0,
                auto_remove_deleted_files: false,
                speed_limit_presets_bps: default_speed_presets(),
                continue_on_start: false,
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
                sponsorblock: SponsorBlockMode::Off,
                preferred_codec: PreferredVideoCodec::Auto,
                write_subtitles_file: false,
                auto_subtitles: false,
                embed_chapters: true,
                remux_to_mp4: false,
                remove_after_remux: false,
                number_playlist_videos: false,
                accelerate_http: true,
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
                watch_folder: None,
                extra_trackers: Vec::new(),
                no_wrapper_folder: false,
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
                proxy_bypass: Vec::new(),
                proxy_only_for: Vec::new(),
            },
            appearance: AppearanceSettings {
                theme: ThemeMode::Dark,
                accent: AccentColor::Cyan,
                compact_mode: false,
                animations_enabled: true,
                ui_updates_per_sec: 8,
                graph_window_secs: 60,
                ui_scale_percent: 100,
                custom_accent_hex: None,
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
            antivirus: AntivirusSettings::default(),
            archives: ArchiveSettings::default(),
            automation: AutomationSettings::default(),
            hugging_face: HuggingFaceSettings::default(),
            sounds: SoundSettings::default(),
        }
    }

    pub fn redacted_for_backup(&self) -> Self {
        let mut copy = self.clone();
        copy.network.proxy_password_protected = None;
        copy.network.proxy_username.clear();
        copy.network.proxy_url = redact_proxy_url_userinfo(&copy.network.proxy_url);
        copy.video.extra_ytdlp_args = redact_ytdlp_args(&copy.video.extra_ytdlp_args);
        copy.hugging_face.token_protected = None;
        copy.archives.passwords_protected.clear();
        copy
    }
}

/// File extensions that must NEVER be auto-opened when a download completes.
pub const NEVER_OPEN_EXTENSIONS: &[&str] = &[
    "exe",
    "com",
    "scr",
    "pif",
    "cpl",
    "msc",
    "msi",
    "msp",
    "mst",
    "msix",
    "msixbundle",
    "appx",
    "appxbundle",
    "appinstaller",
    "application",
    "appref-ms",
    "gadget",
    "dll",
    "ocx",
    "sys",
    "drv",
    "efi",
    "bat",
    "cmd",
    "ps1",
    "psm1",
    "psd1",
    "ps1xml",
    "psc1",
    "psc2",
    "vbs",
    "vbe",
    "js",
    "jse",
    "wsf",
    "wsh",
    "wsc",
    "ws",
    "hta",
    "sct",
    "shb",
    "shs",
    "py",
    "pyw",
    "pyc",
    "pyz",
    "pl",
    "rb",
    "php",
    "lua",
    "tcl",
    "jar",
    "class",
    "sh",
    "bash",
    "zsh",
    "command",
    "run",
    "bin",
    "elf",
    "so",
    "dylib",
    "lnk",
    "url",
    "website",
    "scf",
    "inf",
    "ins",
    "isp",
    "reg",
    "library-ms",
    "searchconnector-ms",
    "settingcontent-ms",
    "diagcab",
    "xbap",
    "xll",
    "chm",
    "hlp",
    "desktop",
    "app",
    "dmg",
    "pkg",
    "deb",
    "rpm",
    "appimage",
    "apk",
    "iso",
    "img",
    "vhd",
    "vhdx",
];

/// Returns `true` if a file must never be auto-opened for safety reasons.
pub fn is_never_open_file(file_name: &str) -> bool {
    let name = file_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(file_name)
        .trim_end_matches(['.', ' ']);
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => {
            NEVER_OPEN_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str())
        }
        _ => true,
    }
}

/// Checks whether a filename is eligible for auto-open based on user settings and safety blocklist.
pub fn should_auto_open(settings: &DownloadSettings, file_name: &str) -> bool {
    if !settings.open_when_finished || is_never_open_file(file_name) {
        return false;
    }
    let name = file_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(file_name)
        .trim_end_matches(['.', ' ']);
    let Some((_, ext)) = name.rsplit_once('.') else {
        return false;
    };
    settings
        .open_allowed_extensions
        .iter()
        .any(|e| e.trim().trim_start_matches('.').eq_ignore_ascii_case(ext))
}

#[allow(dead_code)]
fn _keep_default_true_opt() -> Option<bool> {
    default_true_opt()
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
