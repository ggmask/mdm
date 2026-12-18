use anyhow::{Context, Result};
use chrono::Utc;
use rusqlite::Connection;

use crate::schema::SCHEMA_V1;

pub fn run_migrations(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "
        PRAGMA journal_mode = WAL;
        PRAGMA synchronous = NORMAL;
        PRAGMA foreign_keys = ON;
        PRAGMA busy_timeout = 5000;
        ",
    )
    .context("failed to apply SQLite PRAGMAs")?;

    let has_table: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='schema_migrations')",
            [],
            |row| row.get(0),
        )
        .unwrap_or(false);

    let current_version: i64 = if has_table {
        conn.query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
            [],
            |row| row.get(0),
        )
        .unwrap_or(0)
    } else {
        0
    };

    if current_version < 1 {
        conn.execute_batch(SCHEMA_V1)
            .context("failed to apply V1 database schema")?;
        conn.execute(
            "INSERT OR REPLACE INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
            rusqlite::params![1_i64, Utc::now().to_rfc3339()],
        )?;
    }

    if current_version < 2 {
        apply_v2_component_columns(conn).context("failed to apply V2 component schema")?;
        conn.execute(
            "INSERT OR REPLACE INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
            rusqlite::params![2_i64, Utc::now().to_rfc3339()],
        )?;
    }

    Ok(())
}

fn apply_v2_component_columns(conn: &Connection) -> Result<()> {
    let mut stmt = conn.prepare("PRAGMA table_info(engine_versions)")?;
    let existing: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .filter_map(|r| r.ok())
        .collect();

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
