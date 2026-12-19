use std::path::PathBuf;

use anyhow::Result;
use mdm_models::{
    ComponentInstallSource, ComponentLifecycleState, EngineBinaryInfo, ManagedEngineKind,
};
use rusqlite::{Connection, params};

use crate::repositories::helpers::{format_dt, i64_to_u64, parse_opt_dt, u64_to_i64};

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
            info.path.as_ref().map(|p| p.to_string_lossy()),
            info.version,
            info.latest_version,
            info.last_checked.map(format_dt),
            info.error,
            info.install_source.as_str(),
            info.previous_version,
            info.sha256,
            info.size_bytes.map(u64_to_i64),
            info.installed_at.map(format_dt),
            if info.secondary_binaries_ok {
                1_i64
            } else {
                0_i64
            },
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
        let source_str: String = row.get(8)?;
        let path_str: Option<String> = row.get(3)?;
        let size_bytes: Option<i64> = row.get(11)?;

        let mut info = EngineBinaryInfo {
            kind: ManagedEngineKind::from_str_lossy(&kind_str),
            installed: row.get::<_, i64>(1)? != 0,
            healthy: row.get::<_, i64>(2)? != 0,
            path: path_str.map(PathBuf::from),
            version: row.get(4)?,
            latest_version: row.get(5)?,
            update_available: false,
            last_checked: parse_opt_dt(row.get(6)?, 6)?,
            error: row.get(7)?,
            previous_version: row.get(9)?,
            install_source: ComponentInstallSource::from_str_lossy(&source_str),
            lifecycle: ComponentLifecycleState::NotInstalled,
            sha256: row.get(10)?,
            size_bytes: size_bytes.map(i64_to_u64),
            installed_at: parse_opt_dt(row.get(12)?, 12)?,
            secondary_binaries_ok: row.get::<_, i64>(13)? != 0,
            secondary_status: row.get(14)?,
            license: String::new(),
            upstream_url: String::new(),
            required_by: Vec::new(),
            active_op: None,
            op_progress: None,
        };
        info.refresh_lifecycle();
        Ok(info)
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}
