use std::path::PathBuf;

use anyhow::Result;
use chrono::{DateTime, Utc};
use mdm_models::{
    ComponentInstallSource, ComponentLifecycleState, EngineBinaryInfo, ManagedEngineKind,
};
use rusqlite::{Connection, params};

pub fn upsert_engine_info(conn: &Connection, info: &EngineBinaryInfo) -> Result<()> {
    conn.execute(
        "
        INSERT INTO engine_versions (
            engine_kind, installed, healthy, path, version, latest_version, last_checked, error,
            install_source, previous_version, sha256, size_bytes, installed_at, secondary_ok, secondary_status
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
        ON CONFLICT(engine_kind) DO UPDATE SET
            installed = excluded.installed,
            healthy = excluded.healthy,
            path = excluded.path,
            version = excluded.version,
            latest_version = excluded.latest_version,
            last_checked = excluded.last_checked,
            error = excluded.error,
            install_source = excluded.install_source,
            previous_version = excluded.previous_version,
            sha256 = excluded.sha256,
            size_bytes = excluded.size_bytes,
            installed_at = excluded.installed_at,
            secondary_ok = excluded.secondary_ok,
            secondary_status = excluded.secondary_status
        ",
        params![
            info.kind.as_str(),
            if info.installed { 1_i64 } else { 0_i64 },
            if info.healthy { 1_i64 } else { 0_i64 },
            info.path.as_ref().map(|p| p.to_string_lossy().to_string()),
            info.version,
            info.latest_version,
            info.last_checked.map(|dt| dt.to_rfc3339()),
            info.error,
            info.install_source.as_str(),
            info.previous_version,
            info.sha256,
            info.size_bytes.map(|s| s as i64),
            info.installed_at.map(|dt| dt.to_rfc3339()),
            if info.secondary_binaries_ok { 1_i64 } else { 0_i64 },
            info.secondary_status,
        ],
    )?;
    Ok(())
}

pub fn list_engine_info(conn: &Connection) -> Result<Vec<EngineBinaryInfo>> {
    let mut stmt = conn.prepare(
        "
        SELECT engine_kind, installed, healthy, path, version, latest_version, last_checked, error,
               install_source, previous_version, sha256, size_bytes, installed_at, secondary_ok, secondary_status
        FROM engine_versions
        ",
    )?;
    let rows = stmt.query_map([], |row| {
        let kind_str: String = row.get(0)?;
        let kind = ManagedEngineKind::from_str_lossy(&kind_str);
        let installed = row.get::<_, i64>(1)? != 0;
        let healthy = row.get::<_, i64>(2)? != 0;
        let path_str: Option<String> = row.get(3)?;
        let version: Option<String> = row.get(4)?;
        let latest_version: Option<String> = row.get(5)?;
        let last_checked_str: Option<String> = row.get(6)?;
        let last_checked = last_checked_str.and_then(|s| {
            DateTime::parse_from_rfc3339(&s)
                .ok()
                .map(|dt| dt.with_timezone(&Utc))
        });
        let error: Option<String> = row.get(7)?;
        let source_str: String = row.get(8)?;
        let install_source = ComponentInstallSource::from_str_lossy(&source_str);
        let previous_version: Option<String> = row.get(9)?;
        let sha256: Option<String> = row.get(10)?;
        let size_bytes: Option<i64> = row.get(11)?;
        let installed_at_str: Option<String> = row.get(12)?;
        let installed_at = installed_at_str.and_then(|s| {
            DateTime::parse_from_rfc3339(&s)
                .ok()
                .map(|dt| dt.with_timezone(&Utc))
        });
        let secondary_binaries_ok = row.get::<_, i64>(13)? != 0;
        let secondary_status: Option<String> = row.get(14)?;

        let update_available = match (&version, &latest_version) {
            (Some(v), Some(l)) => v != l && !l.is_empty(),
            _ => false,
        };
        let lifecycle = if !installed {
            ComponentLifecycleState::NotInstalled
        } else if !healthy || !secondary_binaries_ok {
            ComponentLifecycleState::Corrupted
        } else if update_available {
            ComponentLifecycleState::Outdated
        } else if matches!(
            install_source,
            ComponentInstallSource::CustomOverride
                | ComponentInstallSource::SystemPath
                | ComponentInstallSource::WinGet
        ) {
            ComponentLifecycleState::ExternalOverride
        } else {
            ComponentLifecycleState::Installed
        };

        Ok(EngineBinaryInfo {
            kind,
            installed,
            healthy,
            path: path_str.map(PathBuf::from),
            version,
            latest_version,
            update_available,
            last_checked,
            error,
            previous_version,
            install_source,
            lifecycle,
            sha256,
            size_bytes: size_bytes.map(|v| v.max(0) as u64),
            installed_at,
            secondary_binaries_ok,
            secondary_status,
            license: String::new(),
            upstream_url: String::new(),
            required_by: Vec::new(),
            active_op: None,
            op_progress: None,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}
