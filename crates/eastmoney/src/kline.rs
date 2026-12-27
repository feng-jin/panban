//! Daily K-line (`kline/get`).
//!
//! `fields2` defines the column order of `data.klines`. We request
//! `date,open,close,high,low,volume,amount` and parse in that order — note that
//! Eastmoney's order is open, close, high, low, not OHLC. Adjustment is passed
//! through as `fqt` (0 none / 1 forward / 2 backward) and the response is
//! stamped in `KlineData.adjustment` so a cache can never mix them up.

use serde_json::Value;

use crate::client::{BASE_HIST, EastmoneyClient};
use crate::errors::EastmoneyError;
use crate::parser::{envelope_data, parse_timestamp};
use panban_chart::{Adjustment, Bar, KlineData};
use panban_watchlist::Symbol;

const FIELDS1: &str = "f1,f2,f3,f4,f5,f6";
/// date, open, close, high, low, volume, amount.
const FIELDS2: &str = "f51,f52,f53,f54,f55,f56,f57";
const COLUMNS: usize = 7;

fn adjustment_fqt(adjustment: Adjustment) -> u8 {
    match adjustment {
        Adjustment::None => 0,
        Adjustment::Forward => 1,
        Adjustment::Backward => 2,
    }
}

pub async fn kline(
    client: &EastmoneyClient,
    symbol: &Symbol,
    limit: usize,
    adjustment: Adjustment,
) -> Result<KlineData, EastmoneyError> {
    fetch(client, symbol, limit, adjustment).await
}

async fn fetch(
    client: &EastmoneyClient,
    symbol: &Symbol,
    limit: usize,
    adjustment: Adjustment,
) -> Result<KlineData, EastmoneyError> {
    let url = format!("{BASE_HIST}/api/qt/stock/kline/get");
    let params = [
        ("secid", symbol.secid()),
        ("fields1", FIELDS1.to_string()),
        ("fields2", FIELDS2.to_string()),
        ("klt", "101".to_string()),
        ("fqt", adjustment_fqt(adjustment).to_string()),
        ("beg", "0".to_string()),
        ("end", "20500101".to_string()),
        ("lmt", limit.clamp(1, 1000).to_string()),
        ("fltt", "2".to_string()),
    ];
    let body = client.get_json(&url, &params).await?;
    Ok(parse_klines(&body, symbol, adjustment)?.keep_latest(limit.clamp(1, 1000)))
}

pub fn parse_klines(
    body: &Value,
    symbol: &Symbol,
    adjustment: Adjustment,
) -> Result<KlineData, EastmoneyError> {
    let data = envelope_data(body)?;
    let Some(rows) = data.get("klines").and_then(Value::as_array) else {
        return Err(EastmoneyError::Empty);
    };

    let mut bars = Vec::with_capacity(rows.len());
    for row in rows {
        let row = row
            .as_str()
            .ok_or_else(|| EastmoneyError::Decode("日K记录不是字符串".into()))?;
        let mut columns = row.split(',');
        let date = columns
            .next()
            .ok_or_else(|| EastmoneyError::Decode("日K记录缺少日期".into()))?;
        let timestamp = parse_timestamp(date, false)
            .ok_or_else(|| EastmoneyError::Decode("日K记录日期无效".into()))?;
        let values: Vec<f64> = columns
            .take(COLUMNS - 1)
            .map(|column| column.trim().parse::<f64>())
            .collect::<Result<_, _>>()
            .map_err(|error| EastmoneyError::Decode(format!("日K记录数值无效：{error}")))?;
        if values.len() != COLUMNS - 1 || values.iter().any(|value| !value.is_finite()) {
            return Err(EastmoneyError::Decode("日K记录列数或数值无效".into()));
        }
        let (open, close, high, low, volume, amount) = (
            values[0], values[1], values[2], values[3], values[4], values[5],
        );
        bars.push(Bar {
            timestamp,
            open,
            close,
            high,
            low,
            volume,
            amount,
        });
    }

    if bars.is_empty() {
        return Err(EastmoneyError::Empty);
    }

    KlineData {
        symbol: symbol.clone(),
        adjustment,
        bars,
    }
    .normalize()
    .map_err(|error| EastmoneyError::Decode(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use panban_watchlist::Market;

    fn symbol() -> Symbol {
        Symbol::new("600519", Market::Shanghai)
    }

    // Shape per the documented kline contract: `date,open,close,high,low,vol,amount`.
    // Not captured live (endpoint was blocked in this environment).
    const KLINES: &str = r#"{"rc":0,"data":{
        "code":"600519","market":1,
        "klines":[
            "2026-11-30,1468.00,1472.50,1479.00,1465.20,31000,4.56e9",
            "2026-12-01,1472.50,1481.06,1486.00,1470.00,39828,5.897e9",
            "2026-12-02,1470.58,1481.78,1494.74,1462.00,40120,5.93e9"
        ]}}"#;

    #[test]
    fn adjustments_map_to_request_parameters() {
        assert_eq!(adjustment_fqt(Adjustment::None), 0);
        assert_eq!(adjustment_fqt(Adjustment::Forward), 1);
        assert_eq!(adjustment_fqt(Adjustment::Backward), 2);
    }

    #[test]
    fn maps_eastmoney_column_order_not_ohlc() {
        let body: Value = serde_json::from_str(KLINES).unwrap();
        let data = parse_klines(&body, &symbol(), Adjustment::Forward).unwrap();
        assert_eq!(data.bars.len(), 3);
        assert_eq!(data.adjustment, Adjustment::Forward);
        let first = data.bars[0];
        assert!((first.open - 1468.00).abs() < 1e-9);
        assert!((first.close - 1472.50).abs() < 1e-9);
        assert!((first.high - 1479.00).abs() < 1e-9);
        assert!((first.low - 1465.20).abs() < 1e-9);
        // Bars are stamped at the market close.
        assert_eq!(first.timestamp, 1_796_022_000_000);
    }

    #[test]
    fn history_limit_keeps_the_most_recent_bars() {
        let body: Value = serde_json::from_str(KLINES).unwrap();
        let data = parse_klines(&body, &symbol(), Adjustment::Forward)
            .unwrap()
            .keep_latest(2);
        assert_eq!(data.bars.len(), 2);
        assert!((data.bars[0].close - 1481.06).abs() < 1e-9);
        assert!((data.bars[1].close - 1481.78).abs() < 1e-9);
    }

    #[test]
    fn empty_klines_is_empty_not_a_panic() {
        let body: Value = serde_json::json!({"rc":0,"data":{"klines":[]}});
        assert!(matches!(
            parse_klines(&body, &symbol(), Adjustment::None),
            Err(EastmoneyError::Empty)
        ));
        let null: Value = serde_json::json!({"rc":0,"data":null});
        assert!(matches!(
            parse_klines(&null, &symbol(), Adjustment::None),
            Err(EastmoneyError::Empty)
        ));
    }

    #[test]
    fn malformed_rows_are_errors() {
        let body: Value = serde_json::json!({"rc":0,"data":{"klines":[
            "2026-12-02,1.0,2.0,2.5,0.9,100,1000",
            "bad-date,1,2,3,4,5,6"
        ]}});
        assert!(matches!(
            parse_klines(&body, &symbol(), Adjustment::Forward),
            Err(EastmoneyError::Decode(_))
        ));
    }
}
