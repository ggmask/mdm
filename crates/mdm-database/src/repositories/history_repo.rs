use std::path::PathBuf;

use anyhow::{Context, Result};
use chrono::Utc;
use mdm_models::{DownloadEngineKind, DownloadState, DownloadTask, FileCategory, HistoryRecord};
use rusqlite::{Connection, params, params_from_iter};

use crate::repositories::helpers::{escape_like, format_dt, i64_to_u64, parse_dt_row, u64_to_i64};

const INSERT_HISTORY_SQL: &str = "
    INSERT INTO history (
        task_id, name, url, engine, category, file_path,
        total_size, final_status, average_speed_bps, created_at, finished_at
    ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
";

pub fn insert_history_from_task(conn: &Connection, task: &DownloadTask) -> Result<()> {
    let finished_at = task.completed_at.unwrap_or_else(Utc::now);
    let mut stmt = conn.prepare(INSERT_HISTORY_SQL)?;
    stmt.execute(params![
        task.id,
        task.name,
        task.url,
        task.engine.as_str(),
        task.category.label(),
        task.file_path.to_string_lossy().as_ref(),
        task.total_size.map(u64_to_i64),
        task.status.as_str(),
        u64_to_i64(task.average_speed_bps),
        format_dt(task.created_at),
        format_dt(finished_at),
    ])?;
    Ok(())
}

pub fn batch_insert_history(conn: &mut Connection, tasks: &[DownloadTask]) -> Result<()> {
    if tasks.is_empty() {
        return Ok(());
    }
    let tx = conn
        .transaction()
        .context("begin batch_insert_history tx")?;
    {
        let mut stmt = tx.prepare(INSERT_HISTORY_SQL)?;
        for task in tasks {
            let finished_at = task.completed_at.unwrap_or_else(Utc::now);
            stmt.execute(params![
                task.id,
                task.name,
                task.url,
                task.engine.as_str(),
                task.category.label(),
                task.file_path.to_string_lossy().as_ref(),
                task.total_size.map(u64_to_i64),
                task.status.as_str(),
                u64_to_i64(task.average_speed_bps),
                format_dt(task.created_at),
                format_dt(finished_at),
            ])?;
        }
    }
    tx.commit().context("commit batch_insert_history tx")?;
    Ok(())
}

pub fn query_history(
    conn: &Connection,
    search: &str,
    engine_filter: Option<DownloadEngineKind>,
    limit: usize,
    offset: usize,
) -> Result<(Vec<HistoryRecord>, usize)> {
    let trimmed = search.trim();
    let mut clauses = Vec::new();
    let mut sql_params: Vec<rusqlite::types::Value> = Vec::new();

    if !trimmed.is_empty() {
        if trimmed.chars().count() >= 3 {
            // Quote literal search text for FTS5 trigram substring match.
            let quoted = format!("\"{}\"", trimmed.replace('"', "\"\""));
            clauses.push("h.id IN (SELECT rowid FROM history_fts WHERE history_fts MATCH ?)");
            sql_params.push(rusqlite::types::Value::Text(quoted));
        } else {
            let pattern = format!("%{}%", escape_like(trimmed));
            clauses.push("(h.name LIKE ? ESCAPE '\\' OR h.url LIKE ? ESCAPE '\\')");
            sql_params.push(rusqlite::types::Value::Text(pattern.clone()));
            sql_params.push(rusqlite::types::Value::Text(pattern));
        }
    }

    if let Some(eng) = engine_filter {
        clauses.push("h.engine = ?");
        sql_params.push(rusqlite::types::Value::Text(eng.as_str().to_string()));
    }

    let where_sql = if clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", clauses.join(" AND "))
    };

    let count_sql = format!("SELECT COUNT(*) FROM history h {where_sql}");
    let total: i64 = conn.query_row(&count_sql, params_from_iter(sql_params.iter()), |row| {
        row.get(0)
    })?;

    let mut page_params = sql_params;
    page_params.push(rusqlite::types::Value::Integer(u64_to_i64(limit as u64)));
    page_params.push(rusqlite::types::Value::Integer(u64_to_i64(offset as u64)));

    let query_sql = format!(
        "
        SELECT h.id, h.task_id, h.name, h.url, h.engine, h.category, h.file_path,
               h.total_size, h.final_status, h.average_speed_bps, h.created_at, h.finished_at
        FROM history h
        {where_sql}
        ORDER BY h.finished_at DESC, h.id DESC
        LIMIT ? OFFSET ?
        "
    );

    let mut stmt = conn.prepare(&query_sql)?;
    let rows = stmt.query_map(params_from_iter(page_params.iter()), |row| {
        let engine_str: String = row.get(4)?;
        let cat_str: String = row.get(5)?;
        let file_path_str: String = row.get(6)?;
        let total_size: Option<i64> = row.get(7)?;
        let status_str: String = row.get(8)?;
        let avg_speed: i64 = row.get(9)?;
        let created_str: String = row.get(10)?;
        let finished_str: String = row.get(11)?;

        Ok(HistoryRecord {
            id: row.get(0)?,
            task_id: row.get(1)?,
            name: row.get(2)?,
            url: row.get(3)?,
            engine: DownloadEngineKind::from_str_lossy(&engine_str),
            category: FileCategory::from_str_lossy(&cat_str),
            file_path: PathBuf::from(file_path_str),
            total_size: total_size.map(i64_to_u64),
            final_status: DownloadState::from_str_lossy(&status_str),
            average_speed_bps: i64_to_u64(avg_speed),
            created_at: parse_dt_row(&created_str, 10)?,
            finished_at: parse_dt_row(&finished_str, 11)?,
        })
    })?;

    let mut records = Vec::new();
    for row in rows {
        records.push(row?);
    }
    Ok((records, usize::try_from(total.max(0)).unwrap_or(0)))
}

pub fn clear_history(conn: &Connection) -> Result<()> {
    conn.execute("DELETE FROM history", [])?;
    Ok(())
}

pub fn clear_failed_and_cancelled_history(conn: &Connection) -> Result<usize> {
    let deleted = conn.execute(
        "DELETE FROM history WHERE final_status IN ('failed', 'cancelled')",
        [],
    )?;
    Ok(deleted)
}

pub fn delete_history_record(conn: &Connection, id: i64) -> Result<bool> {
    let deleted = conn.execute("DELETE FROM history WHERE id = ?1", [id])?;
    Ok(deleted > 0)
}
