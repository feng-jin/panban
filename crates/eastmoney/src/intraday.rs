//! Intraday series (`trends2/get`).
//!
//! fields2` defines the column order of `data.trends`; we request exactly
//! `time,price,volume,amount,avg` and parse in that order. Invalid rows return a
//! decode error; valid series are sorted and de-duplicated by the chart model.
//! Index responses omit `preClose`, so their previous close comes from the same
//! provider's snapshot endpoint.

use serde_json::Value;

use crate::client::{BASE_PUSH, EastmoneyClient};
use crate::errors::EastmoneyError;
use crate::parser::{envelope_data, number, parse_timestamp};
use panban_chart::{IntradayData, IntradayPoint};
use panban_watchlist::Symbol;

const FIELDS1: &str = "f1,f2,f3,f4,f5,f6";
/// time, price, volume, amount, average price.
const FIELDS2: &str = "f51,f53,f56,f57,f58";
const COLUMNS: usize = 5;

pub async fn intraday(
    client: &EastmoneyClient,
    symbol: &Symbol,
) -> Result<IntradayData, EastmoneyError> {
    fetch(client, symbol).await
}

async fn fetch(client: &EastmoneyClient, symbol: &Symbol) -> Result<IntradayData, EastmoneyError> {
    let previous_close = if symbol.is_index() {
        Some(crate::quote::quote(client, symbol).await?.prev_close)
    } else {
        None
    };
    let url = format!("{BASE_PUSH}/api/qt/stock/trends2/get");
    let params = [
        ("secid", symbol.secid()),
        ("fields1", FIELDS1.to_string()),
        ("fields2", FIELDS2.to_string()),
        ("ndays", "1".to_string()),
        ("iscr", "0".to_string()),
        ("iscca", "0".to_string()),
        ("fltt", "2".to_string()),
    ];
    let body = client.get_json(&url, &params).await?;
    parse_trends_with_previous_close(&body, symbol, previous_close)
}

pub fn parse_trends(body: &Value, symbol: &Symbol) -> Result<IntradayData, EastmoneyError> {
    parse_trends_with_previous_close(body, symbol, None)
}

fn parse_trends_with_previous_close(
    body: &Value,
    symbol: &Symbol,
    previous_close: Option<f64>,
) -> Result<IntradayData, EastmoneyError> {
    let data = envelope_data(body)?;
    let pre_close = number(data, "preClose")
        .or(previous_close)
        .filter(|value| value.is_finite() && *value > 0.0)
        .ok_or_else(|| EastmoneyError::Decode("分时数据缺少有效 preClose".into()))?;
    let Some(rows) = data.get("trends").and_then(Value::as_array) else {
        return Err(EastmoneyError::Empty);
    };

    let mut points = Vec::with_capacity(rows.len());
    for row in rows {
        let row = row
            .as_str()
            .ok_or_else(|| EastmoneyError::Decode("分时记录不是字符串".into()))?;
        let mut columns = row.split(',');
        let timestamp_text = columns
            .next()
            .ok_or_else(|| EastmoneyError::Decode("分时记录缺少时间".into()))?;
        let timestamp = parse_timestamp(timestamp_text, true)
            .ok_or_else(|| EastmoneyError::Decode("分时记录时间无效".into()))?;
        let values: Vec<f64> = columns
            .take(COLUMNS - 1)
            .map(|column| column.trim().parse::<f64>())
            .collect::<Result<_, _>>()
            .map_err(|error| EastmoneyError::Decode(format!("分时记录数值无效：{error}")))?;
        if values.len() != COLUMNS - 1 || values.iter().any(|value| !value.is_finite()) {
            return Err(EastmoneyError::Decode("分时记录列数或数值无效".into()));
        }
        let (price, volume, amount, avg) = (values[0], values[1], values[2], values[3]);
        points.push(IntradayPoint {
            timestamp,
            price,
            avg_price: avg,
            volume,
            amount,
        });
    }

    if points.is_empty() {
        return Err(EastmoneyError::Empty);
    }

    IntradayData {
        symbol: symbol.clone(),
        pre_close,
        points,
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

    // Shape per the documented trends2 contract: each row is a comma-joined
    // record in `fields2` order. Not captured live (endpoint was blocked in
    // this environment); the parser therefore validates every column.
    const TRENDS: &str = r#"{"rc":0,"data":{
        "preClose":1481.06,
        "trends":[
            "2026-12-02 09:30,1481.00,1200,1777200.00,1481.00",
            "2026-12-02 09:31,1482.50,900,1334250.00,1481.68",
            "2026-12-02 09:33,1483.00,600,889800.00,1481.94"
        ]}}"#;

    #[test]
    fn parses_valid_rows_and_sorts_the_series() {
        let body: Value = serde_json::from_str(TRENDS).unwrap();
        let data = parse_trends(&body, &symbol()).unwrap();
        assert_eq!(data.points.len(), 3);
        assert!((data.pre_close - 1481.06).abs() < 1e-9);
        assert_eq!(data.points[0].timestamp, 1_796_175_000_000);
        assert!((data.points[1].avg_price - 1481.68).abs() < 1e-9);
        assert!(
            data.points
                .windows(2)
                .all(|pair| pair[0].timestamp < pair[1].timestamp)
        );
    }

    #[test]
    fn empty_or_missing_trends_is_empty() {
        let empty: Value = serde_json::json!({"rc":0,"data":{"preClose":10.0,"trends":[]}});
        assert!(matches!(
            parse_trends(&empty, &symbol()),
            Err(EastmoneyError::Empty)
        ));
        let null: Value = serde_json::json!({"rc":0,"data":null});
        assert!(matches!(
            parse_trends(&null, &symbol()),
            Err(EastmoneyError::Empty)
        ));
    }

    #[test]
    fn an_index_uses_the_snapshot_previous_close() {
        // Index response captured live on 2026-12-27: there is no preClose key.
        let body: Value = serde_json::json!({"rc":0,"data":{
            "code":"000001","market":1,"name":"上证指数",
            "trends":["2026-12-25 09:30,3577.83,3299615,3566335328.00,3580.294"]
        }});
        let symbol = Symbol::new("000001", Market::Shanghai);
        let data = parse_trends_with_previous_close(&body, &symbol, Some(3583.72)).unwrap();
        assert_eq!(data.pre_close, 3583.72);
        assert_eq!(data.points.len(), 1);
    }

    #[test]
    fn missing_pre_close_is_an_error() {
        let body: Value = serde_json::json!({"rc":0,"data":{
            "preClose":"-",
            "trends":["2026-12-02 09:30,10.5,10,100.0,10.5"]
        }});
        assert!(matches!(
            parse_trends(&body, &symbol()),
            Err(EastmoneyError::Decode(_))
        ));
    }
}
