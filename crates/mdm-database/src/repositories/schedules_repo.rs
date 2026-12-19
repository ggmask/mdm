use anyhow::Result;
use mdm_models::{QueueKind, ScheduleAction, ScheduleRepeat, ScheduleRule};
use rusqlite::{Connection, params};

use crate::repositories::helpers::{format_dt, parse_opt_dt};

pub fn upsert_schedule(conn: &Connection, rule: &ScheduleRule) -> Result<()> {
    conn.execute(
        "
        INSERT INTO schedules (
            id, name, enabled, action, queue_kind, target_task_id,
            start_date, start_time, stop_time, max_duration_mins,
            repeat, auto_pause_on_stop, auto_resume,
            last_run_at, next_run_at, active_until, weekly_weekday
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
        ON CONFLICT(id) DO UPDATE SET
            name = excluded.name,
            enabled = excluded.enabled,
            action = excluded.action,
            queue_kind = excluded.queue_kind,
            target_task_id = excluded.target_task_id,
            start_date = excluded.start_date,
            start_time = excluded.start_time,
            stop_time = excluded.stop_time,
            max_duration_mins = excluded.max_duration_mins,
            repeat = excluded.repeat,
            auto_pause_on_stop = excluded.auto_pause_on_stop,
            auto_resume = excluded.auto_resume,
            last_run_at = excluded.last_run_at,
            next_run_at = excluded.next_run_at,
            active_until = excluded.active_until,
            weekly_weekday = excluded.weekly_weekday
        ",
        params![
            rule.id,
            rule.name,
            if rule.enabled { 1_i64 } else { 0_i64 },
            rule.action.as_str(),
            rule.queue_kind.map(QueueKind::as_str),
            rule.target_task_id,
            rule.start_date,
            rule.start_time,
            rule.stop_time,
            rule.max_duration_mins.map(i64::from),
            rule.repeat.as_str(),
            if rule.auto_pause_on_stop {
                1_i64
            } else {
                0_i64
            },
            if rule.auto_resume { 1_i64 } else { 0_i64 },
            rule.last_run_at.map(format_dt),
            rule.next_run_at.map(format_dt),
            rule.active_until.map(format_dt),
            rule.weekly_weekday.map(i64::from),
        ],
    )?;
    Ok(())
}

pub fn list_schedules(conn: &Connection) -> Result<Vec<ScheduleRule>> {
    let mut stmt = conn.prepare(
        "
        SELECT id, name, enabled, action, queue_kind, target_task_id,
               start_date, start_time, stop_time, max_duration_mins,
               repeat, auto_pause_on_stop, auto_resume,
               last_run_at, next_run_at, active_until, weekly_weekday
        FROM schedules
        ORDER BY start_time ASC, name ASC
        ",
    )?;
    let rows = stmt.query_map([], |row| {
        let action_str: String = row.get(3)?;
        let queue_str: Option<String> = row.get(4)?;
        let repeat_str: String = row.get(10)?;
        let max_dur: Option<i64> = row.get(9)?;
        let weekly_wd: Option<i64> = row.get(16)?;
        Ok(ScheduleRule {
            id: row.get(0)?,
            name: row.get(1)?,
            enabled: row.get::<_, i64>(2)? != 0,
            action: ScheduleAction::from_str_lossy(&action_str),
            queue_kind: queue_str.as_deref().map(QueueKind::from_str_lossy),
            target_task_id: row.get(5)?,
            start_date: row.get(6)?,
            start_time: row.get(7)?,
            stop_time: row.get(8)?,
            max_duration_mins: max_dur.map(|v| u32::try_from(v.max(0)).unwrap_or(0)),
            repeat: ScheduleRepeat::from_str_lossy(&repeat_str),
            auto_pause_on_stop: row.get::<_, i64>(11)? != 0,
            auto_resume: row.get::<_, i64>(12)? != 0,
            last_run_at: parse_opt_dt(row.get(13)?, 13)?,
            next_run_at: parse_opt_dt(row.get(14)?, 14)?,
            active_until: parse_opt_dt(row.get(15)?, 15)?,
            weekly_weekday: weekly_wd.and_then(|v| u8::try_from(v).ok()),
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

pub fn delete_schedule(conn: &Connection, id: &str) -> Result<()> {
    conn.execute("DELETE FROM schedules WHERE id = ?1", params![id])?;
    Ok(())
}
