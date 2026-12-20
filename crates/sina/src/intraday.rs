//! Intraday series built from 1-minute bars plus the snapshot's previous close.
//!
//! Sina has no dedicated minute-line service (`getMinLine` answers "Service not
//! found"), so the intraday chart is the current day's `scale=1` bars. The
//! bars are stamped with the end of each minute, starting at 09:31, and carry
//! no average price; the average is computed as VWAP from cumulative amount and
//! volume.

use panban_chart::{IntradayData, IntradayPoint};
use panban_watchlist::Symbol;

use crate::client::SinaClient;
use crate::errors::SinaError;
use crate::kline::{fetch_bars, parse_day};
use crate::quote;

pub async fn intraday(client: &SinaClient, symbol: &Symbol) -> Result<IntradayData, SinaError> {
    let snapshot = quote::quotes(client, std::slice::from_ref(symbol))
        .await?
        .into_iter()
        .next()
        .ok_or(SinaError::Empty)?;
    let raw = fetch_bars(client, symbol, 1, 250).await?;
    build_intraday(symbol, snapshot.prev_close, raw)
}

fn build_intraday(
    symbol: &Symbol,
    pre_close: f64,
    raw: Vec<crate::kline::RawBar>,
) -> Result<IntradayData, SinaError> {
    if !pre_close.is_finite() || pre_close <= 0.0 {
        return Err(SinaError::Decode("分时数据缺少有效昨收".into()));
    }
    let Some(last_day) = raw
        .last()
        .and_then(|bar| bar.day.get(..10))
        .map(str::to_owned)
    else {
        return Err(SinaError::Empty);
    };

    let mut cumulative_shares = 0.0f64;
    let mut cumulative_amount = 0.0f64;
    let mut points = Vec::new();
    for bar in raw {
        if !bar.day.starts_with(&last_day) {
            continue;
        }
        let timestamp =
            parse_day(&bar.day).ok_or_else(|| SinaError::Decode("分时记录时间无效".into()))?;
        cumulative_shares += bar.volume_shares;
        cumulative_amount += bar.amount.unwrap_or(0.0);
        let avg_price = if cumulative_shares > 0.0 {
            cumulative_amount / cumulative_shares
        } else {
            bar.close
        };
        points.push(IntradayPoint {
            timestamp,
            price: bar.close,
            avg_price,
            volume: bar.volume_shares / 100.0,
            amount: bar.amount.unwrap_or(0.0),
        });
    }

    if points.is_empty() {
        return Err(SinaError::Empty);
    }

    IntradayData {
        symbol: symbol.clone(),
        pre_close,
        points,
    }
    .normalize()
    .map_err(|error| SinaError::Decode(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kline::RawBar;
    use panban_watchlist::Market;

    fn bar(day: &str, close: f64, shares: f64, amount: f64) -> RawBar {
        RawBar {
            day: day.into(),
            open: close,
            high: close,
            low: close,
            close,
            volume_shares: shares,
            amount: Some(amount),
        }
    }

    #[test]
    fn keeps_only_the_latest_day_and_computes_vwap() {
        let raw = vec![
            bar("2026-12-01 15:00:00", 10.0, 1000.0, 10_000.0),
            bar("2026-12-02 09:31:00", 11.0, 1000.0, 11_000.0),
            bar("2026-12-02 09:32:00", 13.0, 1000.0, 13_000.0),
        ];
        let data = build_intraday(&Symbol::new("600519", Market::Shanghai), 12.0, raw).unwrap();
        assert_eq!(data.points.len(), 2);
        assert!((data.pre_close - 12.0).abs() < 1e-9);
        assert!(
            (data.points[1].avg_price - 12.0).abs() < 1e-9,
            "VWAP of 11 and 13"
        );
        assert!(
            (data.points[0].volume - 10.0).abs() < 1e-9,
            "1000 shares = 10 lots"
        );
    }

    #[test]
    fn missing_pre_close_is_an_error() {
        let raw = vec![bar("2026-12-02 09:31:00", 9.5, 100.0, 950.0)];
        let result = build_intraday(&Symbol::new("600519", Market::Shanghai), 0.0, raw);
        assert!(matches!(result, Err(SinaError::Decode(_))));
    }

    #[test]
    fn empty_series_is_empty_error() {
        let result = build_intraday(&Symbol::new("600519", Market::Shanghai), 10.0, Vec::new());
        assert!(matches!(result, Err(SinaError::Empty)));
    }
}
