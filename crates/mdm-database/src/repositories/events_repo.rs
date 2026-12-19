use anyhow::Result;
use chrono::{Duration, Utc};
use mdm_models::TaskEventRecord;
use rusqlite::{Connection, params};

use crate::repositories::helpers::{format_dt, parse_dt_row, u64_to_i64};

pub fn append_event(
    conn: &Connection,
    task_id: &str,
    event_type: &str,
    message: &str,
) -> Result<()> {
    let mut stmt = conn.prepare(
        "
        INSERT INTO events (task_id, event_type, message, created_at)
        VALUES (?1, ?2, ?3, ?4)
        ",
    )?;
    stmt.execute(params![task_id, event_type, message, format_dt(Utc::now())])?;
    Ok(())
}

pub fn list_events_for_task(
    conn: &Connection,
    task_id: &str,
    limit: usize,
) -> Result<Vec<TaskEventRecord>> {
    let mut stmt = conn.prepare(
        "
        SELECT id, task_id, event_type, message, created_at
        FROM events
        WHERE task_id = ?1
        ORDER BY id DESC
        LIMIT ?2
        ",
    )?;
    let rows = stmt.query_map(params![task_id, u64_to_i64(limit as u64)], |row| {
        let created_str: String = row.get(4)?;
        Ok(TaskEventRecord {
            id: row.get(0)?,
            task_id: row.get(1)?,
            event_type: row.get(2)?,
            message: row.get(3)?,
            created_at: parse_dt_row(&created_str, 4)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

pub fn delete_events_for_task(conn: &Connection, task_id: &str) -> Result<usize> {
    let n = conn.execute("DELETE FROM events WHERE task_id = ?1", params![task_id])?;
    Ok(n)
}

pub fn prune_old_events(conn: &Connection, keep_days: i64) -> Result<usize> {
    let cutoff = format_dt(Utc::now() - Duration::days(keep_days.max(1)));
    let n = conn.execute("DELETE FROM events WHERE created_at < ?1", params![cutoff])?;
    Ok(n)
}
