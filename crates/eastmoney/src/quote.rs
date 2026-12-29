//! Realtime quotes.
//!
//! Single-stock `stock/get` is verified. Batch `ulist.np/get` could not be
//! verified from this network, so it is parsed defensively and the caller falls
//! back to single requests per symbol the moment the batch payload does not
//! look like the documented `{"data":{"diff":[...]}}` shape.

use std::time::Duration;

use serde_json::Value;
use tokio::task::JoinSet;

use crate::client::{BASE_PUSH, EastmoneyClient};
use crate::errors::EastmoneyError;
use crate::parser::{envelope_data, number, text};
use panban_core::Quote;
use panban_watchlist::Symbol;
use tracing::{debug, trace};

/// Most public quote endpoints accept a batch of this size comfortably.
const BATCH_SIZE: usize = 40;
/// A failed batch must not turn one poll into an unbounded sequence of
/// single-symbol requests. Four at a time, with one shared budget, keeps the
/// fallback useful without hammering the endpoint.
const FALLBACK_CONCURRENCY: usize = 4;
const FALLBACK_BUDGET: Duration = Duration::from_secs(12);

const QUOTE_FIELDS: &str = "f43,f44,f45,f46,f47,f48,f57,f58,f60,f86,f124,f168,f169,f170";

/// Requested batch fields; keep the parse below in sync.
const BATCH_FIELDS: &str = "f2,f3,f4,f5,f6,f8,f12,f13,f14,f15,f16,f17,f18,f86,f124";

