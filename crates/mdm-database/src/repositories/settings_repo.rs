use anyhow::Result;
use chrono::Utc;
use mdm_models::AppSettings;
use rusqlite::{Connection, OptionalExtension, params};

pub fn save_settings(conn: &Connection, settings: &AppSettings) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    let json = serde_json::to_string(settings)?;
    tx.execute(
        "
        INSERT INTO settings (key, value_json, updated_at)
        VALUES ('app_settings', ?1, ?2)
        ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at
        ",
        params![json, Utc::now().to_rfc3339()],
    )?;

    for cat in &settings.categories {
        let exts = serde_json::to_string(&cat.extensions)?;
        tx.execute(
            "
            INSERT INTO categories (category, directory, extensions_json)
            VALUES (?1, ?2, ?3)
            ON CONFLICT(category) DO UPDATE SET
                directory = excluded.directory,
                extensions_json = excluded.extensions_json
            ",
            params![
                cat.category.label(),
                cat.directory.to_string_lossy().as_ref(),
                exts
            ],
        )?;
    }
    tx.commit()?;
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
    Ok(json.and_then(|s| serde_json::from_str(&s).ok()))
}
