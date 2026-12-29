//! A-share trading sessions in Asia/Shanghai (UTC+8, no daylight saving).
//!
//! Public holidays are not bundled as a static calendar: a closed market on a
//! weekday is inferred from the newest quote's trading date during continuous
//! trading (see [`infer_market_closed`]). This also handles ad-hoc closures
//! that a hand-maintained calendar would miss.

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

/// Start of the market calendar day containing `ms`, as Unix milliseconds.
/// Used to scope an inferred holiday to the day it was observed.
pub fn market_day_start(ms: i64) -> Option<i64> {
    let date = market_time(ms)?.date_naive();
    Some(market_ms(date.and_hms_opt(0, 0, 0)?))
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

/// Whether a weekday trading session looks closed because the freshest quote
/// the provider returned still belongs to an earlier trading day.
///
/// The market date comes from the provider's own observation time, so this
/// only works for sources that expose a trading timestamp (Sina does; Eastmoney
/// is best-effort). It deliberately ignores the opening minutes: a normal
/// morning can briefly show yesterday's snapshot before the first trade, and a
/// false "holiday" would suppress polling for the rest of the session. During
/// the afternoon yesterday's date is unambiguous — today's morning would have
/// produced a current-date quote.
pub fn infer_market_closed(newest_quote_ms: Option<i64>, now_ms: i64) -> bool {
    let state = session_state(now_ms);
    if !matches!(state, SessionState::Morning | SessionState::Afternoon) {
        return false;
    }
    let Some(now) = market_time(now_ms) else {
        return false;
    };
    let minutes = now.hour() * 60 + now.minute();
    if state == SessionState::Morning && minutes < 9 * 60 + 35 {
        return false;
    }
    let Some(quote) = newest_quote_ms.and_then(market_time) else {
        return false;
    };
    quote.date_naive() < now.date_naive()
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

/// Like [`format_clock`], but keeps the date when the timestamp is not from
/// today. A widget that has been closed since Friday must not show a bare
/// "15:00:00" that reads like today's close.
pub fn format_clock_since(ms: i64, now: i64) -> String {
    match (market_time(ms), market_time(now)) {
        (Some(then), Some(now)) if then.date_naive() == now.date_naive() => {
            then.format("%H:%M:%S").to_string()
        }
        (Some(then), _) => then.format("%m-%d %H:%M:%S").to_string(),
        (None, _) => "--:--:--".to_string(),
    }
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

    fn at_date(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> i64 {
        market_offset()
            .with_ymd_and_hms(year, month, day, hour, minute, 0)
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
        assert_eq!(format_clock_since(at(9, 30), at(10, 0)), "09:30:00");
        let next_day = at(9, 30) + 24 * 3600 * 1000;
        assert_eq!(format_clock_since(at(15, 0), next_day), "12-02 15:00:00");
    }

    #[test]
    fn market_days_start_at_midnight_in_market_time() {
        assert_eq!(market_day_start(at(9, 30)), Some(at(0, 0)));
        assert_eq!(market_day_start(at(15, 0)), Some(at(0, 0)));
        assert_eq!(
            market_day_start(at(23, 59) + 60_000),
            Some(at(0, 0) + 24 * 3600 * 1000)
        );
    }

    #[test]
    fn a_weekday_holiday_is_inferred_from_yesterdays_quote() {
        // 2026-10-01 is a Thursday (National Day) with no bundled holiday
        // calendar; the newest quote is from the previous session.
        let holiday = at_date(2026, 10, 1, 10, 0);
        let previous_close = at_date(2026, 9, 30, 15, 0);
        assert!(infer_market_closed(Some(previous_close), holiday));

        // Once today's session has produced a quote, the market is open.
        let live = at_date(2026, 10, 1, 10, 1);
        assert!(!infer_market_closed(Some(live), holiday));
        // No quote at all is a feed problem, not evidence of a holiday.
        assert!(!infer_market_closed(None, holiday));
    }

    #[test]
    fn the_morning_grace_avoids_marking_a_slow_open_as_closed() {
        let before_grace = at_date(2026, 12, 2, 9, 32);
        let yesterday = at_date(2026, 12, 1, 15, 0);
        assert!(!infer_market_closed(Some(yesterday), before_grace));
        let after_grace = at_date(2026, 12, 2, 9, 36);
        assert!(infer_market_closed(Some(yesterday), after_grace));
        // Outside continuous trading the normal clock labels apply.
        assert!(!infer_market_closed(
            Some(yesterday),
            at_date(2026, 12, 2, 9, 20)
        ));
        assert!(!infer_market_closed(
            Some(yesterday),
            at_date(2026, 12, 2, 15, 5)
        ));
    }

    #[test]
    fn an_afternoon_holiday_needs_no_grace() {
        let afternoon = at_date(2026, 10, 1, 13, 1);
        let previous = at_date(2026, 9, 30, 15, 0);
        assert!(infer_market_closed(Some(previous), afternoon));
    }
}
