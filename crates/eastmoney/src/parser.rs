//! Small, forgiving JSON helpers for Eastmoney responses.
//!
//! The API mixes numbers, numeric strings and `"-"` for missing values, so all
//! numeric reads go through here and any unexpected type becomes `None`
//! instead of a panic or a bogus zero.

use serde_json::Value;

use crate::errors::EastmoneyError;

/// Reads `data` from the standard `{"rc":0,"data":{...}}` envelope and turns a
/// non-zero `rc` into an error.
pub fn envelope_data(body: &Value) -> Result<&Value, EastmoneyError> {
    let rc = body.get("rc").and_then(Value::as_i64).unwrap_or(0);
    if rc != 0 {
        return Err(EastmoneyError::ApiCode(rc as i32));
    }
    match body.get("data") {
        Some(Value::Null) | None => Err(EastmoneyError::Empty),
        Some(data) => Ok(data),
    }
}

/// Numeric field lookup that accepts numbers and numeric strings.
pub fn number(object: &Value, key: &str) -> Option<f64> {
    match object.get(key)? {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
}

/// Same as [`number`] but treats a missing/invalid value as zero.
pub fn number_or_zero(object: &Value, key: &str) -> f64 {
    number(object, key).unwrap_or(0.0)
}

pub fn text(object: &Value, key: &str) -> Option<String> {
    match object.get(key)? {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// Splits a comma-separated quote row (`"2026-12-02 09:30,1480.0,..."`) and
/// parses each column as a float. Returns `None` when any column is invalid so
/// one bad row cannot poison the series.
pub fn columns_floats(row: &str, expected: usize) -> Option<Vec<f64>> {
    let mut values = Vec::with_capacity(expected);
    for column in row.split(',') {
        let value: f64 = column.trim().parse().ok()?;
        if !value.is_finite() {
            return None;
        }
        values.push(value);
    }
    if values.len() < expected {
        return None;
    }
    values.truncate(expected);
    Some(values)
}

/// `2026-12-02 09:30` / `2026-12-02` in Asia/Shanghai to Unix milliseconds.
pub fn parse_timestamp(text: &str, with_time: bool) -> Option<i64> {
    use chrono::{FixedOffset, NaiveDate, NaiveDateTime, TimeZone};

    let offset = FixedOffset::east_opt(8 * 3600)?;
    let text = text.trim();
    if with_time {
        let naive = NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").ok()?;
        Some(
            offset
                .from_local_datetime(&naive)
                .single()?
                .timestamp_millis(),
        )
    } else {
        let date = NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()?;
        // Daily bars are stamped at the close so ordering matches trading time.
        let naive = date.and_hms_opt(15, 0, 0)?;
        Some(
            offset
                .from_local_datetime(&naive)
                .single()?
                .timestamp_millis(),
        )
    }
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_accepts_numbers_strings_and_dashes() {
        let body: Value = serde_json::json!({"a": 12.5, "b": "13.5", "c": "-", "d": null});
        assert_eq!(number(&body, "a"), Some(12.5));
        assert_eq!(number(&body, "b"), Some(13.5));
        assert_eq!(number(&body, "c"), None);
        assert_eq!(number(&body, "d"), None);
        assert_eq!(number_or_zero(&body, "missing"), 0.0);
        assert_eq!(text(&body, "b"), Some("13.5".to_string()));
    }

    #[test]
    fn envelope_rejects_null_data_and_api_errors() {
        let ok: Value = serde_json::json!({"rc":0,"data":{"f43":1}});
        assert!(envelope_data(&ok).is_ok());

        let empty: Value = serde_json::json!({"rc":0,"data":null});
        assert!(matches!(envelope_data(&empty), Err(EastmoneyError::Empty)));

        let failed: Value = serde_json::json!({"rc":102,"data":null});
        assert!(matches!(
            envelope_data(&failed),
            Err(EastmoneyError::ApiCode(102))
        ));
    }

    #[test]
    fn column_rows_reject_junk_instead_of_using_partial_data() {
        assert_eq!(columns_floats("1,2,3", 3), Some(vec![1.0, 2.0, 3.0]));
        assert_eq!(columns_floats("1,2", 3), None);
        assert_eq!(columns_floats("1,x,3", 3), None);
        assert_eq!(columns_floats("1,inf,3", 3), None);
    }

    #[test]
    fn timestamps_use_market_timezone() {
        assert_eq!(
            parse_timestamp("2026-12-02 09:30", true),
            Some(1_796_175_000_000)
        );
        assert_eq!(
            parse_timestamp("2026-12-02", false),
            Some(1_796_194_800_000)
        );
        assert_eq!(parse_timestamp("not a date", false), None);
    }
}
