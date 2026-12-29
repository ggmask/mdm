use chrono::{
    DateTime, Datelike, Duration, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc,
    Weekday,
};
use mdm_models::{ScheduleRepeat, ScheduleRule};

/// Resolves a local wall-clock datetime safely across DST transitions.
/// During spring-forward gaps (nonexistent times like `02:30`), advances forward
/// in 5-minute steps until hitting the first valid local instant instead of returning `None`.
fn resolve_local_datetime(naive_dt: NaiveDateTime) -> Option<DateTime<Local>> {
    if let Some(dt) = Local.from_local_datetime(&naive_dt).earliest() {
        return Some(dt);
    }
    for extra_mins in (5..=180).step_by(5) {
        let shifted = naive_dt + Duration::minutes(extra_mins);
        if let Some(dt) = Local.from_local_datetime(&shifted).earliest() {
            return Some(dt);
        }
    }
    None
}

fn weekday_from_index(idx: u8) -> Option<Weekday> {
    match idx {
        0 => Some(Weekday::Mon),
        1 => Some(Weekday::Tue),
        2 => Some(Weekday::Wed),
        3 => Some(Weekday::Thu),
        4 => Some(Weekday::Fri),
        5 => Some(Weekday::Sat),
        6 => Some(Weekday::Sun),
        _ => None,
    }
}

/// Computes the next UTC fire time for an enabled `ScheduleRule` after `now_local`.
pub fn compute_next_run(rule: &ScheduleRule, now_local: DateTime<Local>) -> Option<DateTime<Utc>> {
    if !rule.enabled {
        return None;
    }
    let time = NaiveTime::parse_from_str(rule.start_time.trim(), "%H:%M").ok()?;
    let start_date = rule
        .start_date
        .as_deref()
        .and_then(|s| NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").ok());

    let base_date = start_date
        .unwrap_or_else(|| now_local.date_naive())
        .max(now_local.date_naive());

    match rule.repeat {
        ScheduleRepeat::Once => {
            if let Some(last) = rule.last_run_at
                && last <= now_local.with_timezone(&Utc)
                && start_date.is_none_or(|d| d <= now_local.date_naive())
            {
                return None;
            }
            let naive_dt = base_date.and_time(time);
            let local_dt = resolve_local_datetime(naive_dt)?;
            if local_dt <= now_local && rule.last_run_at.is_some() {
                return None;
            }
            if local_dt <= now_local && start_date.is_some_and(|d| d < now_local.date_naive()) {
                return None;
            }
            if local_dt <= now_local {
                // If user scheduled "Once" for a time earlier today with no start_date, schedule tomorrow.
                let next_day = (base_date + Duration::days(1)).and_time(time);
                return resolve_local_datetime(next_day).map(|dt| dt.with_timezone(&Utc));
            }
            Some(local_dt.with_timezone(&Utc))
        }
        ScheduleRepeat::Daily => next_matching_day(base_date, time, now_local, |_| true),
        ScheduleRepeat::Weekdays => next_matching_day(base_date, time, now_local, |d| {
            !matches!(d.weekday(), Weekday::Sat | Weekday::Sun)
        }),
        ScheduleRepeat::Weekly => {
            // Prefer fixed `weekly_weekday` so missed runs never drift the scheduled day.
            let target_wd = rule
                .weekly_weekday
                .and_then(weekday_from_index)
                .or_else(|| start_date.map(|d| d.weekday()))
                .unwrap_or_else(|| now_local.weekday());
            next_matching_day(base_date, time, now_local, |d| d.weekday() == target_wd)
        }
    }
}

fn next_matching_day(
    start: NaiveDate,
    time: NaiveTime,
    now_local: DateTime<Local>,
    predicate: impl Fn(NaiveDate) -> bool,
) -> Option<DateTime<Utc>> {
    for offset in 0..=14 {
        let day = start + Duration::days(offset);
        if !predicate(day) {
            continue;
        }
        let naive_dt = day.and_time(time);
        if let Some(local_dt) = resolve_local_datetime(naive_dt)
            && local_dt > now_local
        {
            return Some(local_dt.with_timezone(&Utc));
        }
    }
    None
}

/// Computes `active_until` UTC timestamp when a rule fires, from `stop_time` or `max_duration_mins`.
pub fn compute_active_until(
    rule: &ScheduleRule,
    fired_local: DateTime<Local>,
) -> Option<DateTime<Utc>> {
    let by_duration = rule
        .max_duration_mins
        .filter(|&m| m > 0)
        .map(|m| fired_local + Duration::minutes(m as i64));

    let by_stop_time = rule.stop_time.as_deref().and_then(|s| {
        let t = NaiveTime::parse_from_str(s.trim(), "%H:%M").ok()?;
        let mut dt = fired_local.date_naive().and_time(t);
        if dt <= fired_local.naive_local() {
            dt = (fired_local.date_naive() + Duration::days(1)).and_time(t);
        }
        resolve_local_datetime(dt)
    });

    match (by_duration, by_stop_time) {
        (Some(a), Some(b)) => Some(a.min(b).with_timezone(&Utc)),
        (Some(a), None) => Some(a.with_timezone(&Utc)),
        (None, Some(b)) => Some(b.with_timezone(&Utc)),
        (None, None) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mdm_models::{QueueKind, ScheduleAction};

    #[test]
    fn weekly_rule_honors_fixed_weekday() {
        // Wednesday 2026-12-23 12:00 local, rule pinned to Monday (0).
        let now_naive = NaiveDate::from_ymd_opt(2026, 12, 23)
            .unwrap()
            .and_hms_opt(12, 0, 0)
            .unwrap();
        let now_local = resolve_local_datetime(now_naive).unwrap();
        let rule = ScheduleRule {
            id: "w1".into(),
            name: "Mon".into(),
            enabled: true,
            action: ScheduleAction::StartQueue,
            queue_kind: Some(QueueKind::General),
            target_task_id: None,
            start_date: None,
            start_time: "08:00".into(),
            stop_time: None,
            max_duration_mins: None,
            repeat: ScheduleRepeat::Weekly,
            auto_pause_on_stop: false,
            auto_resume: false,
            last_run_at: None,
            next_run_at: None,
            active_until: None,
            weekly_weekday: Some(0), // Monday
            post_action: mdm_models::PostQueueAction::None,
            post_action_command: None,
        };
        let next = compute_next_run(&rule, now_local).expect("next run");
        let next_local = next.with_timezone(&Local);
        assert_eq!(next_local.weekday(), Weekday::Mon);
    }
}
