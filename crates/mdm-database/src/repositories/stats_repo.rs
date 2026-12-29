use anyhow::Result;
use chrono::Local;
use mdm_models::{CategoryStat, DailyStat, DownloadStatistics, HostStat};
use rusqlite::{Connection, params};

use crate::repositories::helpers::{i64_to_u64, u64_to_i64};

const UPSERT_STAT_SQL: &str = "
INSERT INTO statistics (kind, bucket, bytes, count)
VALUES (?1, ?2, ?3, 1)
ON CONFLICT(kind, bucket) DO UPDATE SET
    bytes = bytes + excluded.bytes,
    count = count + 1
";

pub fn record_completed(conn: &Connection, bytes: u64, host: &str, category: &str) -> Result<()> {
    let day = Local::now().format("%Y-%m-%d").to_string();
    let b = u64_to_i64(bytes);
    let mut stmt = conn.prepare(UPSERT_STAT_SQL)?;
    stmt.execute(params!["total", "all", b])?;
    stmt.execute(params!["day", day, b])?;
    if !host.is_empty() {
        stmt.execute(params!["host", host.to_ascii_lowercase(), b])?;
    }
    if !category.is_empty() {
        stmt.execute(params!["category", category, b])?;
    }
    Ok(())
}

pub fn load_statistics(
    conn: &Connection,
    top_hosts_limit: usize,
    days_limit: usize,
) -> Result<DownloadStatistics> {
    let (total_bytes, total_count): (i64, i64) = conn
        .query_row(
            "SELECT COALESCE(bytes, 0), COALESCE(count, 0) FROM statistics WHERE kind='total' AND bucket='all'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap_or((0, 0));

    let mut daily_stmt = conn.prepare(
        "SELECT bucket, bytes, count FROM statistics WHERE kind='day' ORDER BY bucket DESC LIMIT ?1",
    )?;
    let daily_rows = daily_stmt.query_map(params![days_limit as i64], |r| {
        Ok(DailyStat {
            day: r.get(0)?,
            bytes: i64_to_u64(r.get(1)?),
            count: i64_to_u64(r.get(2)?),
        })
    })?;
    let mut daily: Vec<DailyStat> = daily_rows.collect::<rusqlite::Result<_>>()?;
    daily.reverse();

    let mut host_stmt = conn.prepare(
        "SELECT bucket, bytes, count FROM statistics WHERE kind='host' ORDER BY bytes DESC LIMIT ?1",
    )?;
    let host_rows = host_stmt.query_map(params![top_hosts_limit as i64], |r| {
        Ok(HostStat {
            host: r.get(0)?,
            bytes: i64_to_u64(r.get(1)?),
            count: i64_to_u64(r.get(2)?),
        })
    })?;
    let top_hosts = host_rows.collect::<rusqlite::Result<_>>()?;

    let mut cat_stmt = conn.prepare(
        "SELECT bucket, bytes, count FROM statistics WHERE kind='category' ORDER BY bytes DESC",
    )?;
    let cat_rows = cat_stmt.query_map([], |r| {
        Ok(CategoryStat {
            category: r.get(0)?,
            bytes: i64_to_u64(r.get(1)?),
            count: i64_to_u64(r.get(2)?),
        })
    })?;
    let by_category = cat_rows.collect::<rusqlite::Result<_>>()?;

    Ok(DownloadStatistics {
        total_bytes: i64_to_u64(total_bytes),
        total_count: i64_to_u64(total_count),
        daily,
        top_hosts,
        by_category,
    })
}

pub fn clear_statistics(conn: &Connection) -> Result<()> {
    conn.execute("DELETE FROM statistics", [])?;
    Ok(())
}
