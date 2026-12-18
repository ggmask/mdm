pub mod credentials;
pub mod migrations;
pub mod repositories;
pub mod schema;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use chrono::Utc;
use mdm_models::{
    AppSettings, BackupBundle, DownloadEngineKind, DownloadSegment, DownloadTask, EngineBinaryInfo,
    HistoryRecord, QueueConfig, QueueItem, QueueKind, ScheduleRule, TaskEventRecord,
};
use rusqlite::Connection;

use crate::repositories::{
    downloads_repo, engines_repo, events_repo, history_repo, queue_repo, schedules_repo,
    segments_repo, settings_repo,
};

#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
    db_path: PathBuf,
    toml_config_path: PathBuf,
}

impl Database {
    pub fn open(db_path: impl AsRef<Path>, toml_config_path: impl AsRef<Path>) -> Result<Self> {
        let db_path = db_path.as_ref().to_path_buf();
        let toml_config_path = toml_config_path.as_ref().to_path_buf();
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("failed to create db directory {}", parent.display()))?;
        }
        if let Some(parent) = toml_config_path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let conn = match Connection::open(&db_path) {
            Ok(c) => c,
            Err(err) => {
                anyhow::bail!(
                    "Failed to open SQLite database at {}. Recovery: restore a backup from Settings -> Advanced or move the corrupted file aside. Error: {err}",
                    db_path.display()
                );
            }
        };

        if let Err(err) = migrations::run_migrations(&conn) {
            anyhow::bail!(
                "Database migration/integrity error at {}. Recovery: restore a backup or delete/rename the corrupted database file. Details: {err}",
                db_path.display()
            );
        }

        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            db_path,
            toml_config_path,
        })
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        migrations::run_migrations(&conn)?;
        let temp_toml = std::env::temp_dir().join("mdm-test-config.toml");
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            db_path: PathBuf::from(":memory:"),
            toml_config_path: temp_toml,
        })
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    pub fn toml_config_path(&self) -> &Path {
        &self.toml_config_path
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Connection>> {
        self.conn
            .lock()
            .map_err(|_| anyhow::anyhow!("database mutex poisoned"))
    }

    pub fn integrity_check(&self) -> Result<String> {
        let conn = self.lock()?;
        let res: String = conn.query_row("PRAGMA integrity_check;", [], |row| row.get(0))?;
        Ok(res)
    }

    pub fn backup_to(&self, destination: &Path) -> Result<()> {
        let mut tmp_name = destination.as_os_str().to_os_string();
        tmp_name.push(".tmp");
        let tmp_path = PathBuf::from(tmp_name);
        if tmp_path.exists() {
            std::fs::remove_file(&tmp_path)?;
        }
        {
            let conn = self.lock()?;
            let tmp_str = tmp_path.to_string_lossy().to_string();
            conn.execute("VACUUM INTO ?1", rusqlite::params![tmp_str])
                .context("SQLite VACUUM INTO backup failed")?;
        }
        if destination.exists() {
            std::fs::remove_file(destination)?;
        }
        std::fs::rename(&tmp_path, destination).context("Failed to finalize backup file")?;
        Ok(())
    }

    pub fn restore_from(&self, backup_file: &Path) -> Result<()> {
        let test_conn = Connection::open(backup_file)
            .with_context(|| format!("Cannot open backup file {}", backup_file.display()))?;
        let check: String = test_conn
            .query_row("PRAGMA integrity_check;", [], |row| row.get(0))
            .context("Backup integrity check failed")?;
        if check != "ok" {
            anyhow::bail!("Backup file failed SQLite integrity check: {check}");
        }
        let has_downloads: bool = test_conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='downloads')",
                [],
                |row| row.get(0),
            )
            .unwrap_or(false);
        let has_settings: bool = test_conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='settings')",
                [],
                |row| row.get(0),
            )
            .unwrap_or(false);
        if !has_downloads || !has_settings {
            anyhow::bail!("Backup file is not a valid Mask Download Manager database");
        }
        drop(test_conn);

        let mut conn = self.lock()?;
        let src = Connection::open(backup_file)?;
        let backup = rusqlite::backup::Backup::new(&src, &mut conn)?;
        backup.run_to_completion(100, std::time::Duration::from_millis(10), None)?;
        drop(backup);
        migrations::run_migrations(&conn)?;
        Ok(())
    }

    pub fn upsert_task(&self, task: &DownloadTask) -> Result<()> {
        let conn = self.lock()?;
        downloads_repo::upsert_task(&conn, task)
    }

    pub fn batch_upsert_tasks(&self, tasks: &[DownloadTask]) -> Result<()> {
        let conn = self.lock()?;
        downloads_repo::batch_upsert_tasks(&conn, tasks)
    }

    pub fn get_task(&self, id: &str) -> Result<Option<DownloadTask>> {
        let conn = self.lock()?;
        downloads_repo::get_task(&conn, id)
    }

    pub fn list_all_tasks(&self) -> Result<Vec<DownloadTask>> {
        let conn = self.lock()?;
        downloads_repo::list_all_tasks(&conn)
    }

    pub fn delete_task(&self, id: &str) -> Result<()> {
        let conn = self.lock()?;
        downloads_repo::delete_task(&conn, id)
    }

    pub fn recover_interrupted_tasks(&self) -> Result<usize> {
        let conn = self.lock()?;
        downloads_repo::recover_interrupted_tasks(&conn)
    }

    pub fn replace_segments(&self, task_id: &str, segments: &[DownloadSegment]) -> Result<()> {
        let conn = self.lock()?;
        segments_repo::replace_segments(&conn, task_id, segments)
    }

    pub fn update_segment_progress(
        &self,
        task_id: &str,
        segments: &[DownloadSegment],
    ) -> Result<()> {
        let conn = self.lock()?;
        segments_repo::update_segment_progress(&conn, task_id, segments)
    }

    pub fn list_segments(&self, task_id: &str) -> Result<Vec<DownloadSegment>> {
        let conn = self.lock()?;
        segments_repo::list_segments(&conn, task_id)
    }

    pub fn upsert_queue_item(&self, item: &QueueItem) -> Result<()> {
        let conn = self.lock()?;
        queue_repo::upsert_queue_item(&conn, item)
    }

    pub fn remove_queue_item(&self, task_id: &str) -> Result<()> {
        let conn = self.lock()?;
        queue_repo::remove_queue_item(&conn, task_id)
    }

    pub fn list_queue_items(&self) -> Result<Vec<QueueItem>> {
        let conn = self.lock()?;
        queue_repo::list_queue_items(&conn)
    }

    pub fn next_queue_position(&self, kind: QueueKind) -> Result<i64> {
        let conn = self.lock()?;
        queue_repo::next_position(&conn, kind)
    }

    pub fn save_queue_config(&self, cfg: &QueueConfig) -> Result<()> {
        let conn = self.lock()?;
        queue_repo::save_queue_config(&conn, cfg)
    }

    pub fn load_queue_config(&self) -> Result<QueueConfig> {
        let conn = self.lock()?;
        Ok(queue_repo::load_queue_config(&conn)?.unwrap_or_default())
    }

    pub fn save_settings(&self, settings: &AppSettings) -> Result<()> {
        {
            let conn = self.lock()?;
            settings_repo::save_settings(&conn, settings)?;
        }
        // Mirror non-secret settings to TOML config file per PRD Section 2.
        let redacted = settings.redacted_for_backup();
        if let Ok(toml_str) = toml::to_string_pretty(&redacted) {
            let _ = std::fs::write(&self.toml_config_path, toml_str);
        }
        Ok(())
    }

    pub fn load_settings(
        &self,
        default_downloads_dir: PathBuf,
        data_dir: PathBuf,
    ) -> Result<AppSettings> {
        let conn = self.lock()?;
        if let Some(settings) = settings_repo::load_settings(&conn)? {
            return Ok(settings);
        }
        drop(conn);

        if self.toml_config_path.exists()
            && let Ok(text) = std::fs::read_to_string(&self.toml_config_path)
            && let Ok(parsed) = toml::from_str::<AppSettings>(&text)
        {
            self.save_settings(&parsed)?;
            return Ok(parsed);
        }

        let defaults = AppSettings::default_with_dirs(default_downloads_dir, data_dir);
        self.save_settings(&defaults)?;
        Ok(defaults)
    }

    pub fn insert_history_from_task(&self, task: &DownloadTask) -> Result<()> {
        let conn = self.lock()?;
        history_repo::insert_history_from_task(&conn, task)
    }

    pub fn query_history(
        &self,
        search: &str,
        engine_filter: Option<DownloadEngineKind>,
        limit: usize,
        offset: usize,
    ) -> Result<(Vec<HistoryRecord>, usize)> {
        let conn = self.lock()?;
        history_repo::query_history(&conn, search, engine_filter, limit, offset)
    }

    pub fn clear_history(&self) -> Result<()> {
        let conn = self.lock()?;
        history_repo::clear_history(&conn)
    }

    pub fn clear_failed_and_cancelled_history(&self) -> Result<usize> {
        let conn = self.lock()?;
        history_repo::clear_failed_and_cancelled_history(&conn)
    }

    pub fn delete_history_record(&self, id: i64) -> Result<bool> {
        let conn = self.lock()?;
        history_repo::delete_history_record(&conn, id)
    }

    pub fn append_event(&self, task_id: &str, event_type: &str, message: &str) -> Result<()> {
        let conn = self.lock()?;
        events_repo::append_event(&conn, task_id, event_type, message)
    }

    pub fn list_events_for_task(
        &self,
        task_id: &str,
        limit: usize,
    ) -> Result<Vec<TaskEventRecord>> {
        let conn = self.lock()?;
        events_repo::list_events_for_task(&conn, task_id, limit)
    }

    pub fn upsert_engine_info(&self, info: &EngineBinaryInfo) -> Result<()> {
        let conn = self.lock()?;
        engines_repo::upsert_engine_info(&conn, info)
    }

    pub fn list_engine_info(&self) -> Result<Vec<EngineBinaryInfo>> {
        let conn = self.lock()?;
        engines_repo::list_engine_info(&conn)
    }

    pub fn upsert_schedule(&self, rule: &ScheduleRule) -> Result<()> {
        let conn = self.lock()?;
        schedules_repo::upsert_schedule(&conn, rule)
    }

    pub fn list_schedules(&self) -> Result<Vec<ScheduleRule>> {
        let conn = self.lock()?;
        schedules_repo::list_schedules(&conn)
    }

    pub fn delete_schedule(&self, id: &str) -> Result<()> {
        let conn = self.lock()?;
        schedules_repo::delete_schedule(&conn, id)
    }

    /// Exports a redacted JSON backup bundle (excluding cookies and credentials per PRD Section 15.3).
    pub fn export_backup_bundle(&self, settings: &AppSettings) -> Result<BackupBundle> {
        let (history, _) = self.query_history("", None, 100_000, 0)?;
        Ok(BackupBundle {
            exported_at: Utc::now(),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            settings: settings.redacted_for_backup(),
            history,
        })
    }
}
