pub mod credentials;
pub mod migrations;
pub mod repositories;
pub mod schema;

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use chrono::Utc;
use mdm_models::{
    AppSettings, BackupBundle, DownloadEngineKind, DownloadSegment, DownloadStatistics,
    DownloadTask, EngineBinaryInfo, HistoryRecord, QueueConfig, QueueItem, QueueKind, ScheduleRule,
    TaskEventRecord,
};
use rusqlite::{Connection, OpenFlags};

use crate::repositories::{
    downloads_repo, engines_repo, events_repo, history_repo, queue_repo, schedules_repo,
    segments_repo, settings_repo, stats_repo,
};

struct TempFileGuard(PathBuf);
impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if self.0.exists() {
            let _ = std::fs::remove_file(&self.0);
        }
    }
}

fn atomic_replace_file(tmp: &Path, dest: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
        }
        const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
        const MOVEFILE_WRITE_THROUGH: u32 = 0x8;
        let existing_w: Vec<u16> = tmp
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let new_w: Vec<u16> = dest
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let ok = unsafe {
            MoveFileExW(
                existing_w.as_ptr(),
                new_w.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error()).with_context(|| {
                format!("atomic replace {} -> {}", tmp.display(), dest.display())
            });
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        std::fs::rename(tmp, dest)
            .with_context(|| format!("atomic replace {} -> {}", tmp.display(), dest.display()))
    }
}

fn atomic_write_bytes(dest: &Path, data: &[u8]) -> Result<()> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut tmp_name = dest.as_os_str().to_os_string();
    tmp_name.push(".tmp");
    let tmp_path = PathBuf::from(tmp_name);
    let _guard = TempFileGuard(tmp_path.clone());
    {
        let mut f = std::fs::File::create(&tmp_path)
            .with_context(|| format!("create temp file {}", tmp_path.display()))?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    atomic_replace_file(&tmp_path, dest)
}

