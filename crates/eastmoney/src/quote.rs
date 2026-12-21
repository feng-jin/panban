//! Realtime quotes.
//!
//! Single-stock `stock/get` is verified. Batch `ulist.np/get` could not be
//! verified from this network, so it is parsed defensively and the caller falls
//! back to single requests per symbol the moment the batch payload does not
//! look like the documented `{"data":{"diff":[...]}}` shape.

use serde_json::Value;

use crate::client::{BASE_PUSH, EastmoneyClient};
use crate::errors::EastmoneyError;
use crate::parser::{envelope_data, number, text};
use panban_core::Quote;
use panban_watchlist::Symbol;
use tracing::{debug, trace};

/// Most public quote endpoints accept a batch of this size comfortably.
const BATCH_SIZE: usize = 40;

const QUOTE_FIELDS: &str = "f43,f44,f45,f46,f47,f48,f57,f58,f60,f86,f124,f168,f169,f170";

/// Requested batch fields; keep the parse below in sync.
const BATCH_FIELDS: &str = "f2,f3,f4,f5,f6,f8,f12,f13,f14,f15,f16,f17,f18,f86,f124";

/// Eastmoney does not document a timestamp here, so it is read only when the
/// response happens to carry one (`f86` on `stock/get`, `f124` on batch rows).
/// A missing or unexpected value falls back to local receipt time, which is
/// the pre-existing behavior; a present market timestamp makes `stale` and
/// the monotonic quote merge meaningful for this provider too.
fn observation_time(object: &Value) -> Option<i64> {
    ["f86", "f124"]
        .into_iter()
        .find_map(|key| object.get(key).and_then(parse_observation_value))
}

fn parse_observation_value(value: &Value) -> Option<i64> {
    use chrono::NaiveDateTime;
    use panban_core::clock;

    let raw = match value {
        Value::Number(number) => number.as_i64()?.to_string(),
        Value::String(text) => text.trim().to_owned(),
        _ => return None,
    };
    if raw.is_empty() || raw == "-" {
        return None;
    }
    if raw.bytes().all(|byte| byte.is_ascii_digit()) {
        return match raw.len() {
            // Compact market wall-clock stamps: YYYYMMDDHHMM[SS].
            12 => NaiveDateTime::parse_from_str(&raw, "%Y%m%d%H%M")
                .ok()
                .map(clock::market_ms),
            14 => NaiveDateTime::parse_from_str(&raw, "%Y%m%d%H%M%S")
                .ok()
                .map(clock::market_ms),
            // Unix seconds / milliseconds, as used by the batch endpoint.
            10 => raw
                .parse::<i64>()
                .ok()
                .filter(|seconds| *seconds >= 1_000_000_000)
                .map(|seconds| seconds * 1000),
            13 => raw.parse::<i64>().ok(),
            _ => None,
        };
    }
    for format in ["%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M"] {
        if let Ok(time) = NaiveDateTime::parse_from_str(&raw, format) {
            return Some(clock::market_ms(time));
        }
    }
    chrono::DateTime::parse_from_rfc3339(&raw)
        .ok()
        .map(|time| time.timestamp_millis())
}

pub async fn quote(client: &EastmoneyClient, symbol: &Symbol) -> Result<Quote, EastmoneyError> {
    fetch_single(client, symbol).await
}

pub async fn quotes(
    client: &EastmoneyClient,
    symbols: &[Symbol],
) -> Result<Vec<Quote>, EastmoneyError> {
    fetch_many(client, symbols).await
}

async fn fetch_single(client: &EastmoneyClient, symbol: &Symbol) -> Result<Quote, EastmoneyError> {
    let url = format!("{BASE_PUSH}/api/qt/stock/get");
    let params = [
        ("secid", symbol.secid()),
        ("fields", QUOTE_FIELDS.to_string()),
        ("fltt", "2".to_string()),
    ];
    let body = client.get_json(&url, &params).await?;
    parse_quote(&body, symbol)
}

