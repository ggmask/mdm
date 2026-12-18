use std::path::PathBuf;

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use mdm_models::{
    DownloadEngineKind, DownloadState, DownloadTask, EngineMetadata, FileCategory, Priority,
    StructuredError,
};
use rusqlite::{Connection, OptionalExtension, params};

fn parse_dt(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s)
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now())
}

fn parse_opt_dt(s: Option<String>) -> Option<DateTime<Utc>> {
    s.and_then(|v| {
        DateTime::parse_from_rfc3339(&v)
            .ok()
            .map(|dt| dt.with_timezone(&Utc))
    })
}

pub fn upsert_task(conn: &Connection, task: &DownloadTask) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    upsert_task_in_tx(&tx, task)?;
    tx.commit()?;
    Ok(())
}

pub fn upsert_task_in_tx(conn: &Connection, task: &DownloadTask) -> Result<()> {
    let error_json = task
        .error
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .context("serialize task error")?;

    conn.execute(
        "
        INSERT INTO downloads (
            id, name, url, engine, status, category, save_dir, file_path,
            total_size, downloaded_size, speed_bps, average_speed_bps,
            upload_speed_bps, uploaded_size, eta_seconds, connections,
            max_speed_bps, priority, retry_count, max_retries,
            checksum_sha256, checksum_verified, file_missing,
            created_at, updated_at, started_at, completed_at, error_json
        ) VALUES (
            ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
            ?9, ?10, ?11, ?12,
            ?13, ?14, ?15, ?16,
            ?17, ?18, ?19, ?20,
            ?21, ?22, ?23,
            ?24, ?25, ?26, ?27, ?28
        )
        ON CONFLICT(id) DO UPDATE SET
            name = excluded.name,
            url = excluded.url,
            engine = excluded.engine,
            status = excluded.status,
            category = excluded.category,
            save_dir = excluded.save_dir,
            file_path = excluded.file_path,
            total_size = excluded.total_size,
            downloaded_size = excluded.downloaded_size,
            speed_bps = excluded.speed_bps,
            average_speed_bps = excluded.average_speed_bps,
            upload_speed_bps = excluded.upload_speed_bps,
            uploaded_size = excluded.uploaded_size,
            eta_seconds = excluded.eta_seconds,
            connections = excluded.connections,
            max_speed_bps = excluded.max_speed_bps,
            priority = excluded.priority,
            retry_count = excluded.retry_count,
            max_retries = excluded.max_retries,
            checksum_sha256 = excluded.checksum_sha256,
            checksum_verified = excluded.checksum_verified,
            file_missing = excluded.file_missing,
            updated_at = excluded.updated_at,
            started_at = excluded.started_at,
            completed_at = excluded.completed_at,
            error_json = excluded.error_json
        ",
        params![
            task.id,
            task.name,
            task.url,
            task.engine.as_str(),
            task.status.as_str(),
            task.category.label(),
            task.save_dir.to_string_lossy().as_ref(),
            task.file_path.to_string_lossy().as_ref(),
            task.total_size.map(|v| v as i64),
            task.downloaded_size as i64,
            task.speed_bps as i64,
            task.average_speed_bps as i64,
            task.upload_speed_bps as i64,
            task.uploaded_size as i64,
            task.eta_seconds.map(|v| v as i64),
            task.connections as i64,
            task.max_speed_bps.map(|v| v as i64),
            task.priority.as_i32(),
            task.retry_count as i64,
            task.max_retries as i64,
            task.checksum_sha256,
            task.checksum_verified
                .map(|b| if b { 1_i64 } else { 0_i64 }),
            if task.file_missing { 1_i64 } else { 0_i64 },
            task.created_at.to_rfc3339(),
            task.updated_at.to_rfc3339(),
            task.started_at.map(|dt| dt.to_rfc3339()),
            task.completed_at.map(|dt| dt.to_rfc3339()),
            error_json,
        ],
    )?;

    let metadata_json =
        serde_json::to_string(&task.metadata).context("serialize engine metadata")?;
    conn.execute(
        "
        INSERT INTO engine_metadata (task_id, engine, metadata_json, updated_at)
        VALUES (?1, ?2, ?3, ?4)
        ON CONFLICT(task_id) DO UPDATE SET
            engine = excluded.engine,
            metadata_json = excluded.metadata_json,
            updated_at = excluded.updated_at
        ",
        params![
            task.id,
            task.engine.as_str(),
            metadata_json,
            task.updated_at.to_rfc3339(),
        ],
    )?;

    Ok(())
}

