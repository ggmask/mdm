use std::collections::HashMap;

use chrono::Utc;
use mdm_database::Database;
use mdm_models::{
    DownloadId, DownloadState, DownloadTask, Priority, QueueConfig, QueueItem, QueueKind,
    QueueRunState,
};

/// Centralized queue controller enforcing per-engine concurrency and connection limits (PRD Section 10).
pub struct QueueManager {
    db: Database,
    pub config: QueueConfig,
    pub items: Vec<QueueItem>,
}

impl QueueManager {
    pub fn load(db: Database) -> Self {
        let config = db.load_queue_config().unwrap_or_default();
        let items = db.list_queue_items().unwrap_or_default();
        Self { db, config, items }
    }

    pub fn save_config(&self) {
        let _ = self.db.save_queue_config(&self.config);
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
        let _ = self.db.upsert_queue_item(&item);
        self.items.push(item);
        self.sort_items();
    }

    pub fn remove(&mut self, task_id: &str) {
        self.items.retain(|i| i.task_id != task_id);
        let _ = self.db.remove_queue_item(task_id);
    }

    pub fn set_priority(&mut self, task_id: &str, priority: Priority) {
        if let Some(item) = self.items.iter_mut().find(|i| i.task_id == task_id) {
            item.priority = priority;
            let _ = self.db.upsert_queue_item(item);
        }
        self.sort_items();
    }

    pub fn move_up(&mut self, task_id: &str) {
        let Some(idx) = self.items.iter().position(|i| i.task_id == task_id) else {
            return;
        };
        let kind = self.items[idx].queue_kind;
        if let Some(prev_idx) = (0..idx).rev().find(|&j| self.items[j].queue_kind == kind) {
            let p_a = self.items[idx].position;
            let p_b = self.items[prev_idx].position;
            self.items[idx].position = p_b;
            self.items[prev_idx].position = p_a;
            let _ = self.db.upsert_queue_item(&self.items[idx]);
            let _ = self.db.upsert_queue_item(&self.items[prev_idx]);
            self.sort_items();
        }
    }

    pub fn move_down(&mut self, task_id: &str) {
        let Some(idx) = self.items.iter().position(|i| i.task_id == task_id) else {
            return;
        };
        let kind = self.items[idx].queue_kind;
        if let Some(next_idx) =
            (idx + 1..self.items.len()).find(|&j| self.items[j].queue_kind == kind)
        {
            let p_a = self.items[idx].position;
            let p_b = self.items[next_idx].position;
            self.items[idx].position = p_b;
            self.items[next_idx].position = p_a;
            let _ = self.db.upsert_queue_item(&self.items[idx]);
            let _ = self.db.upsert_queue_item(&self.items[next_idx]);
            self.sort_items();
        }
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

            let (cur, max) = match item.queue_kind {
                QueueKind::General => (active_general, self.config.max_simultaneous_general.max(1)),
                QueueKind::Video => (active_video, self.config.max_simultaneous_video.max(1)),
                QueueKind::Torrent => (active_torrent, self.config.max_simultaneous_torrent.max(1)),
            };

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
