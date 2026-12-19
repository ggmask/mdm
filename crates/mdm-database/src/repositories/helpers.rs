use chrono::{DateTime, TimeZone, Utc};

/// Formats a UTC timestamp as fixed-width RFC3339 with millisecond precision
/// (`YYYY-MM-DDTHH:MM:SS.sssZ`) so SQLite text ordering stays strictly chronological
/// while remaining human-readable and backward-compatible with existing rows.
pub fn format_dt(dt: DateTime<Utc>) -> String {
    dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

pub fn parse_dt(s: &str) -> Result<DateTime<Utc>, chrono::ParseError> {
    if let Ok(ms) = s.parse::<i64>()
        && let Some(dt) = Utc.timestamp_millis_opt(ms).single()
    {
        return Ok(dt);
    }
    DateTime::parse_from_rfc3339(s).map(|dt| dt.with_timezone(&Utc))
}

pub fn parse_dt_row(s: &str, col: usize) -> rusqlite::Result<DateTime<Utc>> {
    parse_dt(s).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(
            col,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("invalid timestamp '{s}': {e}"),
            )),
        )
    })
}

pub fn parse_opt_dt(s: Option<String>, col: usize) -> rusqlite::Result<Option<DateTime<Utc>>> {
    match s {
        Some(v) if !v.is_empty() => parse_dt_row(&v, col).map(Some),
        _ => Ok(None),
    }
}

pub fn escape_like(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 4);
    for ch in input.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

pub fn u64_to_i64(val: u64) -> i64 {
    i64::try_from(val).unwrap_or(i64::MAX)
}

pub fn i64_to_u64(val: i64) -> u64 {
    u64::try_from(val).unwrap_or(0)
}
