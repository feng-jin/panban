//! Custom-painted intraday and daily-K charts.
//!
//! Everything is drawn with GPUI's low-level canvas API: grid, polylines,
//! moving averages, dashed reference line, hollow/solid candles and volume
//! histogram. Axis labels are regular GPUI text elements laid out around the
//! canvas, which keeps text shaping (including Chinese) in the framework.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::{ActiveTheme as _, Theme};
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_chart::{
    Bar, IntradayData, KlineData, PriceRange, max_intraday_volume, max_volume, moving_averages,
};

use crate::theme;

pub const AXIS_WIDTH: f32 = 56.0;

/// 09:30..11:30 and 13:00..15:00, one slot per minute.
///
/// 240 trading minutes plus one shared slot: the lunch break collapses, so
/// 11:30 and 13:00 are both slot 120 and the axis stays continuous.
pub const SESSION_SLOTS: usize = 241;

/// Hourly marks on the intraday axis, in session slots (09:30 is slot 0).
const SESSION_MARKS: [usize; 5] = [0, 60, 120, 180, 240];

/// Minute slot inside a trading session, so a chart always spans the full day
/// even while prices are still arriving.
pub fn intraday_slot(timestamp_ms: i64) -> usize {
    use chrono::Timelike;
    let Some(local) = panban_core::clock::market_time(timestamp_ms) else {
        return 0;
    };
    let minutes = local.hour() as i64 * 60 + local.minute() as i64;
    let slot = if minutes <= 11 * 60 + 30 {
        minutes - (9 * 60 + 30)
    } else if minutes < 13 * 60 {
        // The lunch break has no samples of its own. A feed that stamps the
        // wall clock while the market is closed still belongs to the 11:30
        // close, not to a slot in the morning.
        120
    } else {
        120 + (minutes - 13 * 60)
    };
    slot.clamp(0, SESSION_SLOTS as i64 - 1) as usize
}

pub const TIME_AXIS_HEIGHT: f32 = 16.0;
pub const VOLUME_FRACTION: f32 = 0.24;
pub const VOLUME_GAP: f32 = 6.0;

/// Chart-local geometry, computed once in `prepaint` and reused while painting.
#[derive(Clone, Copy)]
pub struct ChartLayout {
    pub plot: Bounds<Pixels>,
    pub volume: Bounds<Pixels>,
    pub price: PriceRange,
    pub max_volume: f64,
    pub first_index: usize,
    pub count: usize,
    /// Intraday only: the absolute session slots the plot is showing.
    pub slot_window: Option<(usize, usize)>,
}

impl ChartLayout {
    fn new(
        bounds: Bounds<Pixels>,
        price: PriceRange,
        max_volume: f64,
        first: usize,
        count: usize,
        slot_window: Option<(usize, usize)>,
    ) -> Self {
        let inner_width = (bounds.size.width - px(AXIS_WIDTH)).max(px(10.0));
        let inner_height = (bounds.size.height - px(TIME_AXIS_HEIGHT)).max(px(20.0));
        let volume_height = bounds.size.height * VOLUME_FRACTION;
        let plot_height = (inner_height - volume_height - px(VOLUME_GAP)).max(px(20.0));
        let origin = bounds.origin;
        Self {
            plot: Bounds::new(origin, size(inner_width, plot_height)),
            volume: Bounds::new(
                point(origin.x, origin.y + plot_height + px(VOLUME_GAP)),
                size(inner_width, volume_height),
            ),
            price,
            max_volume,
            first_index: first,
            count: count.max(1),
            slot_window,
        }
    }

    fn price_y(&self, price: f64) -> Pixels {
        let fraction = self.price.fraction(price);
        self.plot.origin.y + (self.plot.size.height * (1.0 - fraction))
    }

