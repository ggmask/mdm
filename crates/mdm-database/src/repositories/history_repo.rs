use std::path::PathBuf;

use anyhow::Result;
use chrono::{DateTime, Utc};
use mdm_models::{DownloadEngineKind, DownloadState, DownloadTask, FileCategory, HistoryRecord};
use rusqlite::{Connection, params, params_from_iter};

pub fn insert_history_from_task(conn: &Connection, task: &DownloadTask) -> Result<()> {
    let finished_at = task.completed_at.unwrap_or_else(Utc::now);
    conn.execute(
        "
        INSERT INTO history (
            task_id, name, url, engine, category, file_path,
            total_size, final_status, average_speed_bps, created_at, finished_at
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
        ",
        params![
            task.id,
            task.name,
            task.url,
            task.engine.as_str(),
            task.category.label(),
            task.file_path.to_string_lossy().as_ref(),
            task.total_size.map(|v| v as i64),
            task.status.as_str(),
            task.average_speed_bps as i64,
            task.created_at.to_rfc3339(),
            finished_at.to_rfc3339(),
        ],
    )?;
    Ok(())
}

pub fn query_history(
    conn: &Connection,
    search: &str,
    engine_filter: Option<DownloadEngineKind>,
    limit: usize,
    offset: usize,
) -> Result<(Vec<HistoryRecord>, usize)> {
    let mut clauses = Vec::new();
    let mut sql_params: Vec<rusqlite::types::Value> = Vec::new();

    if !search.trim().is_empty() {
        let pattern = format!("%{}%", search.trim());
        clauses.push("(name LIKE ? OR url LIKE ?)");
        sql_params.push(rusqlite::types::Value::Text(pattern.clone()));
        sql_params.push(rusqlite::types::Value::Text(pattern));
    }

    if let Some(eng) = engine_filter {
        clauses.push("engine = ?");
        sql_params.push(rusqlite::types::Value::Text(eng.as_str().to_string()));
    }

    let where_sql = if clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", clauses.join(" AND "))
    };

    let count_sql = format!("SELECT COUNT(*) FROM history {where_sql}");
    let total: i64 = conn.query_row(&count_sql, params_from_iter(sql_params.iter()), |row| {
        row.get(0)
    })?;

    let mut page_params = sql_params;
    page_params.push(rusqlite::types::Value::Integer(limit as i64));
    page_params.push(rusqlite::types::Value::Integer(offset as i64));

    let query_sql = format!(
        "
        SELECT id, task_id, name, url, engine, category, file_path,
               total_size, final_status, average_speed_bps, created_at, finished_at
        FROM history
        {where_sql}
        ORDER BY finished_at DESC, id DESC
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

        let parse_dt = |s: &str| {
            DateTime::parse_from_rfc3339(s)
                .map(|dt| dt.with_timezone(&Utc))
                .unwrap_or_else(|_| Utc::now())
        };

        Ok(HistoryRecord {
            id: row.get(0)?,
            task_id: row.get(1)?,
            name: row.get(2)?,
            url: row.get(3)?,
            engine: DownloadEngineKind::from_str_lossy(&engine_str),
            category: FileCategory::from_str_lossy(&cat_str),
            file_path: PathBuf::from(file_path_str),
            total_size: total_size.map(|v| v.max(0) as u64),
            final_status: DownloadState::from_str_lossy(&status_str),
            average_speed_bps: avg_speed.max(0) as u64,
            created_at: parse_dt(&created_str),
            finished_at: parse_dt(&finished_str),
        })
    })?;

    let mut records = Vec::new();
    for row in rows {
        records.push(row?);
    }
    Ok((records, total.max(0) as usize))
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
