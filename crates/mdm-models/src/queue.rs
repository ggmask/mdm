use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::download::{DownloadEngineKind, DownloadId, Priority};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueKind {
    General,
    Video,
    Torrent,
}

impl QueueKind {
    pub fn from_engine(engine: DownloadEngineKind) -> Self {
        match engine {
            DownloadEngineKind::Http => Self::General,
            DownloadEngineKind::Video => Self::Video,
            DownloadEngineKind::Torrent => Self::Torrent,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Video => "video",
            Self::Torrent => "torrent",
        }
    }

    pub fn from_str_lossy(value: &str) -> Self {
        match value {
            "video" => Self::Video,
            "torrent" => Self::Torrent,
            _ => Self::General,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::General => "General Downloads",
            Self::Video => "Video Downloads",
            Self::Torrent => "Torrent Downloads",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueRunState {
    Running,
    Paused,
    Stopped,
}

impl QueueRunState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::Paused => "Paused",
            Self::Stopped => "Stopped",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueueConfig {
    pub max_simultaneous_general: usize,
    pub max_simultaneous_video: usize,
    pub max_simultaneous_torrent: usize,
    pub max_concurrent_connections: usize,
    pub auto_start_next: bool,
    pub general_state: QueueRunState,
    pub video_state: QueueRunState,
    pub torrent_state: QueueRunState,
    #[serde(default)]
    pub general_speed_limit_bps: Option<u64>,
    #[serde(default)]
    pub video_speed_limit_bps: Option<u64>,
    #[serde(default)]
    pub torrent_speed_limit_bps: Option<u64>,
    #[serde(default)]
    pub post_queue_action: crate::settings::PostQueueAction,
    #[serde(default)]
    pub post_queue_command: Option<String>,
}

impl Default for QueueConfig {
    fn default() -> Self {
        Self {
            max_simultaneous_general: 4,
            max_simultaneous_video: 2,
            max_simultaneous_torrent: 3,
            max_concurrent_connections: 32,
            auto_start_next: true,
            general_state: QueueRunState::Running,
            video_state: QueueRunState::Running,
            torrent_state: QueueRunState::Running,
            general_speed_limit_bps: None,
            video_speed_limit_bps: None,
            torrent_speed_limit_bps: None,
            post_queue_action: crate::settings::PostQueueAction::None,
            post_queue_command: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueueItem {
    pub task_id: DownloadId,
    pub queue_kind: QueueKind,
    pub position: i64,
    pub priority: Priority,
    pub added_at: DateTime<Utc>,
}