    fn volume_y(&self, volume: f64) -> Pixels {
        let ratio = if self.max_volume > 0.0 {
            (volume / self.max_volume).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        self.volume.origin.y + self.volume.size.height * (1.0 - ratio)
    }

    fn bar_x(&self, index: usize) -> Pixels {
        let step = self.plot.size.width / self.count as f32;
        self.plot.origin.x + step * (index as f32 + 0.5)
    }

    fn bar_width(&self) -> Pixels {
        (self.plot.size.width / self.count as f32 * 0.62)
            .max(px(1.0))
            .min(px(9.0))
    }

    /// Maps an absolute index (a session slot for intraday) into the visible
    /// window, so zooming moves the data instead of only rescaling the y axis.
    fn point_x(&self, index: usize) -> Pixels {
        let relative = index.saturating_sub(self.first_index);
        if self.count <= 1 {
            return self.plot.origin.x;
        }
        let step = self.plot.size.width / (self.count as f32 - 1.0);
        self.plot.origin.x + step * relative as f32
    }
}

fn paint_line(
    window: &mut Window,
    from: Point<Pixels>,
    to: Point<Pixels>,
    color: Hsla,
    width: f32,
) {
    let mut builder = PathBuilder::stroke(px(width));
    builder.move_to(from);
    builder.line_to(to);
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

fn paint_quad(window: &mut Window, bounds: Bounds<Pixels>, color: Hsla) {
    if bounds.size.width <= px(0.0) || bounds.size.height <= px(0.0) {
        return;
    }
    window.paint_quad(PaintQuad {
        bounds,
        corner_radii: Corners::default(),
        background: color.into(),
        border_widths: Edges::all(px(0.0)),
        border_color: Hsla::default(),
        border_style: BorderStyle::default(),
    });
}

fn paint_outlined_quad(window: &mut Window, bounds: Bounds<Pixels>, color: Hsla, theme: &Theme) {
    if bounds.size.width < px(2.0) || bounds.size.height < px(2.0) {
        paint_quad(window, bounds, color);
        return;
    }
    window.paint_quad(PaintQuad {
        bounds,
        corner_radii: Corners::default(),
        background: theme.background.into(),
        border_widths: Edges::all(px(1.0)),
        border_color: color,
        border_style: BorderStyle::default(),
    });
}

fn tick_color(price: f64, previous: f64, theme: &Theme) -> Hsla {
    if price > previous {
        theme.chart_bullish
    } else if price < previous {
        theme.chart_bearish
    } else {
        theme.muted_foreground
    }
}

fn paint_grid(window: &mut Window, layout: &ChartLayout, theme: &Theme) {
    for step in 0..=4 {
        let fraction = step as f32 / 4.0;
        let y = layout.plot.origin.y + layout.plot.size.height * fraction;
        paint_line(
            window,
            point(layout.plot.origin.x, y),
            point(layout.plot.origin.x + layout.plot.size.width, y),
            theme.chart_grid,
            1.0,
        );
    }
    match layout.slot_window {
        // Intraday: one line per trading hour, clipped to the visible window so
        // a zoomed chart keeps truthful labels instead of quarter marks that
        // no longer mean anything.
        Some((start, end)) => {
            for slot in SESSION_MARKS {
                if slot < start || slot > end {
                    continue;
                }
                let x = layout.point_x(slot);
                paint_line(
                    window,
                    point(x, layout.plot.origin.y),
                    point(x, layout.volume.origin.y + layout.volume.size.height),
                    theme.chart_grid,
                    1.0,
                );
            }
        }
        // K-line candles have no fixed clock, so keep the quarter marks.
        None => {
            for step in 0..=4 {
                let fraction = step as f32 / 4.0;
                let x = layout.plot.origin.x + layout.plot.size.width * fraction;
                paint_line(
                    window,
                    point(x, layout.plot.origin.y),
                    point(x, layout.volume.origin.y + layout.volume.size.height),
                    theme.chart_grid,
                    1.0,
                );
            }
        }
    }
    paint_line(
        window,
        point(layout.plot.origin.x, layout.volume.origin.y),
        point(
            layout.plot.origin.x + layout.plot.size.width,
            layout.volume.origin.y,
        ),
        theme.chart_grid,
        1.0,
    );
    paint_line(
        window,
        point(
            layout.plot.origin.x,
            layout.volume.origin.y + layout.volume.size.height,
        ),
        point(
            layout.plot.origin.x + layout.plot.size.width,
            layout.volume.origin.y + layout.volume.size.height,
        ),
        theme.chart_grid,
        1.0,
    );
}

fn paint_crosshair(cx: &App, window: &mut Window, layout: &ChartLayout, hover: Point<Pixels>) {
    if hover.x < layout.plot.origin.x
        || hover.x > layout.plot.origin.x + layout.plot.size.width
        || hover.y < layout.plot.origin.y
        || hover.y > layout.plot.origin.y + layout.plot.size.height
    {
        return;
    }
    paint_line(
        window,
        point(hover.x, layout.plot.origin.y),
        point(hover.x, layout.volume.origin.y + layout.volume.size.height),
        theme::crosshair(cx),
        1.0,
    );
    paint_line(
        window,
        point(layout.plot.origin.x, hover.y),
        point(layout.plot.origin.x + layout.plot.size.width, hover.y),
        theme::crosshair(cx),
        1.0,
    );
}

/// Element that paints the intraday price/volume chart.
///
/// `visible` is the slice of `data.points` inside `slots`, the absolute session
/// slot window the user is looking at. Every sample is mapped through that same
/// window, so zoom and pan move the line instead of only rescaling the y axis.
pub fn intraday_chart(
    data: IntradayData,
    visible: Range<usize>,
    slots: (usize, usize),
    price: PriceRange,
    hover: Option<Point<Pixels>>,
    layout_out: Rc<Cell<Bounds<Pixels>>>,
) -> impl IntoElement {
    let max_volume = max_intraday_volume(&data.points);

    let start = visible.start.min(data.points.len());
    let end = visible.end.clamp(start, data.points.len());
    let paint_data = data.clone();
    let span = slots.1.saturating_sub(slots.0) + 1;

    canvas(
        move |bounds, _window, _cx| {
            layout_out.set(bounds);
            ChartLayout::new(bounds, price, max_volume, slots.0, span, Some(slots))
        },
        move |_bounds, layout, window, cx| {
            let theme = cx.theme();
            paint_grid(window, &layout, theme);

            // Volume first so the price line stays crisp on top.
            let bar_width = (layout.plot.size.width / layout.count as f32 * 0.7)
                .max(px(1.0))
                .min(px(6.0));
            for (absolute, sample) in paint_data.points.iter().enumerate().take(end).skip(start) {
                let x = layout.point_x(intraday_slot(sample.timestamp));
                // Tick direction, not "above yesterday's close": otherwise a
                // whole day below the previous close paints green even when a
                // minute ticks up.
                let previous = if absolute == 0 {
                    paint_data.pre_close
                } else {
                    paint_data.points[absolute - 1].price
                };
                let color = tick_color(sample.price, previous, theme);
                paint_quad(
                    window,
                    Bounds::new(
                        point(x - bar_width * 0.5, layout.volume_y(sample.volume)),
                        size(
                            bar_width,
                            layout.volume.origin.y + layout.volume.size.height
                                - layout.volume_y(sample.volume),
                        ),
                    ),
                    fade(color),
                );
            }

            if paint_data.pre_close > 0.0 {
                let y = layout.price_y(paint_data.pre_close);
                let mut builder = PathBuilder::stroke(px(1.0)).dash_array(&[px(3.0), px(3.0)]);
                builder.move_to(point(layout.plot.origin.x, y));
                builder.line_to(point(layout.plot.origin.x + layout.plot.size.width, y));
                if let Ok(path) = builder.build() {
                    window.paint_path(path, theme.muted_foreground);
                }
            }

            let mut price_line = PathBuilder::stroke(px(1.4));
            let mut avg_line = PathBuilder::stroke(px(1.1));
            for (absolute, sample) in paint_data.points.iter().enumerate().take(end).skip(start) {
                let x = layout.point_x(intraday_slot(sample.timestamp));
                let y = layout.price_y(sample.price);
                if absolute == start {
                    price_line.move_to(point(x, y));
                    avg_line.move_to(point(x, layout.price_y(sample.avg_price)));
                } else {
                    price_line.line_to(point(x, y));
                    avg_line.line_to(point(x, layout.price_y(sample.avg_price)));
                }
            }
            if let Ok(path) = price_line.build() {
                window.paint_path(path, theme.foreground);
            }
            if let Ok(path) = avg_line.build() {
                window.paint_path(path, theme::avg_line(cx));
            }

            if let Some(hover) = hover {
                paint_crosshair(cx, window, &layout, hover);
            }
        },
    )
    .size_full()
}

fn paint_moving_average(
    window: &mut Window,
    layout: &ChartLayout,
    values: &[Option<f64>],
    end: usize,
    color: Hsla,
) {
    let mut line = PathBuilder::stroke(px(1.0));
    let mut started = false;
    for (index, value) in values.iter().enumerate().take(end).skip(layout.first_index) {
        let Some(value) = value else {
            continue;
        };
        let position = point(
            layout.bar_x(index - layout.first_index),
            layout.price_y(*value),
        );
        if started {
            line.line_to(position);
        } else {
            line.move_to(position);
            started = true;
        }
    }
    if started && let Ok(path) = line.build() {
        window.paint_path(path, color);
    }
}

/// Element that paints candlesticks, moving averages and their volume histogram.
pub fn kline_chart(
    data: KlineData,
    visible: Range<usize>,
    price: PriceRange,
    hover: Option<Point<Pixels>>,
    layout_out: Rc<Cell<Bounds<Pixels>>>,
) -> impl IntoElement {
    let start = visible.start.min(data.bars.len());
    let end = visible.end.clamp(start, data.bars.len());
    let bars: Vec<Bar> = data.bars[start..end].to_vec();
    let max_volume = max_volume(&bars);
    let count = bars.len();

    let paint_bars = bars;
    let paint_averages = moving_averages(&data.bars);

    canvas(
        move |bounds, _window, _cx| {
            layout_out.set(bounds);
            ChartLayout::new(bounds, price, max_volume, start, count, None)
        },
        move |_bounds, layout, window, cx| {
            let theme = cx.theme();
            paint_grid(window, &layout, theme);

            let body_width = layout.bar_width();
            for (index, bar) in paint_bars.iter().enumerate() {
                let rising = bar.close >= bar.open;
                let color = if rising {
                    theme.chart_bullish
                } else {
                    theme.chart_bearish
                };
                let x = layout.bar_x(index);

                // Wick
                let wick = Bounds::new(
                    point(x - px(0.5), layout.price_y(bar.high)),
                    size(
                        px(1.0),
                        (layout.price_y(bar.low) - layout.price_y(bar.high)).max(px(1.0)),
                    ),
                );
                paint_quad(window, wick, color);

                // A doji still needs one visible pixel row. Rising candles use
                // the classic red outline; falling candles stay green and solid.
                let top = layout.price_y(bar.open.max(bar.close));
                let bottom = layout.price_y(bar.open.min(bar.close));
                let body = Bounds::new(
                    point(x - body_width * 0.5, top),
                    size(body_width, (bottom - top).max(px(1.0))),
                );
                if rising {
                    paint_outlined_quad(window, body, color, theme);
                } else {
                    paint_quad(window, body, color);
                }

                let volume_top = layout.volume_y(bar.volume);
                let volume = Bounds::new(
                    point(x - body_width * 0.5, volume_top),
                    size(
                        body_width,
                        layout.volume.origin.y + layout.volume.size.height - volume_top,
                    ),
                );
                if rising {
                    paint_outlined_quad(window, volume, fade(color), theme);
                } else {
                    paint_quad(window, volume, fade(color));
                }
            }

            for (values, color) in paint_averages.iter().zip(theme::ma_colors(cx)) {
                paint_moving_average(window, &layout, values, end, color);
            }

            if let Some(hover) = hover {
                paint_crosshair(cx, window, &layout, hover);
            }
        },
    )
    .size_full()
}

/// Slightly transparent variant of a token colour for volume bars.
fn fade(color: Hsla) -> Hsla {
    color.alpha(0.8)
}

/// Absolute session slot under a chart-local x position.
pub fn intraday_slot_at(layout: Bounds<Pixels>, slots: (usize, usize), x: Pixels) -> Option<usize> {
    let width = layout.size.width - px(AXIS_WIDTH);
    if x < layout.origin.x || x > layout.origin.x + width {
        return None;
    }
    let ratio = ((x - layout.origin.x) / width).clamp(0.0, 1.0) as f32;
    let span = slots.1.saturating_sub(slots.0) as f32;
    Some(slots.0 + (ratio * span).round() as usize)
}

/// Index of the candle closest to a chart-local x position.
pub fn kline_index_at(
    layout: Bounds<Pixels>,
    count: usize,
    first_index: usize,
    x: Pixels,
) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let width = layout.size.width - px(AXIS_WIDTH);
    if x < layout.origin.x || x > layout.origin.x + width {
        return None;
    }
    let step = width / count as f32;
    let offset = ((x - layout.origin.x) / step).floor() as usize;
    Some((offset + first_index).min(first_index + count - 1))
}

#[cfg(test)]
mod tests {
    use super::{
        AXIS_WIDTH, ChartLayout, SESSION_SLOTS, VOLUME_FRACTION, intraday_slot, intraday_slot_at,
        kline_index_at, tick_color,
    };
    use gpui_kit::{Bounds, point, px, size};
    use panban_chart::PriceRange;

