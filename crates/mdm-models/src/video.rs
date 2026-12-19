use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoQualityPreset {
    Best,
    Uhd8k,
    Uhd4k,
    Qhd1440p,
    Fhd1080p,
    Hd720p,
    Sd480p,
    Sd360p,
    Ld240p,
    Lowest,
    AudioOnly,
    Custom,
}

impl VideoQualityPreset {
    pub fn label(self) -> &'static str {
        match self {
            Self::Best => "Best available",
            Self::Uhd8k => "8K (4320p)",
            Self::Uhd4k => "4K (2160p)",
            Self::Qhd1440p => "1440p",
            Self::Fhd1080p => "1080p",
            Self::Hd720p => "720p",
            Self::Sd480p => "480p",
            Self::Sd360p => "360p",
            Self::Ld240p => "240p",
            Self::Lowest => "Lowest available",
            Self::AudioOnly => "Audio only",
            Self::Custom => "Custom format",
        }
    }

    pub fn height_cap(self) -> Option<u32> {
        match self {
            Self::Uhd8k => Some(4320),
            Self::Uhd4k => Some(2160),
            Self::Qhd1440p => Some(1440),
            Self::Fhd1080p => Some(1080),
            Self::Hd720p => Some(720),
            Self::Sd480p => Some(480),
            Self::Sd360p => Some(360),
            Self::Ld240p => Some(240),
            _ => None,
        }
    }

    pub fn all_video_presets() -> &'static [Self] {
        &[
            Self::Best,
            Self::Uhd8k,
            Self::Uhd4k,
            Self::Qhd1440p,
            Self::Fhd1080p,
            Self::Hd720p,
            Self::Sd480p,
            Self::Sd360p,
            Self::Ld240p,
            Self::Lowest,
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoOutputFormat {
    Mp4,
    Mkv,
    Webm,
}

impl VideoOutputFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Mkv => "mkv",
            Self::Webm => "webm",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Mp4 => "MP4",
            Self::Mkv => "MKV",
            Self::Webm => "WebM",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioOutputFormat {
    Best,
    Mp3,
    M4a,
    Wav,
    Flac,
}

impl AudioOutputFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Best => "best",
            Self::Mp3 => "mp3",
            Self::M4a => "m4a",
            Self::Wav => "wav",
            Self::Flac => "flac",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Best => "Best native audio",
            Self::Mp3 => "MP3",
            Self::M4a => "M4A",
            Self::Wav => "WAV",
            Self::Flac => "FLAC (transcoded if source is lossy)",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoFormatInfo {
    pub format_id: String,
    pub ext: String,
    pub resolution: String,
    pub height: Option<u32>,
    pub width: Option<u32>,
    pub fps: Option<f32>,
    pub vcodec: Option<String>,
    pub acodec: Option<String>,
    pub abr: Option<f32>,
    pub tbr: Option<f32>,
    pub filesize: Option<u64>,
    pub format_note: Option<String>,
    pub has_video: bool,
    pub has_audio: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaylistEntry {
    pub index: u32,
    pub id: String,
    pub title: String,
    pub url: String,
    pub duration_secs: Option<u64>,
    pub uploader: Option<String>,
    pub selected: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoAnalysis {
    pub url: String,
    pub title: String,
    pub uploader: Option<String>,
    pub duration_secs: Option<u64>,
    pub thumbnail_url: Option<String>,
    pub extractor: Option<String>,
    pub is_playlist: bool,
    pub available_heights: Vec<u32>,
    pub formats: Vec<VideoFormatInfo>,
    pub subtitle_langs: Vec<String>,
    pub entries: Vec<PlaylistEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewVideoDownloadRequest {
    pub url: String,
    pub title: Option<String>,
    pub save_dir: Option<PathBuf>,
    pub quality: VideoQualityPreset,
    pub custom_format_id: Option<String>,
    pub output_format: VideoOutputFormat,
    pub audio_only: bool,
    pub audio_format: AudioOutputFormat,
    pub audio_bitrate_kbps: Option<u32>,
    pub embed_subtitles: bool,
    pub external_subtitles: bool,
    pub auto_subtitles: bool,
    pub subtitle_lang: String,
    pub embed_thumbnail: bool,
    pub embed_metadata: bool,
    pub embed_chapters: bool,
    pub playlist_selected_indices: Vec<u32>,
    #[serde(default)]
    pub playlist_entries: Vec<PlaylistEntry>,
    pub playlist_title: Option<String>,
    pub organize_playlist_folder: bool,
    #[serde(default)]
    pub uploader: Option<String>,
    #[serde(default)]
    pub duration_secs: Option<u64>,
    #[serde(default)]
    pub thumbnail_url: Option<String>,
    pub cookies_from_browser: Option<String>,
    pub cookies_file_path: Option<String>,
    pub custom_headers: BTreeMap<String, String>,
    pub auto_start: bool,
}
