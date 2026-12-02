//! Intraday series (`trends2/get`).
//!
//! `fields2` defines the column order of `data.trends`; we request exactly
//! `time,price,volume,amount,avg` and parse in that order. Rows with an
//! unparseable column are dropped rather than guessed at; the chart data layer
//! then sorts and de-duplicates what survives.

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
    let client = client.clone();
    let symbol = symbol.clone();
    let worker = client.clone();
    client
        .spawn(async move { fetch(&worker, &symbol).await })
        .await
}

async fn fetch(client: &EastmoneyClient, symbol: &Symbol) -> Result<IntradayData, EastmoneyError> {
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
    parse_trends(&body, symbol)
}

pub fn parse_trends(body: &Value, symbol: &Symbol) -> Result<IntradayData, EastmoneyError> {
    let data = envelope_data(body)?;
    let pre_close = number(data, "preClose").unwrap_or(0.0);
    let Some(rows) = data.get("trends").and_then(Value::as_array) else {
        return Err(EastmoneyError::Empty);
    };

    let mut points = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(row) = row.as_str() else {
            continue;
        };
        let mut columns = row.split(',');
        let Some(timestamp_text) = columns.next() else {
            continue;
        };
        let Some(timestamp) = parse_timestamp(timestamp_text, true) else {
            continue;
        };
        // Remaining columns follow `fields2` order: price, volume, amount, avg.
        let values: Option<Vec<f64>> = columns
            .take(COLUMNS - 1)
            .map(|column| column.trim().parse::<f64>().ok())
            .collect();
        let Some(values) = values else {
            continue;
        };
        if values.len() < COLUMNS - 1 {
            continue;
        }
        let (price, volume, amount, avg) = (values[0], values[1], values[2], values[3]);
        if !price.is_finite() || price <= 0.0 {
            continue;
        }
        points.push(IntradayPoint {
            timestamp,
            price,
            avg_price: if avg > 0.0 { avg } else { price },
            volume: volume.max(0.0),
            amount: amount.max(0.0),
        });
    }

    if points.is_empty() {
        return Err(EastmoneyError::Empty);
    }

    Ok(IntradayData {
        symbol: symbol.clone(),
        pre_close: if pre_close > 0.0 {
            pre_close
        } else {
            points[0].price
        },
        points,
    }
    .sanitize())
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
            "2026-12-02 09:32,-,0,0.00,0",
            "2026-12-02 09:33,1483.00,600,889800.00,1481.94"
        ]}}"#;

    #[test]
    fn skips_invalid_rows_and_keeps_the_series() {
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
    fn pre_close_falls_back_to_first_price() {
        let body: Value = serde_json::json!({"rc":0,"data":{
            "preClose":"-",
            "trends":["2026-12-02 09:30,10.5,10,100.0,10.5"]
        }});
        let data = parse_trends(&body, &symbol()).unwrap();
        assert!((data.pre_close - 10.5).abs() < 1e-9);
    }
}
