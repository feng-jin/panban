//! Bars from `CN_MarketDataService.getKLineData`.
//!
//! `scale` is minutes per bar: 1, 5, 15, 30, 60, 240 (daily), 1680 (weekly),
//! 7200 (monthly). Rows look like
//! `{"day":"2026-12-02","open":"1470.580","high":"1494.740", ...}`.
//!
//! Two things differ from Eastmoney and are handled here: volume is in shares
//! (converted to lots) and daily/weekly/monthly rows carry no `amount`.

use chrono::{FixedOffset, NaiveDate, TimeZone};
use panban_chart::{Adjustment, Bar, KlineData};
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
        .spawn(async move {
            let url = format!(
                "{BASE_KLINE}?symbol={}&scale={scale}&ma=no&datalen={}",
                sina_symbol(&symbol),
                datalen.clamp(1, 1000)
            );
            let body = worker.get_json(&url).await?;
            parse_bars(&body)
        })
        .await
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

pub async fn kline(
    client: &SinaClient,
    symbol: &Symbol,
    limit: usize,
) -> Result<KlineData, SinaError> {
    let raw = fetch_bars(client, symbol, 240, limit).await?;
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
    Ok(KlineData {
        symbol: symbol.clone(),
        // Sina's public K-line is always unadjusted.
        adjustment: Adjustment::None,
        bars,
    }
    .sanitize())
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

    #[test]
    fn timestamps_handle_date_and_datetime() {
        assert_eq!(parse_day("2026-12-02"), Some(1_796_194_800_000));
        assert_eq!(parse_day("2026-12-02 14:40:00"), Some(1_796_193_600_000));
    }
}
