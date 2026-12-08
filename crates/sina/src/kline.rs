//! Bars from `CN_MarketDataService.getKLineData`.
//!
//! `scale` is minutes per bar: 1, 5, 15, 30, 60, 240 (daily), 1680 (weekly),
//! 7200 (monthly). Rows look like
//! `{"day":"2026-12-02","open":"1470.580","high":"1494.740", ...}`.
//!
//! Two things differ from Eastmoney and are handled here: volume is in shares
//! (converted to lots) and daily/weekly/monthly rows carry no `amount`.
//!
//! A third difference matters for the chart: the daily series stops at the
//! previous close, so the session in progress is built from this provider's
//! own snapshot feed and folded in by [`kline`]. No other provider is
//! consulted — a configured data source is the only thing a chart ever shows.

use chrono::{FixedOffset, NaiveDate, TimeZone};
use panban_chart::{Adjustment, Bar, KlineData};
use panban_core::Quote;
use panban_watchlist::Symbol;
use serde_json::Value;

use crate::client::{BASE_KLINE, SinaClient};
use crate::errors::SinaError;
use crate::sina_symbol;

pub struct RawBar {
    pub day: String,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    /// Shares, as reported by Sina.
    pub volume_shares: f64,
    pub amount: Option<f64>,
}

pub async fn fetch_bars(
    client: &SinaClient,
    symbol: &Symbol,
    scale: u32,
    datalen: usize,
) -> Result<Vec<RawBar>, SinaError> {
    let worker = client.clone();
    let symbol = symbol.clone();
    client
        .spawn(async move { request_bars(&worker, &symbol, scale, datalen).await })
        .await
}

/// The request itself, without the spawn: the daily bar needs two calls to the
/// same provider in one task.
async fn request_bars(
    client: &SinaClient,
    symbol: &Symbol,
    scale: u32,
    datalen: usize,
) -> Result<Vec<RawBar>, SinaError> {
    let url = format!(
        "{BASE_KLINE}?symbol={}&scale={scale}&ma=no&datalen={}",
        sina_symbol(symbol),
        datalen.clamp(1, 1000)
    );
    let body = client.get_json(&url).await?;
    parse_bars(&body)
}

