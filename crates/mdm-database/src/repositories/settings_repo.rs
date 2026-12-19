use anyhow::{Context, Result};
use chrono::Utc;
use mdm_models::AppSettings;
use rusqlite::{Connection, OptionalExtension, params};

use crate::repositories::helpers::format_dt;

pub fn save_settings(conn: &mut Connection, settings: &AppSettings) -> Result<()> {
    let json = serde_json::to_string(settings).context("serialize app settings")?;
    let tx = conn.transaction().context("begin save_settings tx")?;
    tx.execute(
        "
        INSERT INTO settings (key, value_json, updated_at)
        VALUES ('app_settings', ?1, ?2)
        ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at
        ",
        params![json, format_dt(Utc::now())],
    )?;
    tx.commit().context("commit save_settings tx")?;
    Ok(())
}

pub fn load_settings(conn: &Connection) -> Result<Option<AppSettings>> {
    let json: Option<String> = conn
        .query_row(
            "SELECT value_json FROM settings WHERE key = 'app_settings'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    match json {
        Some(s) => {
            let parsed = serde_json::from_str(&s)
                .context("stored app_settings JSON is corrupted or incompatible")?;
            Ok(Some(parsed))
        }
        None => Ok(None),
    }
}
