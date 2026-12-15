//! A-share trading sessions in Asia/Shanghai (UTC+8, no daylight saving).
//!
//! Public holidays are not modelled: the window keeps polling on weekdays and
//! a closed market is inferred from the data itself (see `FeedHealth`).

use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Datelike, FixedOffset, NaiveDateTime, TimeZone, Timelike, Weekday};

const CN_OFFSET_SECONDS: i32 = 8 * 3600;

/// Asia/Shanghai, the only zone this app parses or renders.
///
/// A fixed offset has no daylight saving and no ambiguity, so it cannot fail:
/// `east_opt` only rejects an absolute offset of 24 hours or more.
pub fn market_offset() -> FixedOffset {
    FixedOffset::east_opt(CN_OFFSET_SECONDS).expect("+08:00 is a valid fixed offset")
}

/// A market wall-clock time as Unix milliseconds. A fixed offset has no gap and
/// no repeated hour, so this cannot fail.
pub fn market_ms(naive: NaiveDateTime) -> i64 {
    naive
        .and_local_timezone(market_offset())
        .earliest()
        .expect("a fixed offset resolves every local time")
        .timestamp_millis()
}

/// Wall-clock milliseconds since the Unix epoch.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the system clock is set after 1970")
        .as_millis() as i64
}

/// 09:15 — the opening call auction starts taking orders.
const CALL_AUCTION_OPEN: (u32, u32) = (9, 15);
/// 09:25 — the opening price prints; continuous trading still waits for 09:30.
const CALL_AUCTION_CLOSE: (u32, u32) = (9, 25);
/// 09:30
const MORNING_OPEN: (u32, u32) = (9, 30);
/// 11:30
const MORNING_CLOSE: (u32, u32) = (11, 30);
/// 13:00
const AFTERNOON_OPEN: (u32, u32) = (13, 0);
/// 14:57 — continuous trading stops and the closing call auction runs.
const CLOSING_AUCTION_OPEN: (u32, u32) = (14, 57);
/// 15:00
const AFTERNOON_CLOSE: (u32, u32) = (15, 0);
/// 15:05 — after-hours fixed-price trading opens, at the day's closing price.
const AFTER_HOURS_OPEN: (u32, u32) = (15, 5);
/// 15:30
const AFTER_HOURS_CLOSE: (u32, u32) = (15, 30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    Weekend,
    PreOpen,
    /// 09:15–09:25: orders are matched into an opening price, nothing trades.
    CallAuction,
    Morning,
    Lunch,
    Afternoon,
    /// 14:57–15:00: the closing price is being decided, nothing trades.
    ClosingAuction,
    /// 15:00–15:30. After 15:05 every A-share also has fixed-price after-hours
    /// trading, which prints volume at the closing price without moving it.
    AfterHours,
    /// 15:05–15:30: fixed-price trading, every trade at the day's close.
    AfterHoursTrading,
}

impl SessionState {
    /// Whether continuous trading is running, which is the question the quote
    /// feed cares about: during an auction the last price does not move.
    pub fn is_open(self) -> bool {
        matches!(self, SessionState::Morning | SessionState::Afternoon)
    }

    pub fn label(self) -> &'static str {
        match self {
            SessionState::Weekend => "周末休市",
            SessionState::PreOpen => "待开盘",
            SessionState::CallAuction => "集合竞价",
            SessionState::Morning => "交易中",
            SessionState::Lunch => "午间休市",
            SessionState::Afternoon => "交易中",
            SessionState::ClosingAuction => "收盘竞价",
            SessionState::AfterHours => "已收盘",
            SessionState::AfterHoursTrading => "盘后交易",
        }
    }
}

/// A Unix-millisecond instant read as market time. `None` only for an instant
/// outside the range `DateTime` can represent.
pub fn market_time(ms: i64) -> Option<DateTime<FixedOffset>> {
    let seconds = ms.div_euclid(1000);
    let nanos = ms.rem_euclid(1000) as u32 * 1_000_000;
    market_offset().timestamp_opt(seconds, nanos).single()
}

