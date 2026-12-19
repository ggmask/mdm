use anyhow::{Context, Result};
use chrono::Utc;
use mdm_models::{Priority, QueueConfig, QueueItem, QueueKind};
use rusqlite::{Connection, OptionalExtension, params};

use crate::repositories::helpers::{format_dt, parse_dt_row};

pub fn upsert_queue_item(conn: &Connection, item: &QueueItem) -> Result<()> {
    conn.execute(
        "
        INSERT INTO queue_items (task_id, queue_kind, position, priority, added_at)
        VALUES (?1, ?2, ?3, ?4, ?5)
        ON CONFLICT(task_id) DO UPDATE SET
            queue_kind = excluded.queue_kind,
            position = excluded.position,
            priority = excluded.priority
        ",
        params![
            item.task_id,
            item.queue_kind.as_str(),
            item.position,
            item.priority.as_i32(),
            format_dt(item.added_at),
        ],
    )?;
    Ok(())
}

pub fn remove_queue_item(conn: &Connection, task_id: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM queue_items WHERE task_id = ?1",
        params![task_id],
    )?;
    Ok(())
}

pub fn list_queue_items(conn: &Connection) -> Result<Vec<QueueItem>> {
    let mut stmt = conn.prepare(
        "
        SELECT task_id, queue_kind, position, priority, added_at
        FROM queue_items
        ORDER BY queue_kind ASC, priority DESC, position ASC
        ",
    )?;
    let rows = stmt.query_map([], |row| {
        let kind_str: String = row.get(1)?;
        let priority_i32: i32 = row.get(3)?;
        let added_str: String = row.get(4)?;
        let added_at = parse_dt_row(&added_str, 4)?;
        Ok(QueueItem {
            task_id: row.get(0)?,
            queue_kind: QueueKind::from_str_lossy(&kind_str),
            position: row.get(2)?,
            priority: Priority::from_i32(priority_i32),
            added_at,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

pub fn next_position(conn: &Connection, kind: QueueKind) -> Result<i64> {
    let max_pos: i64 = conn.query_row(
        "SELECT COALESCE(MAX(position), 0) FROM queue_items WHERE queue_kind = ?1",
        params![kind.as_str()],
        |row| row.get(0),
    )?;
    Ok(max_pos + 1)
}

pub fn save_queue_config(conn: &Connection, cfg: &QueueConfig) -> Result<()> {
    let json = serde_json::to_string(cfg).context("serialize queue_config")?;
    conn.execute(
        "
        INSERT INTO settings (key, value_json, updated_at)
        VALUES ('queue_config', ?1, ?2)
        ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at
        ",
        params![json, format_dt(Utc::now())],
    )?;
    Ok(())
}

pub fn load_queue_config(conn: &Connection) -> Result<Option<QueueConfig>> {
    let json: Option<String> = conn
        .query_row(
            "SELECT value_json FROM settings WHERE key = 'queue_config'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    match json {
        Some(s) => {
            let parsed = serde_json::from_str(&s)
                .context("stored queue_config JSON is corrupted or incompatible")?;
            Ok(Some(parsed))
        }
        None => Ok(None),
    }
}
