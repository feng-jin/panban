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
//! 4 high, 5 low, 8 volume (stocks: shares; indices: lots), 9 amount (yuan),
//! 30 date, 31 time.

use chrono::NaiveDateTime;
use panban_core::Quote;
use panban_watchlist::Symbol;

use crate::client::{BASE_QUOTE, SinaClient};
use crate::errors::SinaError;
use crate::{market_from_prefix, sina_symbol};

pub async fn quotes(client: &SinaClient, symbols: &[Symbol]) -> Result<Vec<Quote>, SinaError> {
    if symbols.is_empty() {
        return Ok(Vec::new());
    }
    fetch(client, symbols).await
}

async fn fetch(client: &SinaClient, symbols: &[Symbol]) -> Result<Vec<Quote>, SinaError> {
    let list = symbols
        .iter()
        .map(sina_symbol)
        .collect::<Vec<_>>()
        .join(",");
    let url = format!("{BASE_QUOTE}/list={list}");
    let body = client.get_text(&url).await?;
    let parsed = parse_snapshots(&body)?;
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
pub fn parse_snapshots(body: &str) -> Result<Vec<(Symbol, Quote)>, SinaError> {
    let mut quotes = Vec::new();
    for line in body.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("var hq_str_") else {
            continue;
        };
        let (market_symbol, payload) = rest
            .split_once('=')
            .ok_or_else(|| SinaError::Decode("快照记录缺少等号".into()))?;
        let symbol = parse_market_symbol(market_symbol)
            .ok_or_else(|| SinaError::Decode("快照记录股票代码无效".into()))?;
        let payload = payload.trim().trim_end_matches(';');
        let payload = payload.trim_matches('"');
        if payload.is_empty() {
            continue;
        }
        if let Some(quote) = parse_fields(&symbol, payload)? {
            quotes.push((symbol, quote));
        }
    }
    Ok(quotes)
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

fn parse_fields(symbol: &Symbol, payload: &str) -> Result<Option<Quote>, SinaError> {
    let fields: Vec<&str> = payload.split(',').collect();
    if fields.len() < 32 {
        return Err(SinaError::Decode("快照记录字段不足".into()));
    }
    let name = fields[0].trim();
    if name.is_empty() {
        return Err(SinaError::Decode("快照记录缺少股票名称".into()));
    }
    let number = |index: usize| {
        fields[index]
            .trim()
            .parse::<f64>()
            .map_err(|error| SinaError::Decode(format!("快照字段 {index} 无效：{error}")))
    };
    let prev_close = number(2)?;
    let last = number(3)?;
    if prev_close <= 0.0 && last <= 0.0 {
        return Ok(None);
    }
    let open = number(1)?;
    let high = number(4)?;
    let low = number(5)?;
    let shares = number(8)?;
    let amount = number(9)?;
    if [prev_close, last, open, high, low, shares, amount]
        .into_iter()
        .any(|value| !value.is_finite() || value < 0.0)
        || (last > 0.0 && (open <= 0.0 || high < open.max(last).max(low) || low > open.min(last)))
    {
        return Err(SinaError::Decode("快照记录数值或 OHLC 关系无效".into()));
    }
    let updated_at = parse_updated_at(fields[30], fields[31])
        .ok_or_else(|| SinaError::Decode("快照记录时间无效".into()))?;

    Ok(Some(Quote {
        symbol: symbol.clone(),
        name: name.to_owned(),
        last,
        prev_close,
        open,
        high,
        low,
        // Stocks report shares in this field; indices report lots (hands).
        // Dividing an index by 100 understates its volume and the synthesized
        // daily candle by two orders of magnitude.
        volume: if symbol.is_index() {
            shares
        } else {
            shares / 100.0
        },
        amount,
        turnover: None,
        updated_at,
    }))
}

fn parse_updated_at(date: &str, time: &str) -> Option<i64> {
    let value = format!("{} {}", date.trim(), time.trim());
    let naive = NaiveDateTime::parse_from_str(&value, "%Y-%m-%d %H:%M:%S").ok()?;
    Some(panban_core::clock::market_ms(naive))
}

#[cfg(test)]
mod tests {
    use super::*;
    use panban_watchlist::Market;

    // Captured verbatim from `hq.sinajs.cn` on 2026-12-03 Asia/Shanghai. The
    // trailing metadata after the date/time is variable: a Shanghai listing
    // appends 2 fields, a Beijing listing 7. The date and time therefore stay
    // pinned at indices 30 and 31 and must NOT be read from the end.
    const SNAPSHOT: &str = r#"var hq_str_sh600519="贵州茅台,1477.020,1481.780,1485.000,1485.000,1466.000,1483.000,1485.000,2983443,4403979322.000,100,1483.000,100,1482.170,1000,1482.070,200,1481.800,300,1481.100,27320,1485.000,100,1485.020,800,1485.150,100,1485.160,100,1485.190,2026-12-03,15:34:59,00,D|300|445500.00";
var hq_str_sz000001="平安银行,12.180,12.110,12.100,12.200,12.020,12.090,12.100,96696884,1170803424.950,274419,12.090,330400,12.080,89700,12.070,188900,12.060,494600,12.050,98900,12.100,263602,12.110,159900,12.120,198400,12.130,203500,12.140,2026-12-03,15:36:00,00,D|12800|154880.000";
var hq_str_bj920799="艾融软件,33.660,34.690,36.240,36.660,33.150,36.230,36.240,14327247,505886832.370,2017,36.230,3746,36.220,8456,36.210,58584,36.200,1000,36.150,66361,36.240,6762,36.250,3001,36.260,7487,36.270,100,36.280,2026-12-03,15:30:02,00,112.4837,0.0000,0,8300000,B,T";
"#;

    const INDEX_SNAPSHOT: &str = r#"var hq_str_sh000001="上证指数,3554.2584,3553.6697,3562.5017,3568.8463,3547.2566,0,0,400978698,528167810588,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,2026-12-29,15:35:58,00,";
"#;

    #[test]
    fn parses_real_snapshot_and_converts_volume_to_lots() {
        let quotes = parse_snapshots(SNAPSHOT).unwrap();
        assert_eq!(quotes.len(), 3);

        let (symbol, quote) = &quotes[0];
        assert_eq!(symbol.code, "600519");
        assert_eq!(symbol.market, Market::Shanghai);
        assert_eq!(quote.name, "贵州茅台");
        assert!((quote.last - 1485.0).abs() < 1e-9);
        assert!((quote.prev_close - 1481.78).abs() < 1e-9);
        assert!((quote.open - 1477.02).abs() < 1e-9);
        assert!((quote.high - 1485.0).abs() < 1e-9);
        assert!((quote.low - 1466.0).abs() < 1e-9);
        // 2,983,443 shares == 29,834.43 lots
        assert!((quote.volume - 29834.43).abs() < 1e-6);
        assert!((quote.amount - 4_403_979_322.0).abs() < 1.0);
        // The timestamp must come from fields 30/31, not from `now_ms`.
        assert_eq!(quote.updated_at, 1_796_283_299_000);
    }

    #[test]
    fn index_snapshot_volume_is_already_in_lots() {
        let quotes = parse_snapshots(INDEX_SNAPSHOT).unwrap();
        let (symbol, quote) = &quotes[0];
        assert_eq!(*symbol, Symbol::new("000001", Market::Shanghai));
        assert!(symbol.is_index());
        // The index snapshot's field 8 is lots: the daily K reports
        // 40,097,869,800 shares for this session, i.e. 400,978,698 lots.
        assert!((quote.volume - 400_978_698.0).abs() < 1e-6);
        assert!((quote.amount - 528_167_810_588.0).abs() < 1.0);
    }

    #[test]
    fn beijing_tail_does_not_shift_the_timestamp() {
        // The Beijing row carries seven extra trailing fields; a
        // `fields[len - 3]` style read would pick up "B" instead of the date.
        let quotes = parse_snapshots(SNAPSHOT).unwrap();
        let (symbol, quote) = quotes.last().unwrap();
        assert_eq!(symbol.code, "920799");
        assert_eq!(symbol.market, Market::Beijing);
        assert_eq!(quote.name, "艾融软件");
        assert_eq!(quote.updated_at, 1_796_283_002_000);
    }

    #[test]
    fn empty_body_is_valid_and_short_rows_are_errors() {
        assert!(
            parse_snapshots("var hq_str_sh600519=\"\";\n")
                .unwrap()
                .is_empty()
        );
        assert!(parse_snapshots("var hq_str_sz000001=\"平安银行,1\";\n").is_err());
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