    #[test]
    fn intraday_volume_distinguishes_flat_from_rising() {
        // The tone a tick is painted with comes from the theme's chart roles.
        let theme = gpui_kit::component::Theme::default();
        assert_eq!(tick_color(10.1, 10.0, &theme), theme.chart_bullish);
        assert_eq!(tick_color(9.9, 10.0, &theme), theme.chart_bearish);
        assert_eq!(tick_color(10.0, 10.0, &theme), theme.muted_foreground);
    }

    #[test]
    fn layout_keeps_volume_below_price_panel() {
        let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(300.0), px(220.0)));
        let layout = ChartLayout::new(bounds, PriceRange::new(10.0, 12.0), 100.0, 0, 100, None);
        assert!(layout.volume.origin.y > layout.plot.origin.y + layout.plot.size.height);
        assert!(layout.plot.size.height > px(20.0));
        assert!((f32::from(layout.volume.size.height) - 220.0 * VOLUME_FRACTION).abs() < 0.01);

        let compact = ChartLayout::new(
            Bounds::new(point(px(0.0), px(0.0)), size(px(300.0), px(80.0))),
            PriceRange::new(10.0, 12.0),
            100.0,
            0,
            100,
            None,
        );
        assert!(
            compact.volume.origin.y + compact.volume.size.height
                <= px(80.0 - super::TIME_AXIS_HEIGHT) + px(0.01)
        );
    }

    #[test]
    fn price_mapping_is_inverted_and_bounded() {
        let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(300.0), px(220.0)));
        let layout = ChartLayout::new(bounds, PriceRange::new(10.0, 12.0), 100.0, 0, 10, None);
        assert!(layout.price_y(12.0) < layout.price_y(10.0));
        assert!(layout.price_y(10.0) <= layout.plot.origin.y + layout.plot.size.height + px(0.1));
    }

    #[test]
    fn hover_maps_to_a_session_slot_inside_the_window() {
        let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(300.0), px(220.0)));
        let full = (0, SESSION_SLOTS - 1);
        assert_eq!(intraday_slot_at(bounds, full, px(0.0)), Some(0));
        assert_eq!(intraday_slot_at(bounds, full, px(300.0)), None);
        let mid = px(300.0 - AXIS_WIDTH) * 0.5;
        assert_eq!(intraday_slot_at(bounds, full, mid), Some(120));

        // A zoomed window maps its own bounds, not the whole session.
        let zoomed = (100, 160);
        assert_eq!(intraday_slot_at(bounds, zoomed, px(0.0)), Some(100));
        assert_eq!(intraday_slot_at(bounds, zoomed, mid), Some(130));
        assert_eq!(kline_index_at(bounds, 10, 4, px(1.0)), Some(4));
        assert!(kline_index_at(bounds, 0, 0, px(1.0)).is_none());
    }

    #[test]
    fn zoomed_slot_window_fills_the_plot_instead_of_the_whole_session() {
        let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(300.0), px(220.0)));
        let layout = ChartLayout::new(
            bounds,
            PriceRange::new(10.0, 12.0),
            100.0,
            100,
            61,
            Some((100, 160)),
        );
        let left = f32::from(layout.point_x(100));
        let right = f32::from(layout.point_x(160));
        let origin = f32::from(layout.plot.origin.x);
        let width = f32::from(layout.plot.size.width);
        assert!((left - origin).abs() < 0.01);
        assert!(
            (right - (origin + width)).abs() < 0.01,
            "the last visible slot lands on the right edge, got {right} vs {}",
            origin + width
        );
        assert!((f32::from(layout.point_x(130)) - (origin + width * 0.5)).abs() < 0.01);
        // Slots outside the window clamp instead of drawing off-canvas.
        assert!((f32::from(layout.point_x(0)) - origin).abs() < 0.01);
    }

    /// A timestamp at hour:minute on a normal trading day, Asia/Shanghai.
    fn at(hour: u32, minute: u32) -> i64 {
        use chrono::TimeZone;
        panban_core::clock::market_offset()
            .with_ymd_and_hms(2026, 12, 3, hour, minute, 0)
            .single()
            .expect("local time")
            .timestamp_millis()
    }

    #[test]
    fn session_slots_cover_both_halves() {
        assert_eq!(intraday_slot(0), 0);
        assert_eq!(SESSION_SLOTS, 241);
    }

    #[test]
    fn the_lunch_break_collapses_to_one_slot() {
        assert_eq!(intraday_slot(at(9, 30)), 0, "the open is slot 0");
        assert_eq!(intraday_slot(at(11, 30)), 120, "the morning closes at 120");
        assert_eq!(
            intraday_slot(at(13, 0)),
            120,
            "13:00 shares the 11:30 slot, which is why there are 241 and not 240"
        );
        assert_eq!(intraday_slot(at(13, 1)), 121);
        assert_eq!(intraday_slot(at(15, 0)), 240);
    }

    #[test]
    fn a_timestamp_outside_the_session_clamps_into_it() {
        assert_eq!(intraday_slot(at(8, 0)), 0, "before the open");
        assert_eq!(intraday_slot(at(12, 0)), 120, "inside the lunch break");
        assert_eq!(
            intraday_slot(at(20, 0)),
            SESSION_SLOTS - 1,
            "after the close"
        );
    }
}
