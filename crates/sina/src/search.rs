//! Search through `suggest3.sinajs.cn`.
//!
//! ```text
//! GET https://suggest3.sinajs.cn/suggest/?type=11&key=%E8%8C%85%E5%8F%B0&name=suggestdata
//! ```
//!
//! `type=11` limits results to A-shares. The body is GB18030 JavaScript:
//! `var suggestdata="贵州茅台,11,600519,sh600519,贵州茅台,...";` where a row is
//! `display,type,code,marketSymbol,name,...`.

use panban_core::SearchHit;
use panban_watchlist::{Board, Market, Symbol};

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
        if !is_supported_board(code, market) {
            continue;
        }
        if !seen.insert((code.to_owned(), market)) {
            continue;
        }
        hits.push(SearchHit {
            board: Board::from_code(code),
            symbol: Symbol::new(code, market),
            name: name.to_owned(),
        });
        if hits.len() >= 10 {
            break;
        }
    }
    Ok(hits)
}

fn is_supported_board(code: &str, market: Market) -> bool {
    match market {
        Market::Shanghai => matches!(&code[..3], "600" | "601" | "603" | "605" | "688" | "689"),
        Market::Shenzhen => matches!(&code[..3], "000" | "001" | "002" | "003" | "300" | "301"),
        Market::Beijing => code.starts_with('9') || code.starts_with('4') || code.starts_with('8'),
    }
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
    fn filters_non_a_share_and_unsupported_boards() {
        let body = r#"var suggestdata="腾讯控股,31,00700,hk00700,腾讯控股;;北京某股,11,830799,bj830799,某北交;平安银行,11,000001,sz000001,平安银行;;中芯国际,11,688981,sh688981,中芯国际";"#;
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
    fn query_is_percent_encoded() {
        assert_eq!(encode("茅台"), "%E8%8C%85%E5%8F%B0");
        assert_eq!(encode("600519"), "600519");
    }
}