async fn fetch_many(
    client: &EastmoneyClient,
    symbols: &[Symbol],
) -> Result<Vec<Quote>, EastmoneyError> {
    let mut collected = Vec::with_capacity(symbols.len());
    let mut failures: Vec<EastmoneyError> = Vec::new();

    for chunk in symbols.chunks(BATCH_SIZE) {
        // Keep whatever the batch returned and retry only the symbols it did
        // not cover. A single delisted or suspended code must never throw away
        // the quotes that did arrive: one bad row used to fail the whole
        // refresh once the per-symbol fallback hit it.
        let (mut quotes, missing) = match fetch_batch(client, chunk).await {
            Ok(quotes) => split_missing(chunk, quotes),
            // A shape/transport mismatch still falls back to the verified
            // single-quote endpoint for the whole chunk.
            Err(error) => {
                debug!(%error, "batch quote request failed; retrying symbols individually");
                (Vec::new(), chunk.to_vec())
            }
        };
        collected.append(&mut quotes);

        for symbol in missing {
            match fetch_single(client, &symbol).await {
                Ok(quote) => collected.push(quote),
                Err(error) => {
                    trace!(%symbol, %error, "single quote unavailable");
                    failures.push(error);
                }
            }
        }
    }

    if collected.is_empty() {
        return Err(failures.into_iter().next().unwrap_or(EastmoneyError::Empty));
    }
    if !failures.is_empty() {
        debug!(
            failed = failures.len(),
            total = symbols.len(),
            "some symbols returned no quote"
        );
    }
    Ok(collected)
}

/// Splits a batch response into the quotes that arrived and the symbols that
/// still need a single request. Order follows the request, so the UI keeps the
/// watchlist order.
fn split_missing(requested: &[Symbol], quotes: Vec<Quote>) -> (Vec<Quote>, Vec<Symbol>) {
    let mut present: std::collections::HashMap<String, Quote> = quotes
        .into_iter()
        .map(|quote| (quote.symbol.code.clone(), quote))
        .collect();
    let mut kept = Vec::with_capacity(requested.len());
    let mut missing = Vec::new();
    for symbol in requested {
        match present.remove(&symbol.code) {
            Some(quote) => kept.push(quote),
            None => missing.push(symbol.clone()),
        }
    }
    (kept, missing)
}

async fn fetch_batch(
    client: &EastmoneyClient,
    symbols: &[Symbol],
) -> Result<Vec<Quote>, EastmoneyError> {
    let url = format!("{BASE_PUSH}/api/qt/ulist.np/get");
    let secids = symbols
        .iter()
        .map(Symbol::secid)
        .collect::<Vec<_>>()
        .join(",");
    let params = [
        ("secids", secids),
        ("fields", BATCH_FIELDS.to_string()),
        ("fltt", "2".to_string()),
        ("invt", "2".to_string()),
    ];
    let body = client.get_json(&url, &params).await?;
    parse_batch(&body, symbols)
}

fn quote_number(object: &Value, key: &str, traded: bool) -> Result<f64, EastmoneyError> {
    match number(object, key) {
        Some(value) if value.is_finite() && value >= 0.0 => Ok(value),
        None if !traded => Ok(0.0),
        _ => Err(EastmoneyError::Decode(format!("行情字段 {key} 无效"))),
    }
}

pub fn parse_quote(body: &Value, symbol: &Symbol) -> Result<Quote, EastmoneyError> {
    let data = envelope_data(body)?;
    let last = number(data, "f43").unwrap_or(0.0);
    let prev_close = number(data, "f60").unwrap_or(0.0);
    if last <= 0.0 && prev_close <= 0.0 {
        return Err(EastmoneyError::Empty);
    }
    let traded = last > 0.0;
    if !last.is_finite() || last < 0.0 || !prev_close.is_finite() || prev_close <= 0.0 {
        return Err(EastmoneyError::Decode("最新价或昨收无效".into()));
    }
    let name =
        text(data, "f58").ok_or_else(|| EastmoneyError::Decode("行情缺少股票名称".into()))?;
    let open = quote_number(data, "f46", traded)?;
    let high = quote_number(data, "f44", traded)?;
    let low = quote_number(data, "f45", traded)?;
    let volume = quote_number(data, "f47", traded)?;
    let amount = quote_number(data, "f48", traded)?;
    if traded && (open <= 0.0 || high < open.max(last).max(low) || low > open.min(last)) {
        return Err(EastmoneyError::Decode("行情 OHLC 关系无效".into()));
    }
    Ok(Quote {
        symbol: symbol.clone(),
        name,
        last,
        prev_close,
        open,
        high,
        low,
        volume,
        amount,
        turnover: number(data, "f168"),
        updated_at: observation_time(data).unwrap_or_else(panban_core::clock::now_ms),
    })
}

