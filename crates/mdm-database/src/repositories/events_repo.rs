use anyhow::Result;
use chrono::{DateTime, Utc};
use mdm_models::TaskEventRecord;
use rusqlite::{Connection, params};

pub fn append_event(
    conn: &Connection,
    task_id: &str,
    event_type: &str,
    message: &str,
) -> Result<()> {
    conn.execute(
        "
        INSERT INTO events (task_id, event_type, message, created_at)
        VALUES (?1, ?2, ?3, ?4)
        ",
        params![task_id, event_type, message, Utc::now().to_rfc3339()],
    )?;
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
    let rows = stmt.query_map(params![task_id, limit as i64], |row| {
        let created_str: String = row.get(4)?;
        let created_at = DateTime::parse_from_rfc3339(&created_str)
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or_else(|_| Utc::now());
        Ok(TaskEventRecord {
            id: row.get(0)?,
            task_id: row.get(1)?,
            event_type: row.get(2)?,
            message: row.get(3)?,
            created_at,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}