pub fn parse_bars(body: &Value) -> Result<Vec<RawBar>, SinaError> {
    let result = body
        .get("result")
        .ok_or_else(|| SinaError::Decode("缺少 result 字段".into()))?;
    let code = result
        .get("status")
        .and_then(|status| status.get("code"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    if code != 0 {
        let message = result
            .get("status")
            .and_then(|status| status.get("msg"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        return Err(SinaError::Decode(format!("接口返回状态 {code}：{message}")));
    }
    let Some(rows) = result.get("data").and_then(Value::as_array) else {
        return Err(SinaError::Empty);
    };

    let mut bars = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(day) = row.get("day").and_then(Value::as_str) else {
            continue;
        };
        let number = |key: &str| {
            row.get(key)
                .and_then(Value::as_str)
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite())
        };
        let (Some(open), Some(high), Some(low), Some(close)) = (
            number("open"),
            number("high"),
            number("low"),
            number("close"),
        ) else {
            continue;
        };
        if open <= 0.0 || high <= 0.0 || low <= 0.0 || close <= 0.0 {
            continue;
        }
        bars.push(RawBar {
            day: day.to_owned(),
            open,
            high,
            low,
            close,
            volume_shares: number("volume").unwrap_or(0.0),
            amount: number("amount"),
        });
    }
    if bars.is_empty() {
        return Err(SinaError::Empty);
    }
    Ok(bars)
}

/// Daily bars for the symbol, **including the session in progress**.
///
/// Sina's daily endpoint stops at the previous close, so the current day is
/// built from Sina's own real-time snapshot: one source, two endpoints of the
/// same provider, and the snapshot bar only fills a day the daily series does
/// not carry yet.
pub async fn kline(
    client: &SinaClient,
    symbol: &Symbol,
    limit: usize,
) -> Result<KlineData, SinaError> {
    let worker = client.clone();
    let symbol = symbol.clone();
    client
        .spawn(async move {
            let raw = request_bars(&worker, &symbol, 240, limit).await?;
            let bars = raw
                .into_iter()
                .filter_map(|bar| {
                    let timestamp = parse_day(&bar.day)?;
                    Some(Bar {
                        timestamp,
                        open: bar.open,
                        high: bar.high,
                        low: bar.low,
                        close: bar.close,
                        volume: (bar.volume_shares / 100.0).max(0.0),
                        amount: bar.amount.unwrap_or(0.0),
                    })
                })
                .collect::<Vec<_>>();
            if bars.is_empty() {
                return Err(SinaError::Empty);
            }
            let session = session_bar(&worker, &symbol).await;
            Ok(KlineData {
                symbol,
                // Sina's public K-line is always unadjusted.
                adjustment: Adjustment::None,
                bars,
            }
            .sanitize()
            .with_session_bar(session))
        })
        .await
}

/// Today's bar, from the same provider's snapshot feed.
///
/// Falls back to the historical series alone when the snapshot is unavailable:
/// the chart is still correct, only missing the session in progress, and the
/// warning says why.
async fn session_bar(client: &SinaClient, symbol: &Symbol) -> Option<Bar> {
    match crate::quote::quotes(client, std::slice::from_ref(symbol)).await {
        Ok(quotes) => quotes.first().and_then(bar_from_quote),
        Err(error) => {
            tracing::warn!(
                %error,
                "sina snapshot unavailable, the session bar is missing from the daily chart"
            );
            None
        }
    }
}

/// A snapshot as the session's daily bar. Pre-open and suspended snapshots
/// carry no traded price and must never become a candle.
fn bar_from_quote(quote: &Quote) -> Option<Bar> {
    if quote.open <= 0.0 || quote.last <= 0.0 || quote.high <= 0.0 || quote.low <= 0.0 {
        return None;
    }
    Some(Bar {
        timestamp: daily_stamp(quote.updated_at)?,
        open: quote.open,
        high: quote.high.max(quote.last),
        low: quote.low.min(quote.last),
        close: quote.last,
        volume: quote.volume,
        amount: quote.amount,
    })
}

/// The quote's own trading day, stamped at 15:00 so it lines up with the daily
/// bars the endpoint returns. A weekend or holiday snapshot lands on the last
/// session it traded, which the series already carries.
fn daily_stamp(ms: i64) -> Option<i64> {
    let offset = FixedOffset::east_opt(8 * 3600)?;
    let local = offset.timestamp_millis_opt(ms).single()?;
    parse_day(&local.format("%Y-%m-%d").to_string())
}

/// `2026-12-02` (daily) or `2026-12-02 14:40:00` (intraday) to epoch ms at the
/// market close / bar timestamp.
pub fn parse_day(value: &str) -> Option<i64> {
    let offset = FixedOffset::east_opt(8 * 3600)?;
    let value = value.trim();
    if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S") {
        return Some(
            offset
                .from_local_datetime(&naive)
                .single()?
                .timestamp_millis(),
        );
    }
    let date = NaiveDate::parse_from_str(value, "%Y-%m-%d").ok()?;
    let naive = date.and_hms_opt(15, 0, 0)?;
    Some(
        offset
            .from_local_datetime(&naive)
            .single()?
            .timestamp_millis(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use panban_watchlist::Market;

    // Shape captured live 2026-12-02 16:29 Asia/Shanghai.
    const DAILY: &str = r#"{"result":{"status":{"code":0},"data":[
        {"day":"2026-12-01","open":"1472.500","high":"1486.000","low":"1470.000","close":"1481.060","volume":"3980835"},
        {"day":"2026-12-02","open":"1470.580","high":"1494.740","low":"1462.000","close":"1481.780","volume":"3982832"}
    ]}}"#;

    #[test]
    fn parses_daily_rows_and_converts_volume() {
        let body: Value = serde_json::from_str(DAILY).unwrap();
        let bars = parse_bars(&body).unwrap();
        assert_eq!(bars.len(), 2);
        assert!((bars[1].close - 1481.78).abs() < 1e-9);
        assert_eq!(bars[1].amount, None, "daily bars carry no amount");

        let data = KlineData {
            symbol: Symbol::new("600519", Market::Shanghai),
            adjustment: Adjustment::None,
            bars: bars
                .into_iter()
                .filter_map(|bar| {
                    parse_day(&bar.day).map(|timestamp| Bar {
                        timestamp,
                        open: bar.open,
                        high: bar.high,
                        low: bar.low,
                        close: bar.close,
                        volume: bar.volume_shares / 100.0,
                        amount: 0.0,
                    })
                })
                .collect(),
        }
        .sanitize();
        assert_eq!(data.bars[0].volume, 39808.35);
    }

    #[test]
    fn null_data_is_empty_and_status_is_checked() {
        let null: Value = serde_json::json!({"result":{"status":{"code":0},"data":null}});
        assert!(matches!(parse_bars(&null), Err(SinaError::Empty)));
        let failed: Value = serde_json::json!({"result":{"status":{"code":11,"msg":"Service not found"},"data":[]}});
        assert!(matches!(parse_bars(&failed), Err(SinaError::Decode(_))));
    }

    fn symbol() -> Symbol {
        Symbol::new("600519", Market::Shanghai)
    }

    fn quote_at(hour: u32, minute: u32) -> Quote {
        let at = |hour, minute| {
            FixedOffset::east_opt(8 * 3600)
                .expect("offset")
                .with_ymd_and_hms(2026, 12, 8, hour, minute, 0)
                .single()
                .expect("local time")
                .timestamp_millis()
        };
        Quote {
            symbol: symbol(),
            name: "贵州茅台".into(),
            last: 1502.0,
            prev_close: 1532.88,
            open: 1535.0,
            high: 1535.0,
            low: 1498.0,
            // Lots and yuan, the units the model wants.
            volume: 40334.79,
            amount: 6_113_999_599.0,
            turnover: None,
            updated_at: at(hour, minute),
        }
    }

    #[test]
    fn a_snapshot_becomes_the_session_bar() {
        let bar = bar_from_quote(&quote_at(10, 0)).expect("traded snapshot");
        // Stamped at the close, like every other daily bar.
        assert_eq!(bar.timestamp, parse_day("2026-12-08").unwrap());
        assert!((bar.open - 1535.0).abs() < 1e-9);
        assert!((bar.close - 1502.0).abs() < 1e-9);
        assert!((bar.high - 1535.0).abs() < 1e-9);
        assert!((bar.low - 1498.0).abs() < 1e-9);
        assert!((bar.volume - 40334.79).abs() < 1e-9);
    }

    #[test]
    fn a_quote_without_a_trade_is_not_a_candle() {
        // Before the opening auction prints, Sina reports open/high/low as 0.
        let mut pre_open = quote_at(9, 10);
        pre_open.open = 0.0;
        pre_open.high = 0.0;
        pre_open.low = 0.0;
        pre_open.last = 0.0;
        assert!(bar_from_quote(&pre_open).is_none());
    }

    #[test]
    fn a_snapshot_for_an_existing_day_does_not_move_the_candle() {
        // Saturday: the snapshot still carries Friday's session.
        let friday = quote_at(15, 0);
        let session = bar_from_quote(&friday).expect("bar");
        let official = Bar {
            timestamp: session.timestamp,
            open: session.open,
            high: session.high,
            low: session.low,
            close: session.close + 1.0,
            volume: session.volume,
            amount: session.amount,
        };
        let data = KlineData {
            symbol: symbol(),
            adjustment: Adjustment::None,
            bars: vec![official],
        }
        .with_session_bar(Some(session));
        assert_eq!(data.bars.len(), 1);
        assert_eq!(data.bars[0].close, official.close);
    }

    #[test]
    fn timestamps_handle_date_and_datetime() {
        assert_eq!(parse_day("2026-12-02"), Some(1_796_194_800_000));
        assert_eq!(parse_day("2026-12-02 14:40:00"), Some(1_796_193_600_000));
    }
}
