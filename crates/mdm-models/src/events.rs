use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::download::{DownloadEngineKind, DownloadId, DownloadState, FileCategory};
use crate::settings::AppSettings;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskEventRecord {
    pub id: i64,
    pub task_id: DownloadId,
    pub event_type: String,
    pub message: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryRecord {
    pub id: i64,
    pub task_id: DownloadId,
    pub name: String,
    pub url: String,
    pub engine: DownloadEngineKind,
    pub category: FileCategory,
    pub file_path: PathBuf,
    pub total_size: Option<u64>,
    pub final_status: DownloadState,
    pub average_speed_bps: u64,
    pub created_at: DateTime<Utc>,
    pub finished_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ManagedEngineKind {
    YtDlp,
    Aria2,
    Ffmpeg,
    Deno,
}

impl ManagedEngineKind {
    pub fn all() -> &'static [Self] {
        &[Self::YtDlp, Self::Ffmpeg, Self::Aria2, Self::Deno]
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::YtDlp => "yt-dlp",
            Self::Aria2 => "aria2",
            Self::Ffmpeg => "FFmpeg & FFprobe",
            Self::Deno => "Deno (JS Runtime)",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::YtDlp => "yt-dlp",
            Self::Aria2 => "aria2",
            Self::Ffmpeg => "ffmpeg",
            Self::Deno => "deno",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "aria2" | "aria2c" => Self::Aria2,
            "ffmpeg" => Self::Ffmpeg,
            "deno" => Self::Deno,
            _ => Self::YtDlp,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComponentInstallSource {
    #[default]
    NotFound,
    MdmManaged,
    LegacyManaged,
    CustomOverride,
    SystemPath,
    WinGet,
}

impl ComponentInstallSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::NotFound => "Not Installed",
            Self::MdmManaged => "MDM Managed",
            Self::LegacyManaged => "MDM Legacy",
            Self::CustomOverride => "Custom Path",
            Self::SystemPath => "System PATH",
            Self::WinGet => "WinGet",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::MdmManaged => "mdm_managed",
            Self::LegacyManaged => "legacy_managed",
            Self::CustomOverride => "custom_override",
            Self::SystemPath => "system_path",
            Self::WinGet => "winget",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "mdm_managed" => Self::MdmManaged,
            "legacy_managed" => Self::LegacyManaged,
            "custom_override" => Self::CustomOverride,
            "system_path" => Self::SystemPath,
            "winget" => Self::WinGet,
            _ => Self::NotFound,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComponentLifecycleState {
    #[default]
    NotInstalled,
    Installed,
    Outdated,
    Corrupted,
    ExternalOverride,
    Error,
}

impl ComponentLifecycleState {
    pub fn label(self) -> &'static str {
        match self {
            Self::NotInstalled => "Not Installed",
            Self::Installed => "Healthy",
            Self::Outdated => "Update Available",
            Self::Corrupted => "Repair Needed",
            Self::ExternalOverride => "External",
            Self::Error => "Error",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComponentOp {
    Checking,
    Installing,
    Updating,
    Repairing,
    RollingBack,
    Uninstalling,
}

impl ComponentOp {
    pub fn label(self) -> &'static str {
        match self {
            Self::Checking => "Checking...",
            Self::Installing => "Installing...",
            Self::Updating => "Updating...",
            Self::Repairing => "Repairing...",
            Self::RollingBack => "Rolling back...",
            Self::Uninstalling => "Uninstalling...",
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineBinaryInfo {
    pub kind: ManagedEngineKind,
    pub installed: bool,
    pub healthy: bool,
    pub path: Option<PathBuf>,
    pub version: Option<String>,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub last_checked: Option<DateTime<Utc>>,
    pub error: Option<String>,
    #[serde(default)]
    pub previous_version: Option<String>,
    #[serde(default)]
    pub install_source: ComponentInstallSource,
    #[serde(default)]
    pub lifecycle: ComponentLifecycleState,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub size_bytes: Option<u64>,
    #[serde(default)]
    pub installed_at: Option<DateTime<Utc>>,
    #[serde(default = "default_true")]
    pub secondary_binaries_ok: bool,
    #[serde(default)]
    pub secondary_status: Option<String>,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub upstream_url: String,
    #[serde(default)]
    pub required_by: Vec<String>,
    #[serde(default)]
    pub active_op: Option<ComponentOp>,
    #[serde(default)]
    pub op_progress: Option<f32>,
}

impl EngineBinaryInfo {
    /// Recomputes `update_available` and `lifecycle` from installation, health,
    /// source, and version fields so persistence layers do not duplicate rules.
    pub fn refresh_lifecycle(&mut self) {
        self.update_available = match (&self.version, &self.latest_version) {
            (Some(v), Some(l)) if !l.is_empty() => {
                let a = v.trim().trim_start_matches('v');
                let b = l.trim().trim_start_matches('v');
                a != b && !a.starts_with(&format!("{b}-"))
            }
            _ => false,
        };
        self.lifecycle = if !self.installed {
            ComponentLifecycleState::NotInstalled
        } else if !self.healthy || !self.secondary_binaries_ok {
            ComponentLifecycleState::Corrupted
        } else if self.update_available {
            ComponentLifecycleState::Outdated
        } else if matches!(
            self.install_source,
            ComponentInstallSource::CustomOverride
                | ComponentInstallSource::SystemPath
                | ComponentInstallSource::WinGet
        ) {
            ComponentLifecycleState::ExternalOverride
        } else {
            ComponentLifecycleState::Installed
        };
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct SpeedSample {
    pub timestamp_secs: f64,
    pub download_bps: u64,
    pub upload_bps: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DashboardStats {
    pub total_downloaded_bytes: u64,
    pub total_uploaded_bytes: u64,
    pub active_count: usize,
    pub queued_count: usize,
    pub completed_count: usize,
    pub failed_count: usize,
    pub current_download_bps: u64,
    pub current_upload_bps: u64,
    pub session_peak_download_bps: u64,
    pub session_peak_upload_bps: u64,
    pub network_online: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupBundle {
    pub exported_at: DateTime<Utc>,
    pub app_version: String,
    pub settings: AppSettings,
    pub history: Vec<HistoryRecord>,
}

#[derive(Debug, Clone)]
pub struct ClipboardCandidate {
    pub url: String,
    pub detected_engine: DownloadEngineKind,
}

#[derive(Debug, Clone)]
pub enum AppEvent {
    TaskUpdated(DownloadId),
    TaskAdded(DownloadId),
    TaskRemoved(DownloadId),
    TaskCompleted {
        task_id: DownloadId,
        name: String,
    },
    TaskFailed {
        task_id: DownloadId,
        name: String,
        message: String,
    },
    QueueCompleted,
    SchedulesUpdated,
    StateReloaded,
    EngineHealthUpdated(Vec<EngineBinaryInfo>),
    ComponentOperationProgress {
        kind: ManagedEngineKind,
        op: ComponentOp,
        progress: Option<f32>,
        message: String,
    },
    ClipboardUrlDetected(ClipboardCandidate),
    Notification {
        title: String,
        body: String,
        is_error: bool,
    },
    AutoExitCountdown(Option<u32>),
    AutoExitRequested,
}