/// Current session for a Unix-millisecond instant.
pub fn session_state(ms: i64) -> SessionState {
    let Some(now) = market_time(ms) else {
        return SessionState::AfterHours;
    };
    if matches!(now.weekday(), Weekday::Sat | Weekday::Sun) {
        return SessionState::Weekend;
    }
    let minutes = now.hour() * 60 + now.minute();
    let at = |(hour, minute): (u32, u32)| hour * 60 + minute;
    if minutes < at(CALL_AUCTION_OPEN) {
        SessionState::PreOpen
    } else if minutes < at(CALL_AUCTION_CLOSE) {
        SessionState::CallAuction
    } else if minutes < at(MORNING_OPEN) {
        // The opening price is known but nothing trades until 09:30.
        SessionState::PreOpen
    } else if minutes < at(MORNING_CLOSE) {
        SessionState::Morning
    } else if minutes < at(AFTERNOON_OPEN) {
        SessionState::Lunch
    } else if minutes < at(CLOSING_AUCTION_OPEN) {
        SessionState::Afternoon
    } else if minutes < at(AFTERNOON_CLOSE) {
        SessionState::ClosingAuction
    } else if minutes < at(AFTER_HOURS_OPEN) {
        // The close is printed; the fixed-price session has not opened yet.
        SessionState::AfterHours
    } else if minutes < at(AFTER_HOURS_CLOSE) {
        SessionState::AfterHoursTrading
    } else {
        SessionState::AfterHours
    }
}

pub fn is_market_open(ms: i64) -> bool {
    session_state(ms).is_open()
}

/// Whether the exchange is taking orders right now: 09:15–11:30 and 13:00–15:00
/// on a weekday. This is the window the quote loop polls in; everything outside
/// it gets a single refresh at the edge instead.
pub fn in_trading_window(ms: i64) -> bool {
    let Some(now) = market_time(ms) else {
        return false;
    };
    if matches!(now.weekday(), Weekday::Sat | Weekday::Sun) {
        return false;
    }
    let minutes = now.hour() * 60 + now.minute();
    let at = |(hour, minute): (u32, u32)| hour * 60 + minute;
    (minutes >= at(CALL_AUCTION_OPEN) && minutes < at(MORNING_CLOSE))
        || (minutes >= at(AFTERNOON_OPEN) && minutes < at(AFTERNOON_CLOSE))
}

/// The next instant a trading window opens or closes, strictly after `ms`.
///
/// The caller wakes there and refreshes once. That is what gets the closing
/// price: it is determined at 15:00, so the last tick of the day has to land
/// just after 15:00 and not before.
pub fn next_window_edge(ms: i64) -> i64 {
    let Some(now) = market_time(ms) else {
        return ms + 60_000;
    };
    let offset = now.timezone();
    let today = now.date_naive();
    for day_offset in 0..8u64 {
        let date = today + chrono::Days::new(day_offset);
        if matches!(date.weekday(), Weekday::Sat | Weekday::Sun) {
            continue;
        }
        for (hour, minute) in [
            CALL_AUCTION_OPEN,
            MORNING_CLOSE,
            AFTERNOON_OPEN,
            AFTERNOON_CLOSE,
        ] {
            let Some(edge) = offset
                .with_ymd_and_hms(date.year(), date.month(), date.day(), hour, minute, 0)
                .single()
            else {
                continue;
            };
            if edge.timestamp_millis() > ms {
                return edge.timestamp_millis();
            }
        }
    }
    ms + 60_000
}

