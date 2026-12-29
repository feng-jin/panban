//! Search through `suggest3.sinajs.cn`.
//!
//! ```text
//! GET https://suggest3.sinajs.cn/suggest/?type=11&key=%E8%8C%85%E5%8F%B0&name=suggestdata
//! ```
//!
//! `type=11` returns A-shares and mainland indices. The body is GB18030
//! JavaScript: `var suggestdata="贵州茅台,11,600519,sh600519,贵州茅台,...";`
//! where a row is `display,type,code,marketSymbol,name,...`.

use panban_core::SearchHit;
use panban_watchlist::Symbol;

use crate::client::{BASE_SEARCH, SinaClient};
use crate::errors::SinaError;
use crate::market_from_prefix;

pub async fn search(client: &SinaClient, query: &str) -> Result<Vec<SearchHit>, SinaError> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let url = format!(
        "{BASE_SEARCH}?type=11&key={}&name=suggestdata",
        encode(query)
    );
    let body = client.get_text(&url).await?;
    parse_search(&body)
}

pub fn parse_search(body: &str) -> Result<Vec<SearchHit>, SinaError> {
    let Some(start) = body.find('"') else {
        return Err(SinaError::Decode("搜索响应缺少起始引号".into()));
    };
    let Some(end) = body.rfind("\";") else {
        return Err(SinaError::Decode("搜索响应缺少结束标记".into()));
    };
    if start >= end {
        return Err(SinaError::Decode("搜索响应边界无效".into()));
    }
    let payload = &body[start + 1..end];
    // The provider's documented no-match reply is an empty quoted string.
    // That is a valid "no results", not a malformed response.
    if payload.trim().is_empty() {
        return Ok(Vec::new());
    }

    let mut hits = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for row in payload.split(';') {
        let fields: Vec<&str> = row.split(',').collect();
        if fields.len() < 5 {
            continue;
        }
        let code = fields[2].trim();
        let market_symbol = fields[3].trim();
        let name = fields[4].trim();
        if name.is_empty() || code.len() != 6 {
            continue;
        }
        let Some(prefix) = market_symbol.get(..2) else {
            continue;
        };
        let Some(market) = market_from_prefix(prefix) else {
            continue;
        };
        let symbol = Symbol::new(code, market);
        if !symbol.is_index() && symbol.board().is_none() {
            continue;
        }
        if !seen.insert((code.to_owned(), market)) {
            continue;
        }
        hits.push(SearchHit {
            board: symbol.board(),
            symbol,
            name: name.to_owned(),
        });
    }
    Ok(hits)
}

fn encode(value: &str) -> String {
    // A minimal percent-encoder for the query value; the API expects a raw
    // UTF-8 percent-encoded query and rejects unescaped Chinese.
    let mut encoded = String::with_capacity(value.len() * 3);
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                encoded.push(*byte as char)
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;
    use panban_watchlist::Market;

    // Captured live 2026-12-02 16:29 Asia/Shanghai.
    const SUGGEST: &str =
        r#"var suggestdata="贵州茅台,11,600519,sh600519,贵州茅台,,贵州茅台,99,1,ESG,,,";"#;

    #[test]
    fn parses_a_share_suggestion() {
        let hits = parse_search(SUGGEST).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "贵州茅台");
        assert_eq!(hits[0].symbol.secid(), "1.600519");
    }

    #[test]
    fn parses_mainland_index_suggestions() {
        // Captured live on 2026-12-27 Asia/Shanghai.
        let body = r#"var suggestdata="上证指数,11,000001,sh000001,上证指数,,上证指数,99,1,,,,;中证500,11,000905,sh000905,中证500,,中证500,99,1,,,,;创业板指,11,399006,sz399006,创业板指,,创业板指,99,1,,,,;北证50,11,899050,bj899050,北证50,,北证50,99,1,,,,";"#;
        let hits = parse_search(body).unwrap();
        let secids: Vec<String> = hits.iter().map(|hit| hit.symbol.secid()).collect();
        assert_eq!(secids, ["1.000001", "1.000905", "0.399006", "0.899050"]);
        assert_eq!(hits[3].symbol.market, Market::Beijing);
        assert!(hits.iter().all(|hit| hit.symbol.is_index()));
        assert!(hits.iter().all(|hit| hit.board.is_none()));
    }

    #[test]
    fn keeps_all_supported_rows_from_the_provider() {
        let rows = (0..12)
            .map(|index| {
                let code = format!("600{index:03}");
                format!("银行{index},11,{code},sh{code},银行{index},,银行{index},99,1,,,,")
            })
            .collect::<Vec<_>>()
            .join(";");
        let body = format!("var suggestdata=\"{rows}\";");
        let hits = parse_search(&body).unwrap();
        assert_eq!(hits.len(), 12);
        assert_eq!(hits[11].symbol.code, "600011");
    }

    #[test]
    fn filters_unsupported_markets_and_boards() {
        let body = r#"var suggestdata="腾讯控股,31,00700,hk00700,腾讯控股;沪市B股,11,900901,sh900901,沪市B股;深市B股,11,200002,sz200002,深市B股;北京某股,11,830799,bj830799,某北交;平安银行,11,000001,sz000001,平安银行;;中芯国际,11,688981,sh688981,中芯国际";"#;
        let hits = parse_search(body).unwrap();
        let codes: Vec<&str> = hits.iter().map(|hit| hit.symbol.code.as_str()).collect();
        assert_eq!(codes, ["830799", "000001", "688981"]);
        assert_eq!(hits[0].symbol.market, Market::Beijing);
    }

    #[test]
    fn malformed_search_envelopes_are_errors() {
        assert!(parse_search("not a search response").is_err());
    }

    #[test]
    fn an_empty_suggestion_list_is_no_matches_not_an_error() {
        let hits = parse_search(r#"var suggestdata="";"#).unwrap();
        assert!(hits.is_empty());
    }

    #[test]
    fn query_is_percent_encoded() {
        assert_eq!(encode("茅台"), "%E8%8C%85%E5%8F%B0");
        assert_eq!(encode("600519"), "600519");
    }
}
