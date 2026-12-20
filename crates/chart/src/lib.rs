//! Chart data models shared by the data layer and the GPUI chart widgets.
//!
//! Timestamps are Unix epoch **milliseconds**, prices are yuan, volume is in
//! lots (手, 1 lot = 100 shares) and amount is yuan — matching what Eastmoney
//! returns after scaling. Validation and normalisation live here: invalid values
//! are errors, timestamps are sorted, and duplicate samples keep the latest.

use panban_watchlist::Symbol;
use serde::{Deserialize, Serialize};

/// Should a K-line request return raw, forward-adjusted or back-adjusted
/// prices? V1 defaults to forward adjustment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Adjustment {
    None,
    #[default]
    Forward,
    Backward,
}

impl Adjustment {
    /// Eastmoney `fqt` parameter value.
    pub fn eastmoney_fqt(self) -> u8 {
        match self {
            Adjustment::None => 0,
            Adjustment::Forward => 1,
            Adjustment::Backward => 2,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Adjustment::None => "不复权",
            Adjustment::Forward => "前复权",
            Adjustment::Backward => "后复权",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Bar {
    pub timestamp: i64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    /// Lots.
    pub volume: f64,
    /// Yuan.
    pub amount: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct IntradayPoint {
    pub timestamp: i64,
    pub price: f64,
    pub avg_price: f64,
    /// Lots traded in this minute.
    pub volume: f64,
    /// Yuan traded in this minute.
    pub amount: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IntradayData {
    pub symbol: Symbol,
    /// Yesterday's close, the reference line of the chart.
    pub pre_close: f64,
    pub points: Vec<IntradayPoint>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KlineData {
    pub symbol: Symbol,
    pub adjustment: Adjustment,
    pub bars: Vec<Bar>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ChartError {
    #[error("分时数据无效：{0}")]
    Intraday(&'static str),
    #[error("日K数据无效：{0}")]
    Kline(&'static str),
}

/// Sorts a series by timestamp and keeps the **last** sample of every
/// timestamp.
///
/// A provider repeats the newest bar/point while the session is open, so the
/// later copy carries the fresher close. `Vec::dedup_by_key` keeps the *first*
/// of a run, which would pin the chart to the stale sample.
fn sort_and_keep_latest<T>(items: &mut Vec<T>, timestamp: impl Fn(&T) -> i64) {
    items.sort_by_key(&timestamp);
    let mut deduped: Vec<T> = Vec::with_capacity(items.len());
    for item in items.drain(..) {
        match deduped.last_mut() {
            Some(last) if timestamp(last) == timestamp(&item) => *last = item,
            _ => deduped.push(item),
        }
    }
    *items = deduped;
}

impl IntradayData {
    pub fn normalize(mut self) -> Result<Self, ChartError> {
        if !self.pre_close.is_finite() || self.pre_close <= 0.0 {
            return Err(ChartError::Intraday("missing previous close"));
        }
        if self.points.iter().any(|point| {
            point.timestamp <= 0
                || !point.price.is_finite()
                || point.price <= 0.0
                || !point.avg_price.is_finite()
                || point.avg_price <= 0.0
                || !point.volume.is_finite()
                || point.volume < 0.0
                || !point.amount.is_finite()
                || point.amount < 0.0
        }) {
            return Err(ChartError::Intraday("invalid point"));
        }
        sort_and_keep_latest(&mut self.points, |point| point.timestamp);
        Ok(self)
    }

    pub fn last(&self) -> Option<&IntradayPoint> {
        self.points.last()
    }

    /// Percentage change of the latest point versus yesterday's close.
    pub fn change_pct(&self) -> Option<f64> {
        let last = self.last()?;
        if self.pre_close <= 0.0 {
            return None;
        }
        Some((last.price - self.pre_close) / self.pre_close * 100.0)
    }
}

impl KlineData {
    pub fn normalize(mut self) -> Result<Self, ChartError> {
        if self.bars.iter().any(|bar| {
            bar.timestamp <= 0
                || !bar.open.is_finite()
                || !bar.high.is_finite()
                || !bar.low.is_finite()
                || !bar.close.is_finite()
                || bar.open <= 0.0
                || bar.high <= 0.0
                || bar.low <= 0.0
                || bar.close <= 0.0
                || bar.high < bar.open.max(bar.close).max(bar.low)
                || bar.low > bar.open.min(bar.close)
                || !bar.volume.is_finite()
                || bar.volume < 0.0
                || !bar.amount.is_finite()
                || bar.amount < 0.0
        }) {
            return Err(ChartError::Kline("invalid bar"));
        }
        sort_and_keep_latest(&mut self.bars, |bar| bar.timestamp);
        Ok(self)
    }

    pub fn keep_latest(mut self, limit: usize) -> Self {
        let excess = self.bars.len().saturating_sub(limit.max(1));
        self.bars.drain(..excess);
        self
    }

    pub fn last(&self) -> Option<&Bar> {
        self.bars.last()
    }

    /// Folds the provider's own in-progress session bar into the series.
    ///
    /// Not every daily endpoint publishes the current session — Sina's only
    /// shows up after the close — while the same provider already knows today's
    /// open/high/low/last/volume from its real-time feed. The provider turns
    /// that snapshot into a bar and hands it here.
    ///
    /// The bar is appended **only when the series has no bar for that trading
    /// day**. A bar the provider did publish always wins, so a later refresh
    /// that carries the official close replaces the synthesized bar instead of
    /// leaving two candles on the same date.
    pub fn with_session_bar(mut self, session: Option<Bar>) -> Result<Self, ChartError> {
        if let Some(bar) = session
            && !self.bars.iter().any(|held| held.timestamp == bar.timestamp)
        {
            self.bars.push(bar);
        }
        self.normalize()
    }
}

/// A price axis range with a little breathing room.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PriceRange {
    pub min: f64,
    pub max: f64,
}

impl PriceRange {
    pub fn new(min: f64, max: f64) -> Self {
        if !min.is_finite() || !max.is_finite() || min <= 0.0 || max <= 0.0 {
            return Self { min: 0.0, max: 1.0 };
        }
        let (min, max) = if min <= max { (min, max) } else { (max, min) };
        // A flat series would divide by zero in the chart mapping.
        if (max - min) < 1e-6 {
            Self {
                min: min * 0.995,
                max: max * 1.005,
            }
        } else {
            Self { min, max }
        }
    }

    pub fn from_bars(bars: &[Bar]) -> Self {
        let mut min = f64::INFINITY;
        let mut max = f64::NEG_INFINITY;
        for bar in bars {
            min = min.min(bar.low);
            max = max.max(bar.high);
        }
        Self::new(min, max)
    }

    pub fn from_intraday(data: &IntradayData) -> Self {
        Self::from_intraday_points(data.pre_close, &data.points)
    }

    /// Same as [`Self::from_intraday`] for the visible slice of a zoomed chart,
    /// so the y axis follows the window instead of the whole session.
    pub fn from_intraday_points(pre_close: f64, points: &[IntradayPoint]) -> Self {
        let mut min = f64::INFINITY;
        let mut max = f64::NEG_INFINITY;
        for point in points {
            min = min.min(point.price).min(point.avg_price);
            max = max.max(point.price).max(point.avg_price);
        }
        // The reference line must stay on screen even when the stock moved
        // mostly one way.
        if pre_close > 0.0 {
            min = min.min(pre_close);
            max = max.max(pre_close);
        }
        if !min.is_finite() || !max.is_finite() {
            // An empty window has no prices to bound; keep the axis sane.
            return if pre_close > 0.0 {
                Self::new(pre_close * 0.995, pre_close * 1.005)
            } else {
                Self::new(0.0, 1.0)
            };
        }
        let range = Self::new(min, max);
        if pre_close > 0.0 {
            let distance = (pre_close - range.min)
                .max(range.max - pre_close)
                .max(pre_close * 0.002);
            Self::new(pre_close - distance, pre_close + distance)
        } else {
            range
        }
    }

    pub fn span(&self) -> f64 {
        (self.max - self.min).max(1e-9)
    }

    /// 0.0 at `max`, 1.0 at `min` in chart terms (price up = smaller fraction
    /// from the bottom is the caller's job; this returns the vertical position).
    pub fn fraction(&self, price: f64) -> f32 {
        ((price - self.min) / self.span()).clamp(0.0, 1.0) as f32
    }

    pub fn padded(&self, fraction: f64) -> Self {
        let pad = self.span() * fraction;
        Self::new(self.min - pad, self.max + pad)
    }
}

pub const MA_PERIODS: [usize; 4] = [5, 10, 20, 60];

/// Simple moving averages of closing prices. Entries before a period's warm-up
/// are `None`; calculations use the full series so panning cannot reset them.
pub fn moving_averages(bars: &[Bar]) -> [Vec<Option<f64>>; 4] {
    MA_PERIODS.map(|period| {
        let mut sum = 0.0;
        bars.iter()
            .enumerate()
            .map(|(index, bar)| {
                sum += bar.close;
                if index >= period {
                    sum -= bars[index - period].close;
                }
                (index + 1 >= period).then(|| sum / period as f64)
            })
            .collect()
    })
}

/// Largest per-bar volume, used to scale the volume histogram.
pub fn max_volume(bars: &[Bar]) -> f64 {
    bars.iter().map(|bar| bar.volume).fold(0.0, f64::max)
}

pub fn max_intraday_volume(points: &[IntradayPoint]) -> f64 {
    points.iter().map(|point| point.volume).fold(0.0, f64::max)
}

#[cfg(test)]
mod tests {
    use super::*;
    use panban_watchlist::Market;

    fn bar(ts: i64, open: f64, high: f64, low: f64, close: f64) -> Bar {
        Bar {
            timestamp: ts,
            open,
            high,
            low,
            close,
            volume: 100.0,
            amount: 10_000.0,
        }
    }

    fn point(ts: i64, price: f64, avg: f64) -> IntradayPoint {
        IntradayPoint {
            timestamp: ts,
            price,
            avg_price: avg,
            volume: 10.0,
            amount: 1000.0,
        }
    }

    fn symbol() -> Symbol {
        Symbol::new("600519", Market::Shanghai)
    }

    #[test]
    fn kline_sorts_and_deduplicates_without_repairing_values() {
        let data = KlineData {
            symbol: symbol(),
            adjustment: Adjustment::Forward,
            bars: vec![
                bar(300, 10.0, 12.0, 9.5, 11.5),
                bar(100, 10.0, 11.0, 9.0, 10.0),
                bar(300, 10.0, 12.5, 9.5, 11.8),
            ],
        }
        .normalize()
        .unwrap();

        assert_eq!(
            data.bars
                .iter()
                .map(|bar| bar.timestamp)
                .collect::<Vec<_>>(),
            [100, 300]
        );
        assert_eq!(data.bars[1].close, 11.8);
        assert_eq!(data.bars[1].high, 12.5);
    }

    #[test]
    fn kline_rejects_invalid_bars() {
        for invalid in [
            bar(300, 10.0, 9.0, 11.0, 10.5),
            bar(200, f64::NAN, 11.0, 9.0, 10.0),
        ] {
            let result = KlineData {
                symbol: symbol(),
                adjustment: Adjustment::Forward,
                bars: vec![invalid],
            }
            .normalize();
            assert!(result.is_err());
        }
    }

    #[test]
    fn a_session_bar_fills_a_missing_day_and_never_overwrites_an_official_one() {
        let series = || KlineData {
            symbol: symbol(),
            adjustment: Adjustment::None,
            bars: vec![bar(100, 10.0, 11.0, 9.0, 10.5)],
        };
        // Built from the provider's own snapshot: open/high/low/last/volume.
        let session = bar(200, 10.5, 12.0, 10.0, 11.8);

        let filled = series().with_session_bar(Some(session)).unwrap();
        assert_eq!(filled.bars.len(), 2);
        assert_eq!(filled.bars[1].timestamp, 200);
        assert_eq!(filled.bars[1].close, 11.8);

        // The day the vendor already published keeps the vendor's numbers.
        let official = bar(200, 10.5, 12.2, 10.0, 12.1);
        let kept = KlineData {
            bars: vec![bar(100, 10.0, 11.0, 9.0, 10.5), official],
            ..series()
        }
        .with_session_bar(Some(session))
        .unwrap();
        assert_eq!(kept.bars.len(), 2, "one candle per trading day");
        assert_eq!(kept.bars[1].close, 12.1, "the official close wins");

        // A suspended or pre-open snapshot has no bar to contribute.
        assert_eq!(series().with_session_bar(None).unwrap().bars.len(), 1);
    }

    #[test]
    fn intraday_validates_empty_and_invalid_points() {
        let empty = IntradayData {
            symbol: symbol(),
            pre_close: 10.0,
            points: Vec::new(),
        }
        .normalize()
        .unwrap();
        assert!(empty.points.is_empty());
        assert_eq!(empty.change_pct(), None);

        for data in [
            IntradayData {
                symbol: symbol(),
                pre_close: 0.0,
                points: vec![point(1, 10.0, 10.0)],
            },
            IntradayData {
                symbol: symbol(),
                pre_close: 10.0,
                points: vec![point(1, 11.0, 0.0)],
            },
            IntradayData {
                symbol: symbol(),
                pre_close: 10.0,
                points: vec![point(1, -1.0, 9.0)],
            },
        ] {
            assert!(data.normalize().is_err());
        }
    }

    #[test]
    fn duplicate_points_keep_the_later_sample() {
        let data = IntradayData {
            symbol: symbol(),
            pre_close: 10.0,
            points: vec![
                point(1, 10.0, 10.0),
                point(2, 10.4, 10.2),
                point(2, 10.9, 10.5),
            ],
        }
        .normalize()
        .unwrap();
        assert_eq!(data.points.len(), 2);
        assert_eq!(data.points[1].timestamp, 2);
        assert_eq!(data.points[1].price, 10.9);
        assert_eq!(data.points[1].avg_price, 10.5);
    }

    #[test]
    fn price_range_includes_pre_close_and_never_collapses() {
        let data = IntradayData {
            symbol: symbol(),
            pre_close: 12.0,
            points: vec![point(1, 10.0, 10.0), point(2, 10.5, 10.2)],
        };
        let range = PriceRange::from_intraday(&data);
        assert!(range.min <= 10.0);
        assert!(range.max >= 12.0);
        assert!(range.span() > 0.0);

        let flat = PriceRange::from_intraday(&IntradayData {
            symbol: symbol(),
            pre_close: 10.0,
            points: vec![point(1, 10.0, 10.0)],
        });
        assert!(flat.span() > 0.0, "flat series must still map to pixels");
        assert!((flat.fraction(10.0) - 0.5).abs() < 1e-6);

        let one_sided = PriceRange::from_intraday(&IntradayData {
            symbol: symbol(),
            pre_close: 10.0,
            points: vec![point(1, 10.2, 10.1), point(2, 10.4, 10.2)],
        });
        assert!((one_sided.fraction(10.0) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn moving_averages_use_closes_and_keep_their_warm_up_empty() {
        let bars: Vec<Bar> = (1..=60)
            .map(|value| {
                bar(
                    value,
                    value as f64,
                    value as f64,
                    value as f64,
                    value as f64,
                )
            })
            .collect();
        let averages = moving_averages(&bars);
        assert_eq!(averages[0][3], None);
        assert_eq!(averages[0][4], Some(3.0));
        assert_eq!(averages[1][9], Some(5.5));
        assert_eq!(averages[2][19], Some(10.5));
        assert_eq!(averages[3][58], None);
        assert_eq!(averages[3][59], Some(30.5));
    }

    #[test]
    fn moving_averages_retain_history_before_a_visible_window() {
        let bars: Vec<Bar> = (1..=12)
            .map(|value| {
                bar(
                    value,
                    value as f64,
                    value as f64,
                    value as f64,
                    value as f64,
                )
            })
            .collect();
        let averages = moving_averages(&bars);
        assert_eq!(averages[0][9], Some(8.0));
        assert_eq!(averages[1][9], Some(5.5));
    }

    #[test]
    fn adjustments_map_to_eastmoney_parameters() {
        assert_eq!(Adjustment::None.eastmoney_fqt(), 0);
        assert_eq!(Adjustment::Forward.eastmoney_fqt(), 1);
        assert_eq!(Adjustment::Backward.eastmoney_fqt(), 2);
    }

    #[test]
    fn volume_helpers_tolerate_empty_series() {
        assert_eq!(max_volume(&[]), 0.0);
        assert_eq!(max_intraday_volume(&[]), 0.0);
        assert_eq!(
            max_volume(&[bar(1, 1.0, 2.0, 1.0, 2.0), bar(2, 2.0, 3.0, 2.0, 3.0)]),
            100.0
        );
    }
}

/// Visible slice of a series for pan/zoom charts.
///
/// Kept in the data crate because it is pure index math with hard bounds; the
/// view only turns pointer gestures into `zoom`/`pan` calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Viewport {
    pub start: usize,
    pub end: usize,
}

impl Viewport {
    pub fn full(total: usize) -> Self {
        Self {
            start: 0,
            end: total,
        }
    }

    pub fn len(&self) -> usize {
        self.end.saturating_sub(self.start)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn is_full(&self, total: usize) -> bool {
        self.start == 0 && self.end >= total
    }

    pub fn clamp(&mut self, total: usize) {
        self.start = self.start.min(total);
        self.end = self.end.clamp(self.start, total);
        if self.len() < 2 && total >= 2 {
            // Never collapse to a single point; keep the window usable.
            if self.start + 2 <= total {
                self.end = self.start + 2;
            } else {
                self.start = total - 2;
                self.end = total;
            }
        }
    }

    /// Zooms by a wheel delta: positive delta = zoom in.
    ///
    /// `anchor_ratio` (0..1) keeps the sample under the pointer in place.
    pub fn zoom(&mut self, delta: f32, anchor_ratio: f32, total: usize, min_len: usize) {
        if total <= 2 {
            *self = Self::full(total);
            return;
        }
        let current = self.len().max(2);
        let factor = (-delta * 0.0015).exp();
        let target = ((current as f32 * factor).round() as usize).clamp(min_len.min(total), total);
        if target == current {
            return;
        }
        let ratio = anchor_ratio.clamp(0.0, 1.0) as f64;
        // Keep the sample under the pointer at the same relative position.
        let anchor = self.start as f64 + (current as f64 - 1.0) * ratio;
        let start = (anchor - ratio * (target as f64 - 1.0)).round() as i64;
        let start = start.clamp(0, total.saturating_sub(target) as i64) as usize;
        self.start = start;
        self.end = start + target;
        self.clamp(total);
    }

    /// Moves the window by `samples` (negative = towards older data).
    pub fn pan(&mut self, samples: i32, total: usize) {
        if total == 0 {
            return;
        }
        let len = self.len().max(1);
        let max_start = total.saturating_sub(len);
        let next = (self.start as i64 + i64::from(samples)).clamp(0, max_start as i64) as usize;
        self.start = next;
        self.end = (next + len).min(total);
    }
}

#[cfg(test)]
mod viewport_tests {
    use super::Viewport;

    #[test]
    fn full_then_clamped_window() {
        let mut view = Viewport::full(100);
        assert!(view.is_full(100));
        view.clamp(100);
        assert_eq!(view, Viewport { start: 0, end: 100 });
    }

    #[test]
    fn zoom_keeps_anchor_roughly_fixed() {
        let mut view = Viewport::full(100);
        view.zoom(500.0, 0.5, 100, 10);
        assert!(view.len() < 100);
        let anchor_before = 50.0;
        let anchor_after =
            view.start as f64 + (view.len() as f64 - 1.0) * ((anchor_before - 0.0) / 99.0);
        assert!(
            (anchor_after - anchor_before).abs() < 2.0,
            "{anchor_after} vs {anchor_before}"
        );
        assert!(view.start < view.end);
        assert!(view.end <= 100);
    }

    #[test]
    fn zoom_out_returns_to_full_and_is_bounded() {
        let mut view = Viewport { start: 40, end: 60 };
        view.zoom(-10_000.0, 0.5, 100, 10);
        assert_eq!(view, Viewport { start: 0, end: 100 });
        view.zoom(-10_000.0, 0.5, 100, 10);
        assert_eq!(view, Viewport { start: 0, end: 100 });
    }

    #[test]
    fn pan_stops_at_edges() {
        let mut view = Viewport { start: 10, end: 30 };
        view.pan(-100, 100);
        assert_eq!(view.start, 0);
        view.pan(1000, 100);
        assert_eq!(view.end, 100);
        assert_eq!(view.len(), 20);
    }

    #[test]
    fn tiny_total_series_stays_valid() {
        let mut view = Viewport::full(1);
        view.zoom(500.0, 0.5, 1, 10);
        assert_eq!(view, Viewport { start: 0, end: 1 });
        let mut empty = Viewport::full(0);
        empty.pan(5, 0);
        assert_eq!(empty, Viewport { start: 0, end: 0 });
    }
}
