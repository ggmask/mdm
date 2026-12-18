use anyhow::Result;
use mdm_models::{DownloadSegment, SegmentState};
use rusqlite::{Connection, params};

pub fn replace_segments(
    conn: &Connection,
    task_id: &str,
    segments: &[DownloadSegment],
) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "DELETE FROM download_segments WHERE task_id = ?1",
        params![task_id],
    )?;
    for seg in segments {
        tx.execute(
            "
            INSERT INTO download_segments (
                task_id, segment_index, start_byte, end_byte, downloaded_bytes, state
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ",
            params![
                task_id,
                seg.segment_index as i64,
                seg.start_byte as i64,
                seg.end_byte as i64,
                seg.downloaded_bytes as i64,
                seg.state.as_str(),
            ],
        )?;
    }
    tx.commit()?;
    Ok(())
}

pub fn update_segment_progress(
    conn: &Connection,
    task_id: &str,
    segments: &[DownloadSegment],
) -> Result<()> {
    if segments.is_empty() {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    for seg in segments {
        tx.execute(
            "
            UPDATE download_segments
            SET downloaded_bytes = ?1, state = ?2
            WHERE task_id = ?3 AND segment_index = ?4
            ",
            params![
                seg.downloaded_bytes as i64,
                seg.state.as_str(),
                task_id,
                seg.segment_index as i64,
            ],
        )?;
    }
    tx.commit()?;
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
    let rows = stmt.query_map(params![task_id], |row| {
        let state_str: String = row.get(6)?;
        Ok(DownloadSegment {
            id: row.get(0)?,
            task_id: row.get(1)?,
            segment_index: row.get::<_, i64>(2)?.max(0) as u16,
            start_byte: row.get::<_, i64>(3)?.max(0) as u64,
            end_byte: row.get::<_, i64>(4)?.max(0) as u64,
            downloaded_bytes: row.get::<_, i64>(5)?.max(0) as u64,
            state: SegmentState::from_str_lossy(&state_str),
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}
