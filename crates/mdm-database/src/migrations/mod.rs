use anyhow::{Context, Result};
use chrono::Utc;
use rusqlite::Connection;

use crate::repositories::helpers::format_dt;
use crate::schema::{SCHEMA_V1, SCHEMA_V3_INDEXES_AND_FTS, SCHEMA_V4_PRISM_PARITY};

pub fn run_migrations(conn: &mut Connection) -> Result<()> {
    conn.execute_batch(
        "
        PRAGMA journal_mode = WAL;
        PRAGMA synchronous = NORMAL;
        PRAGMA foreign_keys = ON;
        PRAGMA busy_timeout = 5000;
        PRAGMA cache_size = -2000;
        PRAGMA temp_store = MEMORY;
        ",
    )
    .context("failed to apply SQLite PRAGMAs")?;

    let has_table: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='schema_migrations')",
            [],
            |row| row.get(0),
        )
        .context("failed to check schema_migrations table")?;

    let current_version: i64 = if has_table {
        conn.query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
            [],
            |row| row.get(0),
        )
        .context("failed to read current schema version")?
    } else {
        0
    };

    if current_version < 1 {
        let tx = conn.transaction().context("begin V1 migration")?;
        tx.execute_batch(SCHEMA_V1)
            .context("failed to apply V1 database schema")?;
        tx.execute(
            "INSERT OR REPLACE INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
            rusqlite::params![1_i64, format_dt(Utc::now())],
        )?;
        tx.commit().context("commit V1 migration")?;
    }

    if current_version < 2 {
        let tx = conn.transaction().context("begin V2 migration")?;
        apply_v2_component_columns(&tx).context("failed to apply V2 component schema")?;
        tx.execute(
            "INSERT OR REPLACE INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
            rusqlite::params![2_i64, format_dt(Utc::now())],
        )?;
        tx.commit().context("commit V2 migration")?;
    }

    if current_version < 3 {
        let tx = conn.transaction().context("begin V3 migration")?;
        apply_v3_upgrades(&tx).context("failed to apply V3 schema upgrades")?;
        tx.execute(
            "INSERT OR REPLACE INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
            rusqlite::params![3_i64, format_dt(Utc::now())],
        )?;
        tx.commit().context("commit V3 migration")?;
    }

    if current_version < 4 {
        let tx = conn.transaction().context("begin V4 migration")?;
        apply_v4_prism_parity(&tx).context("failed to apply V4 schema upgrades")?;
        tx.execute(
            "INSERT OR REPLACE INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
            rusqlite::params![4_i64, format_dt(Utc::now())],
        )?;
        tx.commit().context("commit V4 migration")?;
    }

    Ok(())
}

fn table_columns(conn: &Connection, table: &str) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
    let mut existing = Vec::new();
    for r in rows {
        existing.push(r?);
    }
    Ok(existing)
}

fn apply_v2_component_columns(conn: &Connection) -> Result<()> {
    let existing = table_columns(conn, "engine_versions")?;

    let additions = [
        ("install_source", "TEXT NOT NULL DEFAULT 'not_found'"),
        ("previous_version", "TEXT"),
        ("sha256", "TEXT"),
        ("size_bytes", "INTEGER"),
        ("installed_at", "TEXT"),
        ("secondary_ok", "INTEGER NOT NULL DEFAULT 1"),
        ("secondary_status", "TEXT"),
    ];

    for (col, def) in additions {
        if !existing.iter().any(|c| c.eq_ignore_ascii_case(col)) {
            conn.execute(
                &format!("ALTER TABLE engine_versions ADD COLUMN {col} {def}"),
                [],
            )?;
        }
    }
    Ok(())
}

fn apply_v3_upgrades(conn: &Connection) -> Result<()> {
    // 1. Add fixed weekly weekday column so missed runs never drift schedule day.
    let sched_cols = table_columns(conn, "schedules")?;
    if !sched_cols
        .iter()
        .any(|c| c.eq_ignore_ascii_case("weekly_weekday"))
    {
        conn.execute(
            "ALTER TABLE schedules ADD COLUMN weekly_weekday INTEGER",
            [],
        )?;
    }

    // 2. Drop orphaned events and obsolete indexes/shadow tables.
    conn.execute_batch(
        "
        DELETE FROM events WHERE task_id NOT IN (SELECT id FROM downloads);
        DROP INDEX IF EXISTS idx_history_name;
        DROP INDEX IF EXISTS idx_history_finished;
        ",
    )?;

    // 3. Apply new composite/search indexes and FTS5 trigram index for 100k+ history search.
    conn.execute_batch(SCHEMA_V3_INDEXES_AND_FTS)?;
    Ok(())
}

fn apply_v4_prism_parity(conn: &Connection) -> Result<()> {
    let dl_cols = table_columns(conn, "downloads")?;
    for (col, def) in [
        ("pinned", "INTEGER NOT NULL DEFAULT 0"),
        ("trashed", "INTEGER NOT NULL DEFAULT 0"),
        ("mirrors_json", "TEXT NOT NULL DEFAULT '[]'"),
    ] {
        if !dl_cols.iter().any(|c| c.eq_ignore_ascii_case(col)) {
            conn.execute(&format!("ALTER TABLE downloads ADD COLUMN {col} {def}"), [])?;
        }
    }

    let sched_cols = table_columns(conn, "schedules")?;
    for (col, def) in [
        ("post_action", "TEXT NOT NULL DEFAULT 'none'"),
        ("post_action_command", "TEXT"),
    ] {
        if !sched_cols.iter().any(|c| c.eq_ignore_ascii_case(col)) {
            conn.execute(&format!("ALTER TABLE schedules ADD COLUMN {col} {def}"), [])?;
        }
    }

    conn.execute_batch(SCHEMA_V4_PRISM_PARITY)?;
    Ok(())
}
