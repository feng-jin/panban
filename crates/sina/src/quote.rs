//! Snapshot quotes from `hq.sinajs.cn`.
//!
//! One request covers every watched symbol:
//!
//! ```text
//! GET https://hq.sinajs.cn/list=sh600519,sz300750
//! Referer: https://finance.sina.com.cn/
//! ```
//!
//! The body is GB18030-encoded JavaScript, one `var hq_str_<symbol>="...";`
//! line per stock. Fields used here: 0 name, 1 open, 2 previous close, 3 last,
//! 4 high, 5 low, 8 volume (shares), 9 amount (yuan), 30 date, 31 time.

use chrono::{FixedOffset, NaiveDateTime, TimeZone};
use panban_core::Quote;
use panban_watchlist::Symbol;

use crate::client::{BASE_QUOTE, SinaClient};
use crate::errors::SinaError;
use crate::{market_from_prefix, sina_symbol};

pub async fn quotes(client: &SinaClient, symbols: &[Symbol]) -> Result<Vec<Quote>, SinaError> {
    if symbols.is_empty() {
        return Ok(Vec::new());
    }
    let worker = client.clone();
    let symbols = symbols.to_vec();
    client
        .spawn(async move { fetch(&worker, &symbols).await })
        .await
}

async fn fetch(client: &SinaClient, symbols: &[Symbol]) -> Result<Vec<Quote>, SinaError> {
    let list = symbols
        .iter()
        .map(sina_symbol)
        .collect::<Vec<_>>()
        .join(",");
    let url = format!("{BASE_QUOTE}/list={list}");
    let body = client.get_text(&url).await?;
    let parsed = parse_snapshots(&body);
    let mut quotes = Vec::with_capacity(symbols.len());
    for symbol in symbols {
        if let Some(quote) = parsed
            .iter()
            .find(|(parsed_symbol, _)| parsed_symbol == symbol)
            .map(|(_, quote)| quote.clone())
        {
            quotes.push(quote);
        }
    }
    if quotes.is_empty() {
        return Err(SinaError::Empty);
    }
    Ok(quotes)
}

/// Parses every `hq_str_*` line. Symbols whose body is empty (suspended or
/// delisted) are skipped instead of becoming zero quotes.
pub fn parse_snapshots(body: &str) -> Vec<(Symbol, Quote)> {
    let mut quotes = Vec::new();
    for line in body.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("var hq_str_") else {
            continue;
        };
        let Some((market_symbol, payload)) = rest.split_once('=') else {
            continue;
        };
        let Some(symbol) = parse_market_symbol(market_symbol) else {
            continue;
        };
        let payload = payload.trim().trim_end_matches(';');
        let payload = payload.trim_matches('"');
        if payload.is_empty() {
            continue;
        }
        if let Some(quote) = parse_fields(&symbol, payload) {
            quotes.push((symbol, quote));
        }
    }
    quotes
}

fn parse_market_symbol(value: &str) -> Option<Symbol> {
    let value = value.trim();
    if value.len() < 8 {
        return None;
    }
    let (prefix, code) = value.split_at(2);
    let market = market_from_prefix(prefix)?;
    if code.len() != 6 || !code.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some(Symbol::new(code, market))
}

fn parse_fields(symbol: &Symbol, payload: &str) -> Option<Quote> {
    let fields: Vec<&str> = payload.split(',').collect();
    if fields.len() < 32 {
        return None;
    }
    let name = fields[0].trim();
    if name.is_empty() {
        return None;
    }
    let prev_close = fields[2].trim().parse::<f64>().ok()?;
    let last = fields[3].trim().parse::<f64>().ok()?;
    if prev_close <= 0.0 && last <= 0.0 {
        return None;
    }
    let open = fields[1].trim().parse::<f64>().unwrap_or(0.0);
    let high = fields[4].trim().parse::<f64>().unwrap_or(0.0);
    let low = fields[5].trim().parse::<f64>().unwrap_or(0.0);
    // Sina reports volume in shares; PanBan's model is in lots (手).
    let shares = fields[8].trim().parse::<f64>().unwrap_or(0.0);
    let amount = fields[9].trim().parse::<f64>().unwrap_or(0.0);

    Some(Quote {
        symbol: symbol.clone(),
        name: name.to_owned(),
        last,
        prev_close,
        open,
        high,
        low,
        volume: (shares / 100.0).max(0.0),
        amount,
        turnover: None,
        updated_at: parse_updated_at(fields[30], fields[31]).unwrap_or_else(crate::now_ms),
    })
}

fn parse_updated_at(date: &str, time: &str) -> Option<i64> {
    let offset = FixedOffset::east_opt(8 * 3600)?;
    let value = format!("{} {}", date.trim(), time.trim());
    let naive = NaiveDateTime::parse_from_str(&value, "%Y-%m-%d %H:%M:%S").ok()?;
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

    // Captured live 2026-12-02 16:29 Asia/Shanghai.
    const SNAPSHOT: &str = r#"var hq_str_sh600519="贵州茅台,1470.580,1481.060,1481.780,1494.740,1462.000,1481.780,1484.460,3982832,5897556354.000,2924,1481.780,100,1481.730,100,1481.700,500,1481.690,200,1481.660,100,1484.460,100,1484.490,2300,1485.000,600,1485.010,100,1485.020,20,2026-12-02,15:00:00,00";
var hq_str_sz300750="宁德时代,218.010,220.000,212.800,218.950,205.750,212.790,212.800,74038698,15694049694.360,100,212.790,800,212.780,600,212.770,100,212.760,500,212.750,700,212.740,200,212.730,300,212.720,900,213.000,100,213.010,200,213.020,300,213.030,400,213.040,500,2026-12-02,15:00:00,00";
"#;

    #[test]
    fn parses_real_snapshot_and_converts_volume_to_lots() {
        let quotes = parse_snapshots(SNAPSHOT);
        assert_eq!(quotes.len(), 2);
        assert_eq!(quotes[1].0.market, Market::Shenzhen);
        let (symbol, quote) = &quotes[0];
        assert_eq!(symbol.code, "600519");
        assert_eq!(symbol.market, Market::Shanghai);
        assert_eq!(quote.name, "贵州茅台");
        assert!((quote.last - 1481.78).abs() < 1e-9);
        assert!((quote.prev_close - 1481.06).abs() < 1e-9);
        // 3,982,832 shares == 39,828 lots
        assert!((quote.volume - 39828.32).abs() < 1e-6);
        assert!((quote.amount - 5_897_556_354.0).abs() < 1.0);
        assert!(quote.updated_at > 0);
    }

    #[test]
    fn empty_body_and_short_rows_are_skipped() {
        let body = "var hq_str_sh600519=\"\";\nvar hq_str_sz000001=\"平安银行,1\";\n";
        assert!(parse_snapshots(body).is_empty());
    }

    #[test]
    fn beijing_symbols_use_bj_prefix() {
        let symbol = Symbol::new("920799", Market::Beijing);
        assert_eq!(sina_symbol(&symbol), "bj920799");
        assert_eq!(
            parse_market_symbol("bj920799").map(|symbol| symbol.market),
            Some(Market::Beijing)
        );
    }
}
