//! Timestamp formats read from database rows.
use chrono::{DateTime, NaiveDateTime, Utc};

pub fn parse_dt(s: String) -> DateTime<Utc> {
    if let Ok(dt) = DateTime::parse_from_rfc3339(&s) {
        return dt.with_timezone(&Utc);
    }
    if let Ok(dt) = NaiveDateTime::parse_from_str(&s, "%Y-%m-%d %H:%M:%S") {
        return dt.and_utc();
    }

    tracing::warn!("Failed to parse datetime '{}', using now()", s);
    Utc::now()
}
