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
    let worker = client.clone();
    let wanted = symbol.clone();
    client
        .spawn(async move {
            // Snapshot gives both the previous close and the display name; one
            // extra request is cheaper than a second K-line call.
            let snapshot = quote::quotes(&worker, std::slice::from_ref(&wanted))
                .await
                .ok()
                .and_then(|quotes| quotes.into_iter().next());
            let pre_close = snapshot
                .as_ref()
                .map(|quote| quote.prev_close)
                .unwrap_or(0.0);

            let raw = fetch_bars(&worker, &wanted, 1, 250).await?;
            build_intraday(&wanted, pre_close, raw)
        })
        .await
}

fn build_intraday(
    symbol: &Symbol,
    pre_close: f64,
    raw: Vec<crate::kline::RawBar>,
) -> Result<IntradayData, SinaError> {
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
        let Some(timestamp) = parse_day(&bar.day) else {
            continue;
        };
        cumulative_shares += bar.volume_shares.max(0.0);
        cumulative_amount += bar.amount.unwrap_or(0.0).max(0.0);
        let avg_price = if cumulative_shares > 0.0 {
            cumulative_amount / cumulative_shares
        } else {
            bar.close
        };
        points.push(IntradayPoint {
            timestamp,
            price: bar.close,
            avg_price,
            volume: (bar.volume_shares / 100.0).max(0.0),
            amount: bar.amount.unwrap_or(0.0).max(0.0),
        });
    }

    if points.is_empty() {
        return Err(SinaError::Empty);
    }

    let pre_close = if pre_close > 0.0 {
        pre_close
    } else {
        points[0].price
    };
    Ok(IntradayData {
        symbol: symbol.clone(),
        pre_close,
        points,
    }
    .sanitize())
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
    fn pre_close_falls_back_to_first_price() {
        let raw = vec![bar("2026-12-02 09:31:00", 9.5, 100.0, 950.0)];
        let data = build_intraday(&Symbol::new("600519", Market::Shanghai), 0.0, raw).unwrap();
        assert!((data.pre_close - 9.5).abs() < 1e-9);
    }

    #[test]
    fn empty_series_is_empty_error() {
        let result = build_intraday(&Symbol::new("600519", Market::Shanghai), 0.0, Vec::new());
        assert!(matches!(result, Err(SinaError::Empty)));
    }
}