/// Eastmoney does not document a timestamp here, so it is read only when the
/// response happens to carry one. `f124` is the last-trade time, which is what
/// staleness should measure; `f86` is the provider's update time and can stay
/// fresh while a stock has not traded for days. A missing or unexpected value
/// falls back to local receipt time, which is the pre-existing behavior; a
/// present market timestamp makes `stale` and the monotonic quote merge
/// meaningful for this provider too.
fn observation_time(object: &Value) -> Option<i64> {
    ["f124", "f86"]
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
    let mut missing = Vec::new();
    let mut first_error: Option<EastmoneyError> = None;

    for chunk in symbols.chunks(BATCH_SIZE) {
        // Keep whatever the batch returned and retry only the symbols it did
        // not cover. A single delisted or suspended code must never throw away
        // the quotes that did arrive: one bad row used to fail the whole
        // refresh once the per-symbol fallback hit it.
        match fetch_batch(client, chunk).await {
            Ok(quotes) => {
                let (mut quotes, mut chunk_missing) = split_missing(chunk, quotes);
                collected.append(&mut quotes);
                missing.append(&mut chunk_missing);
            }
            // A shape mismatch, an empty payload or a network failure defers
            // to the verified single-quote endpoint for this chunk. Rate
            // limiting and server errors do not: retrying those per symbol is
            // exactly what deepens an edge block.
            Err(error) if should_fallback(&error) => {
                debug!(%error, "batch quote request failed; deferring to single-symbol fallback");
                first_error.get_or_insert(error);
                missing.extend(chunk.iter().cloned());
            }
            Err(error) => {
                failures.push(error);
            }
        }
    }

    if !missing.is_empty() {
        // The fallback budget is deliberately smaller than a full watchlist
        // can be served in. Rotate the starting symbol by the number of
        // attempts already made, so the next poll serves the symbols this one
        // did not reach instead of always timing out on the same tail.
        rotate_missing(&mut missing, client.fallback_cursor());
        let deadline = tokio::time::Instant::now() + FALLBACK_BUDGET;
        fetch_fallback(client, missing, deadline, &mut collected, &mut failures).await;
    }

    if collected.is_empty() {
        return Err(failures
            .into_iter()
            .next()
            .or(first_error)
            .unwrap_or(EastmoneyError::Empty));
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

fn rotate_missing<T>(items: &mut [T], cursor: usize) {
    if !items.is_empty() {
        items.rotate_left(cursor % items.len());
    }
}

/// Whether a failed batch is worth retrying one symbol at a time.
fn should_fallback(error: &EastmoneyError) -> bool {
    match error {
        EastmoneyError::Http(403 | 429) | EastmoneyError::RateLimited => false,
        EastmoneyError::Http(status) if (500..=599).contains(status) => false,
        _ => true,
    }
}

async fn fetch_fallback(
    client: &EastmoneyClient,
    symbols: Vec<Symbol>,
    deadline: tokio::time::Instant,
    collected: &mut Vec<Quote>,
    failures: &mut Vec<EastmoneyError>,
) {
    let mut remaining = symbols.into_iter();
    let mut set: JoinSet<(Symbol, Result<Quote, EastmoneyError>)> = JoinSet::new();
    let mut completed = 0usize;
    loop {
        while set.len() < FALLBACK_CONCURRENCY {
            let Some(symbol) = remaining.next() else {
                break;
            };
            let client = client.clone();
            set.spawn(async move {
                let result = fetch_single(&client, &symbol).await;
                (symbol, result)
            });
        }
        if set.is_empty() {
            break;
        }
        match tokio::time::timeout_at(deadline, set.join_next()).await {
            Ok(Some(Ok((_symbol, Ok(quote))))) => {
                completed += 1;
                collected.push(quote);
            }
            Ok(Some(Ok((symbol, Err(error))))) => {
                completed += 1;
                trace!(%symbol, %error, "single quote unavailable");
                failures.push(error);
            }
            Ok(Some(Err(error))) => {
                trace!(%error, "single quote task failed");
            }
            Ok(None) => break,
            Err(_) => {
                debug!(
                    pending = set.len(),
                    "single quote fallback budget exhausted"
                );
                set.abort_all();
                break;
            }
        }
    }
    // Advance by requests that actually completed, not by spawned tasks that
    // the budget cancelled: the next poll must retry those cancelled symbols
    // first rather than skip past them.
    client.advance_fallback_cursor(completed);
}

/// Splits a batch response into the quotes that arrived and the symbols that
/// still need a single request. Order follows the request, so the UI keeps the
/// watchlist order.
fn split_missing(requested: &[Symbol], quotes: Vec<Quote>) -> (Vec<Quote>, Vec<Symbol>) {
    let mut present: std::collections::HashMap<Symbol, Quote> = quotes
        .into_iter()
        .map(|quote| (quote.symbol.clone(), quote))
        .collect();
    let mut kept = Vec::with_capacity(requested.len());
    let mut missing = Vec::new();
    for symbol in requested {
        match present.remove(symbol) {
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
    // If f13 is absent from a row, code-only matching is unambiguous unless
    // the request itself has two markets for the same digits. In that case
    // leave the symbol missing so the single-symbol path can resolve it.
    let mut seen_codes = std::collections::HashSet::new();
    let mut duplicate_codes = std::collections::HashSet::new();
    for symbol in requested {
        if !seen_codes.insert(symbol.code.as_str()) {
            duplicate_codes.insert(symbol.code.as_str());
        }
    }
    for symbol in requested {
        let Some(row) = rows
            .iter()
            .find(|row| row_matches(row, symbol, &duplicate_codes))
        else {
            continue;
        };
        match parse_batch_row(row, symbol, received_at) {
            Ok(Some(quote)) => quotes.push(quote),
            Ok(None) => {}
            // One malformed row must not discard the other symbols in the
            // batch: leave it missing so only that symbol is retried.
            Err(error) => debug!(%symbol, %error, "skipping malformed batch quote row"),
        }
    }
    Ok(quotes)
}

fn row_matches(
    row: &Value,
    symbol: &Symbol,
    duplicate_codes: &std::collections::HashSet<&str>,
) -> bool {
    if text(row, "f12").as_deref() != Some(symbol.code.as_str()) {
        return false;
    }
    // f13 is Eastmoney's market number (1 = Shanghai, 0 = Shenzhen/Beijing).
    // Matching on the code alone mixes an index with a stock on the other
    // exchange when both use the same six digits (e.g. 000001).
    match number(row, "f13") {
        Some(value) if value.is_finite() => value.round() as u8 == symbol.market.secid_prefix(),
        _ => !duplicate_codes.contains(symbol.code.as_str()),
    }
}

fn parse_batch_row(
    row: &Value,
    symbol: &Symbol,
    received_at: i64,
) -> Result<Option<Quote>, EastmoneyError> {
    let last = number(row, "f2").unwrap_or(0.0);
    let prev_close = number(row, "f18").unwrap_or(0.0);
    if last <= 0.0 && prev_close <= 0.0 {
        return Ok(None);
    }
    let traded = last > 0.0;
    if !last.is_finite() || last < 0.0 || !prev_close.is_finite() || prev_close <= 0.0 {
        return Err(EastmoneyError::Decode("批量行情最新价或昨收无效".into()));
    }
    let name =
        text(row, "f14").ok_or_else(|| EastmoneyError::Decode("批量行情缺少股票名称".into()))?;
    let open = quote_number(row, "f17", traded)?;
    let high = quote_number(row, "f15", traded)?;
    let low = quote_number(row, "f16", traded)?;
    let volume = quote_number(row, "f5", traded)?;
    let amount = quote_number(row, "f6", traded)?;
    if traded && (open <= 0.0 || high < open.max(last).max(low) || low > open.min(last)) {
        return Err(EastmoneyError::Decode("批量行情 OHLC 关系无效".into()));
    }
    Ok(Some(Quote {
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
    }))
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

    #[test]
    fn batch_matches_an_index_and_a_stock_that_share_six_digits() {
        let requested = [
            Symbol::new("000001", Market::Shanghai),
            Symbol::new("000001", Market::Shenzhen),
        ];
        let body: Value = serde_json::json!({"rc":0,"data":{"total":2,"diff":[
            {"f2":3562.50,"f5":400978698,"f6":528167810588.0,"f12":"000001","f13":1,"f14":"上证指数","f15":3568.85,"f16":3547.26,"f17":3554.26,"f18":3553.67},
            {"f2":12.34,"f5":1000,"f6":12340000.0,"f12":"000001","f13":0,"f14":"平安银行","f15":12.5,"f16":12.1,"f17":12.2,"f18":12.19}
        ]}});
        let quotes = parse_batch(&body, &requested).unwrap();
        let (kept, missing) = split_missing(&requested, quotes);
        assert!(missing.is_empty());
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0].name, "上证指数");
        assert_eq!(kept[0].last, 3562.50);
        assert_eq!(kept[1].name, "平安银行");
        assert_eq!(kept[1].last, 12.34);
    }

    #[test]
    fn a_malformed_batch_row_only_retries_that_symbol() {
        let requested = [
            Symbol::new("600519", Market::Shanghai),
            Symbol::new("000001", Market::Shenzhen),
        ];
        let body: Value = serde_json::json!({"rc":0,"data":{"diff":[
            {"f2":1481.78,"f5":1000,"f6":1481780,"f12":"600519","f13":1,"f14":"贵州茅台","f15":1495.0,"f16":1460.0,"f17":1470.0,"f18":1481.06},
            {"f2":12.34,"f5":1000,"f6":12340000,"f12":"000001","f13":0,"f14":"平安银行","f15":12.5,"f16":12.1,"f17":"-","f18":12.19}
        ]}});
        let quotes = parse_batch(&body, &requested).unwrap();
        let (kept, missing) = split_missing(&requested, quotes);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].symbol.code, "600519");
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].code, "000001");
    }

    #[test]
    fn rate_limited_batches_do_not_fan_out_into_single_requests() {
        assert!(!should_fallback(&EastmoneyError::Http(429)));
        assert!(!should_fallback(&EastmoneyError::Http(403)));
        assert!(!should_fallback(&EastmoneyError::Http(503)));
        assert!(!should_fallback(&EastmoneyError::RateLimited));
        assert!(should_fallback(&EastmoneyError::Decode("shape".into())));
        assert!(should_fallback(&EastmoneyError::Empty));
        assert!(should_fallback(&EastmoneyError::Network("reset".into())));
    }

    #[test]
    fn fallback_attempts_rotate_past_the_first_window() {
        let mut symbols: Vec<i32> = (0..40).collect();
        rotate_missing(&mut symbols, 0);
        assert_eq!(symbols[0], 0);
        rotate_missing(&mut symbols, 23);
        assert_eq!(symbols[0], 23);
        assert_eq!(symbols[16], 39);
        assert_eq!(symbols[17], 0);
        rotate_missing(&mut symbols, 40);
        assert_eq!(symbols[0], 23, "a full rotation returns to the same start");
    }
}