#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
    db_path: PathBuf,
    toml_config_path: Option<PathBuf>,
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

        let mut conn = match Connection::open(&db_path) {
            Ok(c) => c,
            Err(err) => {
                anyhow::bail!(
                    "Failed to open SQLite database at {}. Recovery: restore a backup from Settings -> Advanced or move the corrupted file aside. Error: {err}",
                    db_path.display()
                );
            }
        };

        if let Err(err) = migrations::run_migrations(&mut conn) {
            anyhow::bail!(
                "Database migration/integrity error at {}. Recovery: restore a backup or delete/rename the corrupted database file. Details: {err}",
                db_path.display()
            );
        }

        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            db_path,
            toml_config_path: Some(toml_config_path),
        })
    }

    pub fn open_in_memory() -> Result<Self> {
        let mut conn = Connection::open_in_memory()?;
        migrations::run_migrations(&mut conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            db_path: PathBuf::from(":memory:"),
            toml_config_path: None,
        })
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    pub fn toml_config_path(&self) -> Option<&Path> {
        self.toml_config_path.as_deref()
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
        let _guard = TempFileGuard(tmp_path.clone());
        {
            let conn = self.lock()?;
            let tmp_str = tmp_path.to_string_lossy().to_string();
            conn.execute("VACUUM INTO ?1", rusqlite::params![tmp_str])
                .context("SQLite VACUUM INTO backup failed")?;
        }
        atomic_replace_file(&tmp_path, destination).context("Failed to finalize backup file")?;
        Ok(())
    }

    pub fn restore_from(&self, backup_file: &Path) -> Result<()> {
        // Open backup ONCE in read-only mode to avoid TOCTOU and sidecar creation.
        let src = Connection::open_with_flags(
            backup_file,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .with_context(|| format!("Cannot open backup file {}", backup_file.display()))?;

        let check: String = src
            .query_row("PRAGMA integrity_check;", [], |row| row.get(0))
            .context("Backup integrity check failed")?;
        if check != "ok" {
            anyhow::bail!("Backup file failed SQLite integrity check: {check}");
        }
        let has_downloads: bool = src.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='downloads')",
            [],
            |row| row.get(0),
        )?;
        let has_settings: bool = src.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='settings')",
            [],
            |row| row.get(0),
        )?;
        if !has_downloads || !has_settings {
            anyhow::bail!("Backup file is not a valid Mask Download Manager database");
        }

        let backup_version: i64 = src
            .query_row(
                "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
                [],
                |row| row.get(0),
            )
            .unwrap_or(0);
        if backup_version > 4 {
            anyhow::bail!(
                "Backup schema version ({backup_version}) is newer than this app supports (4)"
            );
        }

        let mut conn = self.lock()?;
        // Snapshot the current live DB into a temp rollback file in memory for safety.
        let rollback_tmp = if self.db_path != Path::new(":memory:") {
            let mut rb_name = self.db_path.as_os_str().to_os_string();
            rb_name.push(".pre-restore.bak");
            let rb_path = PathBuf::from(rb_name);
            let _ = std::fs::remove_file(&rb_path);
            let _ = conn.execute(
                "VACUUM INTO ?1",
                rusqlite::params![rb_path.to_string_lossy().as_ref()],
            );
            Some(TempFileGuard(rb_path))
        } else {
            None
        };

        let restore_res = (|| -> Result<()> {
            let backup = rusqlite::backup::Backup::new(&src, &mut conn)?;
            backup.run_to_completion(250, std::time::Duration::from_millis(2), None)?;
            drop(backup);
            migrations::run_migrations(&mut conn)?;
            Ok(())
        })();

        if let Err(err) = restore_res {
            if let Some(ref rb) = rollback_tmp
                && rb.0.exists()
                && let Ok(rb_src) =
                    Connection::open_with_flags(&rb.0, OpenFlags::SQLITE_OPEN_READ_ONLY)
                && let Ok(rb_backup) = rusqlite::backup::Backup::new(&rb_src, &mut conn)
            {
                let _ = rb_backup.run_to_completion(250, std::time::Duration::from_millis(2), None);
            }
            return Err(err).context("Restore failed; live database rolled back");
        }
        Ok(())
    }

    pub fn upsert_task(&self, task: &DownloadTask) -> Result<()> {
        let mut conn = self.lock()?;
        downloads_repo::upsert_task(&mut conn, task)
    }

    pub fn update_task_progress(
        &self,
        update: downloads_repo::TaskProgressUpdate<'_>,
    ) -> Result<()> {
        let conn = self.lock()?;
        downloads_repo::update_task_progress(&conn, update)
    }

    pub fn batch_upsert_tasks(&self, tasks: &[DownloadTask]) -> Result<()> {
        let mut conn = self.lock()?;
        downloads_repo::batch_upsert_tasks(&mut conn, tasks)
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
        let mut conn = self.lock()?;
        segments_repo::replace_segments(&mut conn, task_id, segments)
    }

    pub fn update_segment_progress(
        &self,
        task_id: &str,
        segments: &[DownloadSegment],
    ) -> Result<()> {
        let mut conn = self.lock()?;
        segments_repo::update_segment_progress(&mut conn, task_id, segments)
    }

    pub fn list_segments(&self, task_id: &str) -> Result<Vec<DownloadSegment>> {
        let conn = self.lock()?;
        segments_repo::list_segments(&conn, task_id)
    }

    pub fn list_all_segments(&self) -> Result<HashMap<String, Vec<DownloadSegment>>> {
        let conn = self.lock()?;
        segments_repo::list_all_segments(&conn)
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

    pub fn record_completed_stat(&self, bytes: u64, host: &str, category: &str) -> Result<()> {
        let conn = self.lock()?;
        stats_repo::record_completed(&conn, bytes, host, category)
    }

    pub fn load_statistics(&self, top_hosts: usize, days: usize) -> Result<DownloadStatistics> {
        let conn = self.lock()?;
        stats_repo::load_statistics(&conn, top_hosts, days)
    }

    pub fn clear_statistics(&self) -> Result<()> {
        let conn = self.lock()?;
        stats_repo::clear_statistics(&conn)
    }

    pub fn save_settings(&self, settings: &AppSettings) -> Result<()> {
        let mut conn = self.lock()?;
        settings_repo::save_settings(&mut conn, settings)?;
        // Mirror non-secret settings atomically while holding the DB lock so concurrent
        // saves cannot write SQLite in order A->B and TOML in order B->A.
        if let Some(ref toml_path) = self.toml_config_path {
            let redacted = settings.redacted_for_backup();
            let toml_str =
                toml::to_string_pretty(&redacted).context("serialize redacted settings to TOML")?;
            atomic_write_bytes(toml_path, toml_str.as_bytes())
                .with_context(|| format!("write TOML config mirror {}", toml_path.display()))?;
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

        if let Some(ref toml_path) = self.toml_config_path
            && toml_path.exists()
        {
            let text = std::fs::read_to_string(toml_path)
                .with_context(|| format!("read TOML config {}", toml_path.display()))?;
            let parsed = toml::from_str::<AppSettings>(&text)
                .with_context(|| format!("parse TOML config {}", toml_path.display()))?;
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

    pub fn batch_insert_history(&self, tasks: &[DownloadTask]) -> Result<()> {
        let mut conn = self.lock()?;
        history_repo::batch_insert_history(&mut conn, tasks)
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

    pub fn delete_events_for_task(&self, task_id: &str) -> Result<usize> {
        let conn = self.lock()?;
        events_repo::delete_events_for_task(&conn, task_id)
    }

    pub fn prune_old_events(&self, keep_days: i64) -> Result<usize> {
        let conn = self.lock()?;
        events_repo::prune_old_events(&conn, keep_days)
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

    /// Exports a redacted JSON backup bundle (excluding cookies and credentials).
    /// Pages through all history rows so bundles are never silently truncated.
    pub fn export_backup_bundle(&self, settings: &AppSettings) -> Result<BackupBundle> {
        let mut all_history = Vec::new();
        let page_size = 5_000_usize;
        let mut offset = 0_usize;
        loop {
            let (page, total) = self.query_history("", None, page_size, offset)?;
            if page.is_empty() {
                break;
            }
            offset += page.len();
            all_history.extend(page);
            if offset >= total {
                break;
            }
        }
        Ok(BackupBundle {
            exported_at: Utc::now(),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            settings: settings.redacted_for_backup(),
            history: all_history,
        })
    }
}
