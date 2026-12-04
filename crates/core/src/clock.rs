//! A-share trading sessions in Asia/Shanghai (UTC+8, no daylight saving).
//!
//! Public holidays are not modelled: the window keeps polling on weekdays and
//! a closed market is inferred from the data itself (see `FeedHealth`).

use chrono::{DateTime, Datelike, FixedOffset, TimeZone, Timelike, Weekday};

const CN_OFFSET_SECONDS: i32 = 8 * 3600;

/// 09:30
const MORNING_OPEN: (u32, u32) = (9, 30);
/// 11:30
const MORNING_CLOSE: (u32, u32) = (11, 30);
/// 13:00
const AFTERNOON_OPEN: (u32, u32) = (13, 0);
/// 15:00
const AFTERNOON_CLOSE: (u32, u32) = (15, 0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    Weekend,
    PreOpen,
    Morning,
    Lunch,
    Afternoon,
    AfterHours,
}

impl SessionState {
    pub fn is_open(self) -> bool {
        matches!(self, SessionState::Morning | SessionState::Afternoon)
    }

    pub fn label(self) -> &'static str {
        match self {
            SessionState::Weekend => "周末休市",
            SessionState::PreOpen => "待开盘",
            SessionState::Morning => "交易中",
            SessionState::Lunch => "午间休市",
            SessionState::Afternoon => "交易中",
            SessionState::AfterHours => "已收盘",
        }
    }
}

fn shanghai(ms: i64) -> Option<DateTime<FixedOffset>> {
    let offset = FixedOffset::east_opt(CN_OFFSET_SECONDS)?;
    let seconds = ms.div_euclid(1000);
    let nanos = ms.rem_euclid(1000) as u32 * 1_000_000;
    offset.timestamp_opt(seconds, nanos).single()
}

/// Current session for a Unix-millisecond instant.
pub fn session_state(ms: i64) -> SessionState {
    let Some(now) = shanghai(ms) else {
        return SessionState::AfterHours;
    };
    if matches!(now.weekday(), Weekday::Sat | Weekday::Sun) {
        return SessionState::Weekend;
    }
    let minutes = now.hour() * 60 + now.minute();
    let at = |(hour, minute): (u32, u32)| hour * 60 + minute;
    if minutes < at(MORNING_OPEN) {
        SessionState::PreOpen
    } else if minutes < at(MORNING_CLOSE) {
        SessionState::Morning
    } else if minutes < at(AFTERNOON_OPEN) {
        SessionState::Lunch
    } else if minutes < at(AFTERNOON_CLOSE) {
        SessionState::Afternoon
    } else {
        SessionState::AfterHours
    }
}

pub fn is_market_open(ms: i64) -> bool {
    session_state(ms).is_open()
}

/// `2026-12-02 15:04:05` in market time, used for the "last updated" label.
pub fn format_clock(ms: i64) -> String {
    shanghai(ms)
        .map(|time| time.format("%H:%M:%S").to_string())
        .unwrap_or_else(|| "--:--:--".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(hour: u32, minute: u32) -> i64 {
        // Wednesday 2026-12-02 09:30 Asia/Shanghai.
        let offset = FixedOffset::east_opt(CN_OFFSET_SECONDS).unwrap();
        offset
            .with_ymd_and_hms(2026, 12, 2, hour, minute, 0)
            .single()
            .unwrap()
            .timestamp_millis()
    }

    #[test]
    fn sessions_follow_a_share_hours() {
        assert_eq!(session_state(at(9, 0)), SessionState::PreOpen);
        assert_eq!(session_state(at(9, 29)), SessionState::PreOpen);
        assert_eq!(session_state(at(9, 30)), SessionState::Morning);
        assert_eq!(session_state(at(11, 29)), SessionState::Morning);
        assert_eq!(session_state(at(11, 30)), SessionState::Lunch);
        assert_eq!(session_state(at(12, 59)), SessionState::Lunch);
        assert_eq!(session_state(at(13, 0)), SessionState::Afternoon);
        assert_eq!(session_state(at(14, 59)), SessionState::Afternoon);
        assert_eq!(session_state(at(15, 0)), SessionState::AfterHours);
    }

    #[test]
    fn weekends_are_closed_all_day() {
        let saturday = at(10, 0) + 3 * 24 * 3600 * 1000;
        assert_eq!(session_state(saturday), SessionState::Weekend);
        assert!(!is_market_open(saturday));
    }

    #[test]
    fn clock_formatting_uses_market_timezone() {
        assert_eq!(format_clock(at(9, 30)), "09:30:00");
        assert_eq!(format_clock(0), "08:00:00");
    }
}
