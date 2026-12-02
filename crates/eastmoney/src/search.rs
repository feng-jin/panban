//! Stock search (`searchapi.eastmoney.com/api/suggest/get`).
//!
//! Verified response shape (see `docs/eastmoney-api.md`): the payload is
//! `{"QuotationCodeTable": {"Data": [ ... ], "Status": 0, "TotalCount": n}}`
//! and `Data` is `null` when nothing matches. Only A-shares are returned:
//! `Classify == "AStock"` or `SecurityType` in {1 (沪A), 2 (深A), 27 (京A)}.

use serde_json::Value;

use crate::client::{BASE_SEARCH, EastmoneyClient};
use crate::errors::EastmoneyError;
use crate::parser::{number, text};
use panban_core::SearchHit;
use panban_watchlist::{Board, Market, Symbol};

/// Public token embedded in Eastmoney's own web page; optional but harmless.
const SEARCH_TOKEN: &str = "D43BF722C8E33BDC906FB84D85E326E8";

/// Searches through the client's own runtime. Kept in one place so no caller
/// accidentally polls an Eastmoney request on a non-Tokio executor.
pub async fn search(
    client: &EastmoneyClient,
    query: &str,
) -> Result<Vec<SearchHit>, EastmoneyError> {
    let worker = client.clone();
    let query = query.trim().to_owned();
    client
        .spawn(async move { search_inner(&worker, &query).await })
        .await
}

async fn search_inner(
    client: &EastmoneyClient,
    query: &str,
) -> Result<Vec<SearchHit>, EastmoneyError> {
    if query.is_empty() {
        return Ok(Vec::new());
    }
    if let Some(hits) = client.cached_search(query) {
        return Ok(hits);
    }

    let url = format!("{BASE_SEARCH}/api/suggest/get");
    let params = [
        ("input", query.to_string()),
        ("type", "14".to_string()),
        ("token", SEARCH_TOKEN.to_string()),
        ("count", "20".to_string()),
    ];
    let body = client.get_json(&url, &params).await?;
    let hits = parse_search(&body)?;
    client.store_search(query, &hits);
    Ok(hits)
}

pub fn parse_search(body: &Value) -> Result<Vec<SearchHit>, EastmoneyError> {
    let table = body
        .get("QuotationCodeTable")
        .ok_or_else(|| EastmoneyError::Decode("缺少 QuotationCodeTable".into()))?;

    let status = table.get("Status").and_then(Value::as_i64).unwrap_or(0);
    if status != 0 {
        let message = text(table, "Message").unwrap_or_default();
        return Err(EastmoneyError::Decode(format!(
            "搜索接口返回状态 {status}：{message}"
        )));
    }

    let Some(rows) = table.get("Data").and_then(Value::as_array) else {
        // Documented no-match response: Data is null, not [].
        return Ok(Vec::new());
    };

    let mut hits = Vec::new();
    for row in rows {
        if !is_a_share(row) {
            continue;
        }
        let Some(code) = text(row, "Code") else {
            continue;
        };
        let Some(name) = text(row, "Name") else {
            continue;
        };
        let security_type = number(row, "SecurityType").unwrap_or(0.0) as i64;
        let market = market_for(row, &code, security_type);
        let Some(market) = market else {
            continue;
        };
        hits.push(SearchHit {
            board: Board::from_code(&code),
            symbol: Symbol::new(code, market),
            name,
        });
    }
    Ok(hits)
}

fn is_a_share(row: &Value) -> bool {
    let classify = text(row, "Classify").unwrap_or_default();
    if classify == "AStock" {
        return true;
    }
    let security_type = number(row, "SecurityType").unwrap_or(0.0) as i64;
    matches!(security_type, 1 | 2 | 27)
}

fn market_for(row: &Value, code: &str, security_type: i64) -> Option<Market> {
    // Beijing is `0` like Shenzhen at the secid level, so it must be derived
    // from the security type rather than the prefix.
    if security_type == 27 {
        return Some(Market::Beijing);
    }
    if let Some(quote_id) = text(row, "QuoteID")
        && let Some((prefix, _)) = quote_id.split_once('.')
        && let Ok(prefix) = prefix.parse::<u8>()
        && let Some(market) = Market::from_secid_prefix(prefix)
    {
        return Some(market);
    }
    Market::infer_from_code(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Copied from a live response captured 2026-12-02 15:01 Asia/Shanghai.
    const MAOTAI: &str = r#"{
      "QuotationCodeTable": {
        "Data": [{
          "Code": "600519", "Name": "贵州茅台", "PinYin": "GZMT", "ID": "6005191",
          "JYS": "2", "Classify": "AStock", "MarketType": "1",
          "SecurityTypeName": "沪A", "SecurityType": "1", "MktNum": "1",
          "TypeUS": "2", "QuoteID": "1.600519", "UnifiedCode": "600519",
          "InnerCode": "46077278941243"
        }],
        "Status": 0, "Message": "成功", "TotalCount": 1, "BizCode": "", "BizMsg": ""
      }
    }"#;

    #[test]
    fn parses_a_share_hit() {
        let body: Value = serde_json::from_str(MAOTAI).unwrap();
        let hits = parse_search(&body).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "贵州茅台");
        assert_eq!(hits[0].symbol.secid(), "1.600519");
        assert_eq!(hits[0].board, Some(Board::ShanghaiMain));
    }

    #[test]
    fn null_data_means_no_matches() {
        let body: Value = serde_json::json!({
            "QuotationCodeTable": {"Data": null, "Status": 0, "TotalCount": 0}
        });
        assert!(parse_search(&body).unwrap().is_empty());
    }

    #[test]
    fn non_a_share_rows_are_filtered_out() {
        let body: Value = serde_json::json!({
            "QuotationCodeTable": {
                "Status": 0,
                "Data": [
                    {"Code": "00700", "Name": "腾讯控股", "Classify": "HK", "SecurityType": "6", "QuoteID": "116.00700"},
                    {"Code": "AAPL", "Name": "苹果", "Classify": "UsStock", "SecurityType": "20", "QuoteID": "105.AAPL"},
                    {"Code": "300750", "Name": "宁德时代", "Classify": "AStock", "SecurityType": "2", "QuoteID": "0.300750"},
                    {"Code": "920799", "Name": "艾融软件", "Classify": "NEEQ", "SecurityType": "27", "QuoteID": "0.920799"}
                ]
            }
        });
        let hits = parse_search(&body).unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].symbol.secid(), "0.300750");
        assert_eq!(hits[0].symbol.market, Market::Shenzhen);
        assert_eq!(hits[1].symbol.market, Market::Beijing);
        assert_eq!(hits[1].board, Some(Board::Beijing));
    }

    #[test]
    fn api_status_is_not_ignored() {
        let body: Value = serde_json::json!({
            "QuotationCodeTable": {"Status": 1, "Message": "参数错误", "Data": null}
        });
        assert!(matches!(
            parse_search(&body),
            Err(EastmoneyError::Decode(_))
        ));
    }
}
