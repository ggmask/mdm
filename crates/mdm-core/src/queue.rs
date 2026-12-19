use std::collections::HashMap;

use chrono::Utc;
use mdm_database::Database;
use mdm_models::{
    DownloadId, DownloadState, DownloadTask, Priority, QueueConfig, QueueItem, QueueKind,
    QueueRunState,
};

/// Centralized queue controller enforcing per-engine concurrency and connection limits.
pub struct QueueManager {
    db: Database,
    pub config: QueueConfig,
    pub items: Vec<QueueItem>,
}

impl QueueManager {
    pub fn load(db: Database) -> Self {
        let config = db.load_queue_config().unwrap_or_else(|e| {
            tracing::warn!(error = %e, "Failed to load queue config; using defaults");
            QueueConfig::default()
        });
        let items = db.list_queue_items().unwrap_or_else(|e| {
            tracing::warn!(error = %e, "Failed to load queue items");
            Vec::new()
        });
        let mut mgr = Self { db, config, items };
        mgr.sort_items();
        mgr
    }

    pub fn save_config(&self) {
        if let Err(e) = self.db.save_queue_config(&self.config) {
            tracing::warn!(error = %e, "Failed to persist queue config");
        }
    }

    pub fn enqueue(&mut self, task: &DownloadTask) {
        if self.items.iter().any(|i| i.task_id == task.id) {
            return;
        }
        let kind = QueueKind::from_engine(task.engine);
        let pos = self
            .db
            .next_queue_position(kind)
            .unwrap_or(self.items.len() as i64 + 1);
        let item = QueueItem {
            task_id: task.id.clone(),
            queue_kind: kind,
            position: pos,
            priority: task.priority,
            added_at: Utc::now(),
        };
        if let Err(e) = self.db.upsert_queue_item(&item) {
            tracing::warn!(task_id = %item.task_id, error = %e, "Failed to persist queued item");
        }
        self.items.push(item);
        self.sort_items();
    }

    pub fn remove(&mut self, task_id: &str) {
        self.items.retain(|i| i.task_id != task_id);
        if let Err(e) = self.db.remove_queue_item(task_id) {
            tracing::warn!(task_id = %task_id, error = %e, "Failed to remove queue item from DB");
        }
    }

    pub fn set_priority(&mut self, task_id: &str, priority: Priority) {
        if let Some(item) = self.items.iter_mut().find(|i| i.task_id == task_id) {
            item.priority = priority;
            if let Err(e) = self.db.upsert_queue_item(item) {
                tracing::warn!(task_id = %task_id, error = %e, "Failed to update queue priority");
            }
        }
        self.sort_items();
    }

    pub fn move_up(&mut self, task_id: &str) {
        let Some(idx) = self.items.iter().position(|i| i.task_id == task_id) else {
            return;
        };
        let kind = self.items[idx].queue_kind;
        let prio = self.items[idx].priority;
        if let Some(prev_idx) = (0..idx)
            .rev()
            .find(|&j| self.items[j].queue_kind == kind && self.items[j].priority == prio)
        {
            self.swap_and_renumber(kind, prev_idx, idx);
        }
    }

    pub fn move_down(&mut self, task_id: &str) {
        let Some(idx) = self.items.iter().position(|i| i.task_id == task_id) else {
            return;
        };
        let kind = self.items[idx].queue_kind;
        let prio = self.items[idx].priority;
        if let Some(next_idx) = (idx + 1..self.items.len())
            .find(|&j| self.items[j].queue_kind == kind && self.items[j].priority == prio)
        {
            self.swap_and_renumber(kind, idx, next_idx);
        }
    }

    fn swap_and_renumber(&mut self, kind: QueueKind, a: usize, b: usize) {
        self.items.swap(a, b);
        let mut pos = 1_i64;
        for item in &mut self.items {
            if item.queue_kind == kind {
                if item.position != pos {
                    item.position = pos;
                    if let Err(e) = self.db.upsert_queue_item(item) {
                        tracing::warn!(task_id = %item.task_id, error = %e, "Failed to persist queue order");
                    }
                }
                pos += 1;
            }
        }
        self.sort_items();
    }

    pub fn set_queue_state(&mut self, kind: QueueKind, state: QueueRunState) {
        match kind {
            QueueKind::General => self.config.general_state = state,
            QueueKind::Video => self.config.video_state = state,
            QueueKind::Torrent => self.config.torrent_state = state,
        }
        self.save_config();
    }

    pub fn queue_state(&self, kind: QueueKind) -> QueueRunState {
        match kind {
            QueueKind::General => self.config.general_state,
            QueueKind::Video => self.config.video_state,
            QueueKind::Torrent => self.config.torrent_state,
        }
    }

    pub fn max_simultaneous(&self, kind: QueueKind) -> usize {
        match kind {
            QueueKind::General => self.config.max_simultaneous_general.max(1),
            QueueKind::Video => self.config.max_simultaneous_video.max(1),
            QueueKind::Torrent => self.config.max_simultaneous_torrent.max(1),
        }
    }

    /// Selects queued task IDs that are eligible to start right now without exceeding
    /// per-queue concurrency or global connection limits.
    pub fn pick_tasks_to_start(
        &self,
        tasks: &HashMap<DownloadId, DownloadTask>,
    ) -> Vec<DownloadId> {
        if !self.config.auto_start_next {
            return Vec::new();
        }

        let mut active_general = 0usize;
        let mut active_video = 0usize;
        let mut active_torrent = 0usize;
        let mut active_connections = 0usize;

        for t in tasks.values() {
            if t.status.is_active() {
                active_connections += t.connections as usize;
                match QueueKind::from_engine(t.engine) {
                    QueueKind::General => active_general += 1,
                    QueueKind::Video => active_video += 1,
                    QueueKind::Torrent => active_torrent += 1,
                }
            }
        }

        let mut to_start = Vec::new();
        for item in &self.items {
            if self.queue_state(item.queue_kind) != QueueRunState::Running {
                continue;
            }
            let Some(task) = tasks.get(&item.task_id) else {
                continue;
            };
            if task.status != DownloadState::Queued && task.status != DownloadState::Pending {
                continue;
            }

            let cur = match item.queue_kind {
                QueueKind::General => active_general,
                QueueKind::Video => active_video,
                QueueKind::Torrent => active_torrent,
            };
            let max = self.max_simultaneous(item.queue_kind);

            if cur >= max {
                continue;
            }
            if active_connections + (task.connections as usize)
                > self.config.max_concurrent_connections.max(1)
                && active_connections > 0
            {
                continue;
            }

            to_start.push(task.id.clone());
            active_connections += task.connections as usize;
            match item.queue_kind {
                QueueKind::General => active_general += 1,
                QueueKind::Video => active_video += 1,
                QueueKind::Torrent => active_torrent += 1,
            }
        }

        to_start
    }

    fn sort_items(&mut self) {
        self.items.sort_by(|a, b| {
            (a.queue_kind as u8)
                .cmp(&(b.queue_kind as u8))
                .then_with(|| b.priority.cmp(&a.priority))
                .then_with(|| a.position.cmp(&b.position))
        });
    }
}
