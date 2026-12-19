use std::collections::HashMap;

use anyhow::{Context, Result};
use mdm_models::{DownloadSegment, SegmentState};
use rusqlite::{Connection, params};

use crate::repositories::helpers::{i64_to_u64, u64_to_i64};

pub fn replace_segments(
    conn: &mut Connection,
    task_id: &str,
    segments: &[DownloadSegment],
) -> Result<()> {
    let tx = conn.transaction().context("begin replace_segments tx")?;
    tx.execute(
        "DELETE FROM download_segments WHERE task_id = ?1",
        params![task_id],
    )?;
    if !segments.is_empty() {
        let mut stmt = tx.prepare(
            "
            INSERT INTO download_segments (
                task_id, segment_index, start_byte, end_byte, downloaded_bytes, state
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ",
        )?;
        for seg in segments {
            stmt.execute(params![
                task_id,
                i64::from(seg.segment_index),
                u64_to_i64(seg.start_byte),
                u64_to_i64(seg.end_byte),
                u64_to_i64(seg.downloaded_bytes),
                seg.state.as_str(),
            ])?;
        }
    }
    tx.commit().context("commit replace_segments tx")?;
    Ok(())
}

pub fn update_segment_progress(
    conn: &mut Connection,
    task_id: &str,
    segments: &[DownloadSegment],
) -> Result<()> {
    if segments.is_empty() {
        return Ok(());
    }
    let tx = conn
        .transaction()
        .context("begin update_segment_progress tx")?;
    {
        let mut stmt = tx.prepare(
            "
            UPDATE download_segments
            SET downloaded_bytes = ?1, state = ?2
            WHERE task_id = ?3 AND segment_index = ?4
            ",
        )?;
        for seg in segments {
            stmt.execute(params![
                u64_to_i64(seg.downloaded_bytes),
                seg.state.as_str(),
                task_id,
                i64::from(seg.segment_index),
            ])?;
        }
    }
    tx.commit().context("commit update_segment_progress tx")?;
    Ok(())
}

pub fn list_segments(conn: &Connection, task_id: &str) -> Result<Vec<DownloadSegment>> {
    let mut stmt = conn.prepare(
        "
        SELECT id, task_id, segment_index, start_byte, end_byte, downloaded_bytes, state
        FROM download_segments
        WHERE task_id = ?1
        ORDER BY segment_index ASC
        ",
    )?;
    let rows = stmt.query_map(params![task_id], row_to_segment)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// Bulk-loads all segments grouped by `task_id` in a single query to avoid N+1
/// lookups during startup and database restore hydration.
pub fn list_all_segments(conn: &Connection) -> Result<HashMap<String, Vec<DownloadSegment>>> {
    let mut stmt = conn.prepare(
        "
        SELECT id, task_id, segment_index, start_byte, end_byte, downloaded_bytes, state
        FROM download_segments
        ORDER BY task_id ASC, segment_index ASC
        ",
    )?;
    let rows = stmt.query_map([], row_to_segment)?;
    let mut map: HashMap<String, Vec<DownloadSegment>> = HashMap::new();
    for row in rows {
        let seg = row?;
        map.entry(seg.task_id.clone()).or_default().push(seg);
    }
    Ok(map)
}

fn row_to_segment(row: &rusqlite::Row<'_>) -> rusqlite::Result<DownloadSegment> {
    let state_str: String = row.get(6)?;
    Ok(DownloadSegment {
        id: row.get(0)?,
        task_id: row.get(1)?,
        segment_index: u16::try_from(row.get::<_, i64>(2)?.max(0)).unwrap_or(0),
        start_byte: i64_to_u64(row.get(3)?),
        end_byte: i64_to_u64(row.get(4)?),
        downloaded_bytes: i64_to_u64(row.get(5)?),
        state: SegmentState::from_str_lossy(&state_str),
    })
}