pub fn batch_upsert_tasks(conn: &Connection, tasks: &[DownloadTask]) -> Result<()> {
    if tasks.is_empty() {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    for task in tasks {
        upsert_task_in_tx(&tx, task)?;
    }
    tx.commit()?;
    Ok(())
}

pub fn get_task(conn: &Connection, id: &str) -> Result<Option<DownloadTask>> {
    conn.query_row(
        "
        SELECT
            d.id, d.name, d.url, d.engine, d.status, d.category, d.save_dir, d.file_path,
            d.total_size, d.downloaded_size, d.speed_bps, d.average_speed_bps,
            d.upload_speed_bps, d.uploaded_size, d.eta_seconds, d.connections,
            d.max_speed_bps, d.priority, d.retry_count, d.max_retries,
            d.checksum_sha256, d.checksum_verified, d.file_missing,
            d.created_at, d.updated_at, d.started_at, d.completed_at, d.error_json,
            m.metadata_json
        FROM downloads d
        LEFT JOIN engine_metadata m ON m.task_id = d.id
        WHERE d.id = ?1
        ",
        params![id],
        row_to_task,
    )
    .optional()
    .map_err(Into::into)
}

pub fn list_all_tasks(conn: &Connection) -> Result<Vec<DownloadTask>> {
    let mut stmt = conn.prepare(
        "
        SELECT
            d.id, d.name, d.url, d.engine, d.status, d.category, d.save_dir, d.file_path,
            d.total_size, d.downloaded_size, d.speed_bps, d.average_speed_bps,
            d.upload_speed_bps, d.uploaded_size, d.eta_seconds, d.connections,
            d.max_speed_bps, d.priority, d.retry_count, d.max_retries,
            d.checksum_sha256, d.checksum_verified, d.file_missing,
            d.created_at, d.updated_at, d.started_at, d.completed_at, d.error_json,
            m.metadata_json
        FROM downloads d
        LEFT JOIN engine_metadata m ON m.task_id = d.id
        ORDER BY d.created_at DESC
        ",
    )?;
    let rows = stmt.query_map([], row_to_task)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

pub fn delete_task(conn: &Connection, id: &str) -> Result<()> {
    conn.execute("DELETE FROM downloads WHERE id = ?1", params![id])?;
    Ok(())
}

/// On application startup after a crash or forced shutdown, recover tasks that were
/// mid-flight back to `Paused` (zeroing live speeds) so the user or queue can safely resume them.
pub fn recover_interrupted_tasks(conn: &Connection) -> Result<usize> {
    let now = Utc::now().to_rfc3339();
    let changed = conn.execute(
        "
        UPDATE downloads
        SET status = 'paused',
            speed_bps = 0,
            upload_speed_bps = 0,
            eta_seconds = NULL,
            updated_at = ?1
        WHERE status IN ('extracting', 'preparing', 'downloading', 'pausing', 'resuming', 'verifying', 'post_processing')
        ",
        params![now],
    )?;
    Ok(changed)
}

fn row_to_task(row: &rusqlite::Row<'_>) -> rusqlite::Result<DownloadTask> {
    let engine_str: String = row.get(3)?;
    let status_str: String = row.get(4)?;
    let cat_str: String = row.get(5)?;
    let save_dir_str: String = row.get(6)?;
    let file_path_str: String = row.get(7)?;
    let total_size: Option<i64> = row.get(8)?;
    let downloaded_size: i64 = row.get(9)?;
    let speed_bps: i64 = row.get(10)?;
    let avg_speed_bps: i64 = row.get(11)?;
    let upload_speed_bps: i64 = row.get(12)?;
    let uploaded_size: i64 = row.get(13)?;
    let eta_seconds: Option<i64> = row.get(14)?;
    let connections: i64 = row.get(15)?;
    let max_speed_bps: Option<i64> = row.get(16)?;
    let priority: i32 = row.get(17)?;
    let retry_count: i64 = row.get(18)?;
    let max_retries: i64 = row.get(19)?;
    let checksum_sha256: Option<String> = row.get(20)?;
    let checksum_verified: Option<i64> = row.get(21)?;
    let file_missing: i64 = row.get(22)?;
    let created_at: String = row.get(23)?;
    let updated_at: String = row.get(24)?;
    let started_at: Option<String> = row.get(25)?;
    let completed_at: Option<String> = row.get(26)?;
    let error_json: Option<String> = row.get(27)?;
    let metadata_json: Option<String> = row.get(28)?;

    let engine = DownloadEngineKind::from_str_lossy(&engine_str);
    let error: Option<StructuredError> = error_json
        .as_deref()
        .and_then(|j| serde_json::from_str(j).ok());
    let metadata: EngineMetadata = metadata_json
        .as_deref()
        .and_then(|j| serde_json::from_str(j).ok())
        .unwrap_or_else(|| match engine {
            DownloadEngineKind::Http => EngineMetadata::Http(Default::default()),
            DownloadEngineKind::Video => EngineMetadata::Video(Default::default()),
            DownloadEngineKind::Torrent => EngineMetadata::Torrent(Default::default()),
        });

    Ok(DownloadTask {
        id: row.get(0)?,
        name: row.get(1)?,
        url: row.get(2)?,
        engine,
        status: DownloadState::from_str_lossy(&status_str),
        category: FileCategory::from_str_lossy(&cat_str),
        save_dir: PathBuf::from(save_dir_str),
        file_path: PathBuf::from(file_path_str),
        total_size: total_size.map(|v| v.max(0) as u64),
        downloaded_size: downloaded_size.max(0) as u64,
        speed_bps: speed_bps.max(0) as u64,
        average_speed_bps: avg_speed_bps.max(0) as u64,
        upload_speed_bps: upload_speed_bps.max(0) as u64,
        uploaded_size: uploaded_size.max(0) as u64,
        eta_seconds: eta_seconds.map(|v| v.max(0) as u64),
        connections: connections.clamp(1, 64) as u16,
        max_speed_bps: max_speed_bps.map(|v| v.max(0) as u64),
        priority: Priority::from_i32(priority),
        retry_count: retry_count.max(0) as u32,
        max_retries: max_retries.max(0) as u32,
        checksum_sha256,
        checksum_verified: checksum_verified.map(|v| v != 0),
        file_missing: file_missing != 0,
        created_at: parse_dt(&created_at),
        updated_at: parse_dt(&updated_at),
        started_at: parse_opt_dt(started_at),
        completed_at: parse_opt_dt(completed_at),
        error,
        metadata,
    })
}