/// Parses `ulist.np/get`. `diff` is an array in some deployments and an object
/// keyed by index in others; both are accepted.
pub fn parse_batch(body: &Value, requested: &[Symbol]) -> Result<Vec<Quote>, EastmoneyError> {
    let data = envelope_data(body)?;
    let Some(diff) = data.get("diff") else {
        return Err(EastmoneyError::Decode("批量行情缺少 diff 字段".into()));
    };

    let rows: Vec<&Value> = match diff {
        Value::Array(rows) => rows.iter().collect(),
        Value::Object(map) => map.values().collect(),
        _ => {
            return Err(EastmoneyError::Decode(
                "批量行情 diff 既不是数组也不是对象".into(),
            ));
        }
    };
    if rows.is_empty() {
        return Err(EastmoneyError::Empty);
    }

    let mut quotes = Vec::with_capacity(requested.len());
    let received_at = panban_core::clock::now_ms();
    for symbol in requested {
        let Some(row) = rows
            .iter()
            .find(|row| text(row, "f12").as_deref() == Some(symbol.code.as_str()))
        else {
            continue;
        };
        let last = number(row, "f2").unwrap_or(0.0);
        let prev_close = number(row, "f18").unwrap_or(0.0);
        if last <= 0.0 && prev_close <= 0.0 {
            continue;
        }
        let traded = last > 0.0;
        if !last.is_finite() || last < 0.0 || !prev_close.is_finite() || prev_close <= 0.0 {
            return Err(EastmoneyError::Decode("批量行情最新价或昨收无效".into()));
        }
        let name = text(row, "f14")
            .ok_or_else(|| EastmoneyError::Decode("批量行情缺少股票名称".into()))?;
        let open = quote_number(row, "f17", traded)?;
        let high = quote_number(row, "f15", traded)?;
        let low = quote_number(row, "f16", traded)?;
        let volume = quote_number(row, "f5", traded)?;
        let amount = quote_number(row, "f6", traded)?;
        if traded && (open <= 0.0 || high < open.max(last).max(low) || low > open.min(last)) {
            return Err(EastmoneyError::Decode("批量行情 OHLC 关系无效".into()));
        }
        quotes.push(Quote {
            symbol: symbol.clone(),
            name,
            last,
            prev_close,
            open,
            high,
            low,
            volume,
            amount,
            turnover: number(row, "f8"),
            updated_at: observation_time(row).unwrap_or(received_at),
        });
    }
    Ok(quotes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use panban_watchlist::Market;

    // Copied from a live `stock/get?fltt=2` response (2026-12-02 15:01).
    const SINGLE: &str = r#"{"rc":0,"rt":4,"svr":175648169,"lt":1,"full":1,
      "data":{"f43":1481.78,"f44":1494.74,"f45":1462.0,"f46":1470.58,"f47":39828,
      "f48":5897556354.0,"f57":"600519","f58":"贵州茅台","f60":1481.06,
      "f168":0.32,"f169":0.72,"f170":0.05}}"#;

    #[test]
    fn parses_the_verified_single_quote() {
        let quote = parse_quote(
            &serde_json::from_str(SINGLE).unwrap(),
            &Symbol::new("600519", Market::Shanghai),
        )
        .unwrap();
        assert_eq!(quote.name, "贵州茅台");
        assert!((quote.last - 1481.78).abs() < 1e-9);
        assert!((quote.prev_close - 1481.06).abs() < 1e-9);
        assert!((quote.change() - 0.72).abs() < 1e-9);
        assert!((quote.volume - 39828.0).abs() < 1e-9);
        assert_eq!(quote.turnover, Some(0.32));
        assert!(quote.has_price());
    }

    #[test]
    fn a_provider_timestamp_is_used_when_the_response_carries_one() {
        let mut body: Value = serde_json::from_str(SINGLE).unwrap();
        body["data"]["f86"] = serde_json::json!("202612021501");
        let quote = parse_quote(&body, &Symbol::new("600519", Market::Shanghai)).unwrap();
        let expected = chrono::NaiveDateTime::parse_from_str("2026-12-02 15:01", "%Y-%m-%d %H:%M")
            .map(panban_core::clock::market_ms)
            .unwrap();
        assert_eq!(quote.updated_at, expected);

        let mut batch: Value = serde_json::json!({"rc":0,"data":{"diff":[
            {"f2":1481.78,"f5":1000,"f6":1481780,"f12":"600519","f14":"贵州茅台","f15":1495.0,"f16":1460.0,"f17":1470.0,"f18":1481.06}
        ]}});
        batch["data"]["diff"][0]["f124"] = serde_json::json!(expected / 1000);
        let quotes = parse_batch(&batch, &[Symbol::new("600519", Market::Shanghai)]).unwrap();
        assert_eq!(quotes[0].updated_at, expected);
    }

    #[test]
    fn suspended_or_null_quote_is_empty_not_zero() {
        let null: Value = serde_json::json!({"rc":0,"data":null});
        assert!(matches!(
            parse_quote(&null, &Symbol::new("600519", Market::Shanghai)),
            Err(EastmoneyError::Empty)
        ));

        let suspended: Value = serde_json::json!({"rc":0,"data":{"f43":"-","f60":"-"}});
        assert!(matches!(
            parse_quote(&suspended, &Symbol::new("600519", Market::Shanghai)),
            Err(EastmoneyError::Empty)
        ));
    }

    #[test]
    fn batch_parses_array_and_object_diffs_without_crossing_markets() {
        let requested = [
            Symbol::new("000001", Market::Shenzhen),
            Symbol::new("920799", Market::Beijing),
        ];
        let array: Value = serde_json::json!({"rc":0,"data":{"total":2,"diff":[
            {"f2":12.34,"f3":1.2,"f5":1000,"f6":12340000,"f12":"000001","f13":0,"f14":"平安银行","f15":12.5,"f16":12.1,"f17":12.2,"f18":12.19},
            {"f2":0.0,"f12":"920799","f13":0,"f14":"艾融软件","f18":8.8}
        ]}});
        let quotes = parse_batch(&array, &requested).unwrap();
        assert_eq!(quotes.len(), 2);
        assert_eq!(quotes[0].symbol.market, Market::Shenzhen);
        assert_eq!(
            quotes[1].symbol.market,
            Market::Beijing,
            "market comes from the request, not f13"
        );

        let object: Value = serde_json::json!({"rc":0,"data":{"diff":{
            "0":{"f2":12.34,"f5":1000,"f6":12340000,"f12":"000001","f14":"平安银行","f15":12.5,"f16":12.1,"f17":12.2,"f18":12.19}
        }}});
        let quotes = parse_batch(&object, &requested).unwrap();
        assert_eq!(quotes.len(), 1);
        assert_eq!(quotes[0].symbol.code, "000001");
    }

    #[test]
    fn split_missing_keeps_the_quotes_that_arrived() {
        let requested = [
            Symbol::new("600519", Market::Shanghai),
            Symbol::new("000001", Market::Shenzhen),
            Symbol::new("920799", Market::Beijing),
        ];
        // The batch answered for the first and the last symbol only.
        let body: Value = serde_json::json!({"rc":0,"data":{"diff":[
            {"f2":1481.78,"f5":1000,"f6":1481780,"f12":"600519","f14":"贵州茅台","f15":1495.0,"f16":1460.0,"f17":1470.0,"f18":1481.06},
            {"f2":36.24,"f5":2000,"f6":724800,"f12":"920799","f14":"艾融软件","f15":36.8,"f16":34.5,"f17":35.0,"f18":34.69}
        ]}});
        let quotes = parse_batch(&body, &requested).unwrap();
        let (kept, missing) = split_missing(&requested, quotes);

        assert_eq!(kept.len(), 2);
        // Request order is preserved, not response order.
        assert_eq!(kept[0].symbol.code, "600519");
        assert_eq!(kept[1].symbol.code, "920799");
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].code, "000001");
    }

    #[test]
    fn split_missing_ignores_rows_the_batch_skipped() {
        // `parse_batch` drops a row with neither a price nor a previous close;
        // the symbol must be retried instead of silently disappearing.
        let requested = [
            Symbol::new("600519", Market::Shanghai),
            Symbol::new("000001", Market::Shenzhen),
        ];
        let body: Value = serde_json::json!({"rc":0,"data":{"diff":[
            {"f2":1481.78,"f5":1000,"f6":1481780,"f12":"600519","f14":"贵州茅台","f15":1495.0,"f16":1460.0,"f17":1470.0,"f18":1481.06},
            {"f2":"-","f12":"000001","f14":"平安银行","f18":"-"}
        ]}});
        let quotes = parse_batch(&body, &requested).unwrap();
        assert_eq!(quotes.len(), 1);
        let (kept, missing) = split_missing(&requested, quotes);
        assert_eq!(kept.len(), 1);
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].code, "000001");
    }

    #[test]
    fn batch_shape_mismatch_is_an_error_so_the_caller_can_fall_back() {
        let requested = [Symbol::new("600519", Market::Shanghai)];
        let wrong: Value = serde_json::json!({"rc":0,"data":{"x":[]}});
        assert!(matches!(
            parse_batch(&wrong, &requested),
            Err(EastmoneyError::Decode(_))
        ));
        let empty: Value = serde_json::json!({"rc":0,"data":{"diff":[]}});
        assert!(matches!(
            parse_batch(&empty, &requested),
            Err(EastmoneyError::Empty)
        ));
    }
}