/// `2026-12-02 15:04:05` in market time, used for the "last updated" label.
pub fn format_clock(ms: i64) -> String {
    market_time(ms)
        .map(|time| time.format("%H:%M:%S").to_string())
        .unwrap_or_else(|| "--:--:--".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(hour: u32, minute: u32) -> i64 {
        // Wednesday 2026-12-02 09:30 Asia/Shanghai.
        market_offset()
            .with_ymd_and_hms(2026, 12, 2, hour, minute, 0)
            .single()
            .unwrap()
            .timestamp_millis()
    }

    #[test]
    fn sessions_follow_a_share_hours() {
        assert_eq!(session_state(at(9, 0)), SessionState::PreOpen);
        assert_eq!(session_state(at(9, 14)), SessionState::PreOpen);
        // 09:15–09:25 matches orders into an opening price.
        assert_eq!(session_state(at(9, 15)), SessionState::CallAuction);
        assert_eq!(session_state(at(9, 24)), SessionState::CallAuction);
        // The price is known, but nothing trades until 09:30.
        assert_eq!(session_state(at(9, 25)), SessionState::PreOpen);
        assert_eq!(session_state(at(9, 29)), SessionState::PreOpen);
        assert_eq!(session_state(at(9, 30)), SessionState::Morning);
        assert_eq!(session_state(at(11, 29)), SessionState::Morning);
        assert_eq!(session_state(at(11, 30)), SessionState::Lunch);
        assert_eq!(session_state(at(12, 59)), SessionState::Lunch);
        assert_eq!(session_state(at(13, 0)), SessionState::Afternoon);
        assert_eq!(session_state(at(14, 56)), SessionState::Afternoon);
        // 14:57–15:00 decides the closing price.
        assert_eq!(session_state(at(14, 57)), SessionState::ClosingAuction);
        assert_eq!(session_state(at(14, 59)), SessionState::ClosingAuction);
        assert_eq!(session_state(at(15, 0)), SessionState::AfterHours);
        assert_eq!(session_state(at(15, 4)), SessionState::AfterHours);
        // 15:05–15:30 fixed-price trading: every A-share since 2026-07-06.
        assert_eq!(session_state(at(15, 5)), SessionState::AfterHoursTrading);
        assert_eq!(session_state(at(15, 29)), SessionState::AfterHoursTrading);
        assert_eq!(session_state(at(15, 30)), SessionState::AfterHours);
    }

    #[test]
    fn the_trading_window_excludes_the_lunch_break() {
        assert!(!in_trading_window(at(9, 14)));
        assert!(in_trading_window(at(9, 15)));
        assert!(in_trading_window(at(11, 29)));
        assert!(!in_trading_window(at(11, 30)));
        assert!(!in_trading_window(at(12, 59)));
        assert!(in_trading_window(at(13, 0)));
        assert!(in_trading_window(at(14, 59)));
        assert!(!in_trading_window(at(15, 0)));
    }

    #[test]
    fn the_next_edge_closes_or_opens_a_window() {
        // at() is a Wednesday. 09:30 is inside the morning window.
        assert_eq!(next_window_edge(at(9, 30)), at(11, 30));
        assert_eq!(next_window_edge(at(12, 0)), at(13, 0));
        assert_eq!(next_window_edge(at(14, 0)), at(15, 0));
        // After the close, the next edge is tomorrow's opening auction.
        assert_eq!(next_window_edge(at(15, 1)), at(9, 15) + 24 * 3600 * 1000);
    }

    #[test]
    fn a_friday_close_waits_for_monday() {
        let friday_after_close = at(15, 1) + 2 * 24 * 3600 * 1000;
        let next = next_window_edge(friday_after_close);
        let local = market_time(next).expect("market time");
        assert_eq!(local.weekday(), Weekday::Mon);
        assert_eq!((local.hour(), local.minute()), (9, 15));
    }

    #[test]
    fn only_continuous_trading_counts_as_open() {
        for (hour, minute) in [(9, 15), (9, 25), (11, 30), (12, 30), (14, 57), (15, 10)] {
            assert!(
                !is_market_open(at(hour, minute)),
                "{hour}:{minute:02} is a session, but not continuous trading"
            );
        }
        assert!(is_market_open(at(9, 30)));
        assert!(is_market_open(at(14, 56)));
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
