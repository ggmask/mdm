use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::download::DownloadId;
use crate::queue::QueueKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleAction {
    StartQueue,
    PauseQueue,
    StopQueue,
    StartTask,
}

impl ScheduleAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::StartQueue => "start_queue",
            Self::PauseQueue => "pause_queue",
            Self::StopQueue => "stop_queue",
            Self::StartTask => "start_task",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "pause_queue" => Self::PauseQueue,
            "stop_queue" => Self::StopQueue,
            "start_task" => Self::StartTask,
            _ => Self::StartQueue,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::StartQueue => "Start Queue",
            Self::PauseQueue => "Pause Queue",
            Self::StopQueue => "Stop Queue",
            Self::StartTask => "Start Specific Task",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleRepeat {
    Once,
    Daily,
    Weekdays,
    Weekly,
}

impl ScheduleRepeat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Once => "once",
            Self::Daily => "daily",
            Self::Weekdays => "weekdays",
            Self::Weekly => "weekly",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "daily" => Self::Daily,
            "weekdays" => Self::Weekdays,
            "weekly" => Self::Weekly,
            _ => Self::Once,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Once => "Once",
            Self::Daily => "Every Day",
            Self::Weekdays => "Weekdays (Mon-Fri)",
            Self::Weekly => "Weekly",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduleRule {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub action: ScheduleAction,
    pub queue_kind: Option<QueueKind>,
    pub target_task_id: Option<DownloadId>,
    /// Optional local date `YYYY-MM-DD` (used for `Once` or start boundary).
    pub start_date: Option<String>,
    /// Local wall-clock time `HH:MM`.
    pub start_time: String,
    /// Optional local wall-clock stop time `HH:MM`.
    pub stop_time: Option<String>,
    pub max_duration_mins: Option<u32>,
    pub repeat: ScheduleRepeat,
    pub auto_pause_on_stop: bool,
    pub auto_resume: bool,
    pub last_run_at: Option<DateTime<Utc>>,
    pub next_run_at: Option<DateTime<Utc>>,
    pub active_until: Option<DateTime<Utc>>,
    /// Fixed weekday (`0` = Monday .. `6` = Sunday) for `ScheduleRepeat::Weekly` rules
    /// so missed runs never drift the scheduled day.
    #[serde(default)]
    pub weekly_weekday: Option<u8>,
    #[serde(default)]
    pub post_action: crate::settings::PostQueueAction,
    #[serde(default)]
    pub post_action_command: Option<String>,
}
