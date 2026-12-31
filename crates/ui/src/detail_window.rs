//! Individual stock window: intraday and daily-K charts with a crosshair.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::base::ElementExt as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::IconName;
use gpui_kit::component::Sizable;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_chart::{MA_PERIODS, PriceRange, Viewport, moving_averages};
use panban_watchlist::Board;

use crate::charts;
use crate::format;
use crate::theme;
use panban_state::PanelKind;
use panban_state::{DetailTab, Frame, PanBanApp};

const WIDTH: f32 = 400.0;
const HEIGHT: f32 = 300.0;
const MIN_WIDTH: f32 = 300.0;
const MIN_HEIGHT: f32 = 260.0;
const DEFAULT_KLINE_BARS: usize = 60;
const INTRADAY_READOUT_INSET: f32 = 20.0;
const KLINE_READOUT_INSET: f32 = 34.0;
/// Compact K-lines show a two-line MA legend and a compact OHLC row on hover.
const KLINE_COMPACT_READOUT_INSET: f32 = 48.0;
const READOUT_SIZE: f32 = 10.5;
const READOUT_LINE_HEIGHT: f32 = 14.0;
const VOLUME_VALUE_WIDTH: f32 = 64.0;
const TIME_BADGE_WIDTH: f32 = 76.0;
const COMPACT_PLOT_WIDTH: f32 = 280.0;
const AXIS_BADGE_HEIGHT: f32 = 16.0;

fn badge_left(center_x: f32, plot_width: f32, width: f32) -> f32 {
    (center_x - width * 0.5).clamp(0.0, (plot_width - width).max(0.0))
}

fn intervals_overlap(a: (f32, f32), b: (f32, f32)) -> bool {
    a.0 < b.1 && a.1 > b.0
}

struct ChartMetricStyle {
    font_size: f32,
    line_height: f32,
    gap: f32,
}

const STANDARD_METRIC: ChartMetricStyle = ChartMetricStyle {
    font_size: READOUT_SIZE,
    line_height: READOUT_LINE_HEIGHT,
    gap: 4.0,
};
const COMPACT_METRIC: ChartMetricStyle = ChartMetricStyle {
    font_size: 10.0,
    line_height: 12.0,
    gap: 2.0,
};

fn chart_metric(
    id: &'static str,
    label: &'static str,
    value: String,
    value_color: Hsla,
    cx: &App,
) -> AnyElement {
    chart_metric_with_style(id, label, value, value_color, STANDARD_METRIC, cx)
}

fn chart_metric_with_style(
    id: &'static str,
    label: &'static str,
    value: String,
    value_color: Hsla,
    style: ChartMetricStyle,
    cx: &App,
) -> AnyElement {
    div()
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(style.gap))
        .whitespace_nowrap()
        .child(
            theme::caption(cx.theme().muted_foreground, label)
                .id(format!("chart-readout-{id}-label"))
                .text_size(px(style.font_size))
                .line_height(px(style.line_height)),
        )
        .child(
            theme::digits(value, value_color)
                .id(format!("chart-readout-{id}-value"))
                .text_size(px(style.font_size))
                .line_height(px(style.line_height))
                .whitespace_nowrap(),
        )
        .into_any_element()
}

fn readout_row(id: &'static str, metrics: Vec<AnyElement>, cx: &App) -> AnyElement {
    readout_row_with_gap(id, metrics, 6.0, true, cx)
}

fn readout_row_with_gap(
    id: &'static str,
    metrics: Vec<AnyElement>,
    gap: f32,
    wrap: bool,
    cx: &App,
) -> AnyElement {
    div()
        .id(id)
        .w_full()
        .flex()
        .when(wrap, |this| this.flex_wrap())
        .items_center()
        .gap(px(gap))
        .px_1()
        .overflow_hidden()
        .rounded(px(3.))
        .bg(cx.theme().background.opacity(0.92))
        .children(metrics)
        .into_any_element()
}

fn volume_readout(volume: String, amount: String, cx: &App) -> AnyElement {
    let label = |id: &'static str, text| {
        theme::caption(cx.theme().muted_foreground, text)
            .id(id)
            .text_size(px(READOUT_SIZE))
            .line_height(px(READOUT_LINE_HEIGHT))
    };
    let value = |id: &'static str, text| {
        theme::digits(text, cx.theme().muted_foreground)
            .id(id)
            .text_size(px(READOUT_SIZE))
            .line_height(px(READOUT_LINE_HEIGHT))
            .whitespace_nowrap()
    };
    readout_row(
        "chart-volume-readout",
        vec![
            label("chart-volume-label", "VOL").into_any_element(),
            div()
                .w(px(VOLUME_VALUE_WIDTH))
                .flex_shrink_0()
                .child(value("chart-volume-value", volume))
                .into_any_element(),
            label("chart-amount-label", "额").into_any_element(),
            value("chart-amount-value", amount).into_any_element(),
        ],
        cx,
    )
}

pub struct DetailWindow {
    app: Entity<PanBanApp>,
    hover: Option<Point<Pixels>>,
    chart_bounds: Rc<Cell<Bounds<Pixels>>>,
    kline_view: Viewport,
    /// Intraday zoom/pan is measured in session slots (0..SESSION_SLOTS), not
    /// point indices: points are sparse, slots are the real x axis.
    intraday_view: Viewport,
    /// Symbol the two viewports belong to, so switching stocks resets them.
    symbol_seen: Option<panban_watchlist::Symbol>,
    dragging: bool,
    drag_anchor: f32,
    chart_focus: FocusHandle,
    _observe: Subscription,
    _observe_bounds: Subscription,
    _keys: Subscription,
}

/// `09:31` style label for an absolute session slot (09:30 is slot 0).
fn slot_clock(slot: usize) -> String {
    let minutes = if slot <= 120 {
        9 * 60 + 30 + slot as i64
    } else {
        13 * 60 + (slot as i64 - 120)
    };
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

fn default_kline_viewport(total: usize) -> Viewport {
    Viewport {
        start: total.saturating_sub(DEFAULT_KLINE_BARS),
        end: total,
    }
}

fn latest_viewport(current: Viewport, total: usize, latest: usize, default_len: usize) -> Viewport {
    if total == 0 {
        return Viewport::full(0);
    }
    let minimum = 20.min(total);
    let len = if current.is_empty() {
        default_len.min(total)
    } else {
        current.len().clamp(minimum, total)
    };
    let end = latest.min(total).clamp(len, total);
    Viewport {
        start: end - len,
        end,
    }
}

impl DetailWindow {
    fn new(app: Entity<PanBanApp>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // `open_detail` no longer fetches while no detail window exists, so a
        // freshly created window is what turns the selection into a load.
        app.update(cx, |app, cx| app.ensure_detail_loaded(cx));
        // Window-scoped keyboard behavior: Escape closes, 0 resets, and +/-
        // zoom without depending on a particular chart element having focus.
        let detail_id = window.window_handle().window_id();
        let detail_view = cx.weak_entity();
        let close_app = app.clone();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle().window_id() != detail_id {
                return;
            }
            let key = event.keystroke.key.as_str();
            let close_shortcut = key == "w" && event.keystroke.modifiers.secondary(cx);
            if key == "escape" || close_shortcut {
                crate::window_shell::close_later_and_refocus(window, close_app.clone(), cx);
                cx.stop_propagation();
                return;
            }
            let delta = match key {
                "+" | "=" => Some(120.0),
                "-" | "_" => Some(-120.0),
                _ => None,
            };
            if let Some(delta) = delta {
                let _ = detail_view.update(cx, |this, cx| this.zoom_by(delta, cx));
                cx.stop_propagation();
            } else if key == "0" {
                let _ = detail_view.update(cx, |this, cx| this.reset_chart(cx));
                cx.stop_propagation();
            }
        });

        // Persist chart size, while a live chart stays put across symbol changes.
        let bounds_app = app.clone();
        let observe_bounds = cx.observe_window_bounds(window, move |_this, window, cx| {
            let frame = Frame::from_bounds(window.bounds());
            bounds_app.update(cx, |app, cx| app.record_detail_frame(frame, cx));
        });
        let observe = cx.observe(&app, |this, app, cx| {
            let state = app.read(cx);
            let symbol = state.detail.symbol.clone();
            if symbol != this.symbol_seen {
                this.symbol_seen = symbol;
                // A new stock starts at the full session / default daily-K window.
                this.intraday_view = Viewport::full(charts::SESSION_SLOTS);
                this.kline_view = Viewport::full(0);
                this.hover = None;
            }
            this.sync_views(state);
            cx.notify();
        });
        let symbol_seen = app.read(cx).detail.symbol.clone();
        let chart_focus = cx.focus_handle();
        let mut view = Self {
            app,
            hover: None,
            chart_bounds: Rc::new(Cell::new(Bounds::default())),
            kline_view: Viewport::full(0),
            intraday_view: Viewport::full(charts::SESSION_SLOTS),
            symbol_seen,
            dragging: false,
            drag_anchor: 0.0,
            chart_focus,
            _observe: observe,
            _observe_bounds: observe_bounds,
            _keys: keys,
        };
        view.sync_views(view.app.read(cx));
        view
    }

    fn sync_views(&mut self, app: &PanBanApp) {
        if app.detail.intraday.ready().is_some() {
            let total = charts::SESSION_SLOTS;
            if self.intraday_view.is_empty() {
                self.intraday_view = Viewport::full(total);
            }
            self.intraday_view.clamp(total);
            if self.intraday_view.is_full(total) {
                self.intraday_view = Viewport::full(total);
            }
        }
        if let Some(data) = app.detail.kline.ready() {
            let total = data.bars.len();
            if self.kline_view.is_empty() {
                self.kline_view = default_kline_viewport(total);
            }
            self.kline_view.clamp(total);
        }
    }

    fn finish_chart_action(&mut self, cx: &mut Context<Self>) {
        self.hover = None;
        self.dragging = false;
        cx.notify();
    }

    fn reset_chart(&mut self, cx: &mut Context<Self>) {
        match self.app.read(cx).detail.tab {
            DetailTab::Intraday => self.intraday_view = Viewport::full(charts::SESSION_SLOTS),
            DetailTab::Kline => self.kline_view = Viewport::full(0),
        }
        self.finish_chart_action(cx);
    }

    fn show_latest(&mut self, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        match app.detail.tab {
            DetailTab::Intraday => {
                let latest = app
                    .detail
                    .intraday
                    .ready()
                    .and_then(|data| data.last())
                    .map(|point| charts::intraday_slot(point.timestamp) + 1)
                    .unwrap_or(charts::SESSION_SLOTS);
                self.intraday_view = latest_viewport(
                    self.intraday_view,
                    charts::SESSION_SLOTS,
                    latest,
                    charts::SESSION_SLOTS,
                );
            }
            DetailTab::Kline => {
                let total = app.detail.kline.ready().map_or(0, |data| data.bars.len());
                self.kline_view =
                    latest_viewport(self.kline_view, total, total, DEFAULT_KLINE_BARS);
            }
        }
        self.finish_chart_action(cx);
    }

    fn zoom_by(&mut self, delta: f32, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        match app.detail.tab {
            DetailTab::Intraday => {
                self.intraday_view.zoom(
                    delta,
                    0.5,
                    charts::SESSION_SLOTS,
                    20.min(charts::SESSION_SLOTS),
                );
            }
            DetailTab::Kline => {
                let total = app.detail.kline.ready().map_or(0, |data| data.bars.len());
                if self.kline_view.is_empty() {
                    self.kline_view =
                        latest_viewport(self.kline_view, total, total, DEFAULT_KLINE_BARS);
                }
                self.kline_view.zoom(delta, 0.5, total, 20.min(total));
            }
        }
        self.finish_chart_action(cx);
    }

    fn header(&self, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let symbol = app.detail.symbol.as_ref();
        let quote = symbol.and_then(|s| app.quotes().get(s));
        let name = symbol
            .and_then(|s| app.watchlist.get(s))
            .map(|item| item.name.clone())
            .or_else(|| quote.map(|q| q.name.clone()))
            .unwrap_or_default();
        let code = symbol
            .map(|s| {
                let category = if s.is_index() {
                    "指数"
                } else {
                    s.board().map(Board::label).unwrap_or("A股")
                };
                format!("{} · {}", s.code, category)
            })
            .unwrap_or_default();
        let stale = symbol.and_then(|s| app.quote_warning(s));
        let (price, change, direction) = if let Some(q) = quote {
            (
                format::price(q.last),
                if q.has_price() && q.prev_close > 0. {
                    format::percent(q.change_pct())
                } else {
                    "--".to_owned()
                },
                q.direction(),
            )
        } else if let Some(data) = app.detail.intraday.ready() {
            let change = data
                .change_pct()
                .filter(|_| data.last().is_some_and(|p| p.price > 0.));
            (
                data.last()
                    .map(|p| format::price(p.price))
                    .unwrap_or_else(|| "--".into()),
                change.map(format::percent).unwrap_or_else(|| "--".into()),
                panban_core::direction_for(change.unwrap_or_default()),
            )
        } else {
            ("--".into(), "--".into(), panban_core::Direction::Flat)
        };
        let style = app.settings.display_style;
        let (price_color, change_color) = if stale.is_some() {
            (cx.theme().muted_foreground, cx.theme().warning_foreground)
        } else {
            (
                theme::price_color(cx, style, direction),
                theme::change_color(cx, style, direction),
            )
        };
        div()
            .h(px(46.))
            .flex_shrink_0()
            .pl_4()
            .pr_2()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .id("detail-titlebar")
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .h_full()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .window_control_area(WindowControlArea::Drag)
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
                    .child(
                        theme::text(name)
                            .text_size(px(13.))
                            .line_height(px(17.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate(),
                    )
                    .child(
                        theme::digits(code, cx.theme().muted_foreground)
                            .text_size(px(10.5))
                            .line_height(px(14.)),
                    ),
            )
            .child(
                theme::digits(price, price_color)
                    .text_size(px(16.))
                    .font_weight(FontWeight::MEDIUM)
                    .flex_shrink_0(),
            )
            .child(
                theme::digits(change, change_color)
                    .text_size(px(11.))
                    .flex_shrink_0(),
            )
            .child(theme::close_button("detail-close").on_click(cx.listener(
                |this, _, window, cx| {
                    this.app.update(cx, |app, _| {
                        app.persist_detail_frame(Frame::from_bounds(window.bounds()))
                    });
                    crate::window_shell::close_later_and_refocus(window, this.app.clone(), cx);
                },
            )))
            .into_any_element()
    }

    fn chart_controls_visible(&self, cx: &mut Context<Self>) -> bool {
        let app = self.app.read(cx);
        match app.detail.tab {
            DetailTab::Intraday => !self.intraday_view.is_full(charts::SESSION_SLOTS),
            DetailTab::Kline => {
                let total = app.detail.kline.ready().map_or(0, |data| data.bars.len());
                !self.kline_view.is_empty() && self.kline_view != default_kline_viewport(total)
            }
        }
    }

    fn tabs(&self, tab: DetailTab, cx: &mut Context<Self>) -> AnyElement {
        let controls_visible = self.chart_controls_visible(cx);
        let app = self.app.read(cx);
        let stale_quote = app
            .detail
            .symbol
            .as_ref()
            .filter(|s| app.quote_warning(s).is_some())
            .and_then(|s| app.quotes().get(s));
        let info = if let Some(quote) = stale_quote {
            format!(
                "上次 {}",
                panban_core::clock::format_clock_since(
                    quote.updated_at,
                    panban_core::clock::now_ms()
                )
            )
        } else if tab == DetailTab::Kline {
            app.detail
                .kline
                .ready()
                .map(|data| data.adjustment.label().to_owned())
                .unwrap_or_default()
        } else {
            app.last_update_label().to_owned()
        };
        let source = if app.is_mock() {
            "模拟"
        } else {
            app.data_source().label()
        };
        let summary = format!("{source} · {info}");
        div()
            .h(px(24.))
            .mb(px(4.))
            .flex_shrink_0()
            .px(px(12.))
            .flex()
            .items_center()
            .justify_between()
            .child(
                TabBar::new("detail-tabs")
                    .segmented()
                    .selected_index(match tab {
                        DetailTab::Intraday => 0,
                        DetailTab::Kline => 1,
                    })
                    .on_click(cx.listener(|this, index, _, cx| {
                        let tab = match *index {
                            0 => DetailTab::Intraday,
                            _ => DetailTab::Kline,
                        };
                        this.finish_chart_action(cx);
                        this.app
                            .update(cx, |app, cx| app.select_detail_tab(tab, cx));
                    }))
                    .child(Tab::new().label("分时"))
                    .child(Tab::new().label("日 K")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .when(!controls_visible, |this| {
                        this.child(
                            theme::digits(summary, cx.theme().muted_foreground).text_size(px(10.5)),
                        )
                    })
                    .when(controls_visible, |this| {
                        this.child(
                            Button::new("detail-latest-chart")
                                .ghost()
                                .small()
                                .label("回到最新")
                                .on_click(cx.listener(|this, _, _, cx| this.show_latest(cx))),
                        )
                        .child(
                            Button::new("detail-reset-chart")
                                .ghost()
                                .xsmall()
                                .compact()
                                .icon(IconName::RotateCw)
                                .size(px(20.0))
                                .accessibility_label("复位图表")
                                .on_click(cx.listener(|this, _, _, cx| this.reset_chart(cx))),
                        )
                    }),
            )
            .with_animation(
                ("detail-chart-controls", usize::from(controls_visible)),
                Animation::new(cx.theme().motion_tokens().duration_fast),
                |content, progress| content.opacity(progress),
            )
            .into_any_element()
    }

    fn kline_selection(&self, bar_count: usize) -> usize {
        self.hover
            .and_then(|hover| {
                charts::kline_index_at(
                    self.chart_bounds.get(),
                    self.kline_view.len(),
                    self.kline_view.start,
                    hover.x,
                )
            })
            .unwrap_or_else(|| {
                if self.kline_view.is_empty() {
                    bar_count.saturating_sub(1)
                } else {
                    self.kline_view.end.saturating_sub(1)
                }
            })
            .min(bar_count.saturating_sub(1))
    }

    fn loading(&self, cx: &App, message: &str) -> AnyElement {
        v_flex()
            .flex_1()
            .items_center()
            .justify_center()
            .gap_2()
            .child(Spinner::new().small())
            .child(theme::caption(cx.theme().muted_foreground, message.to_string()).text_xs())
            .into_any_element()
    }

    fn empty(&self, cx: &App, message: &str) -> AnyElement {
        v_flex()
            .flex_1()
            .items_center()
            .justify_center()
            .child(theme::caption(cx.theme().muted_foreground, message.to_string()).text_xs())
            .into_any_element()
    }

    fn failure(&self, message: String, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.clone();
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2p5()
            .child(
                theme::caption(cx.theme().muted_foreground, message)
                    .text_color(cx.theme().warning_foreground),
            )
            .child(
                Button::new("retry-detail")
                    .label("重试")
                    .small()
                    .on_click(cx.listener(move |_this, _, _, cx| {
                        app.update(cx, |app, cx| app.retry_detail(cx));
                    })),
            )
            .into_any_element()
    }

    fn price_axis(
        &self,
        cx: &App,
        price: PriceRange,
        reference: Option<f64>,
        top_inset: f32,
    ) -> impl IntoElement {
        let bounds = self.chart_bounds.get();
        let plot_height = f32::from(
            bounds.size.height
                - px(charts::TIME_AXIS_HEIGHT)
                - bounds.size.height * charts::VOLUME_FRACTION
                - px(charts::VOLUME_GAP + top_inset),
        );
        let tick_count = charts::price_tick_count(plot_height);
        let labels: Vec<(String, Hsla)> = (0..tick_count)
            .map(|index| {
                let ratio = 1.0 - index as f64 / (tick_count - 1) as f64;
                let value = price.min + price.span() * ratio;
                let color = reference.map_or(cx.theme().muted_foreground, |reference| {
                    if (value - reference).abs() < 1e-8 {
                        cx.theme().muted_foreground
                    } else if value > reference {
                        cx.theme().chart_bullish
                    } else {
                        cx.theme().chart_bearish
                    }
                });
                (format!("{value:.2}"), color)
            })
            .collect();
        div()
            .absolute()
            .top(px(top_inset))
            .right(px(0.0))
            .bottom(relative(charts::VOLUME_FRACTION))
            .w(px(charts::AXIS_WIDTH))
            .flex()
            .flex_col()
            .justify_between()
            .items_end()
            .pr_2()
            .pt_0p5()
            .pb(px(charts::TIME_AXIS_HEIGHT + charts::VOLUME_GAP + 2.0))
            .children(
                labels
                    .into_iter()
                    .enumerate()
                    .map(|(tick, (label, color))| {
                        theme::digits(label, color)
                            .text_size(px(10.))
                            .line_height(px(13.))
                            .id(("axis-price", tick))
                            .whitespace_nowrap()
                    }),
            )
    }

    fn time_axis(
        &self,
        cx: &App,
        labels: Vec<String>,
        tab: DetailTab,
        top_inset: f32,
    ) -> impl IntoElement {
        let bounds = self.chart_bounds.get();
        let plot_width = (f32::from(bounds.size.width) - charts::AXIS_WIDTH).max(0.0);
        let badge_width = match tab {
            DetailTab::Intraday => 48.0,
            DetailTab::Kline => TIME_BADGE_WIDTH,
        };
        let badge = self
            .hover
            .filter(|hover| charts::pointer_in_chart(bounds, top_inset, *hover))
            .map(|hover| {
                let left = badge_left(
                    f32::from(hover.x - bounds.origin.x),
                    plot_width,
                    badge_width,
                );
                (left, left + badge_width)
            });
        let last = labels.len().saturating_sub(1);
        div()
            .absolute()
            .bottom(px(0.0))
            .left(px(2.0))
            .right(px(charts::AXIS_WIDTH))
            .h(px(charts::TIME_AXIS_HEIGHT))
            .children(labels.into_iter().enumerate().filter_map(|(tick, label)| {
                let width = label.chars().count() as f32 * 6.5;
                let left = match tick {
                    0 => 0.0,
                    tick if tick == last => (plot_width - width).max(0.0),
                    _ => (plot_width - width).max(0.0) * 0.5,
                };
                if badge
                    .is_some_and(|badge| intervals_overlap(badge, (left - 6.0, left + width + 6.0)))
                {
                    return None;
                }
                let label = theme::digits(label, cx.theme().muted_foreground)
                    .text_size(px(10.))
                    .line_height(px(13.))
                    .id(("axis-time", tick));
                let slot = div()
                    .absolute()
                    .top(px(0.))
                    .h_full()
                    .flex()
                    .items_center()
                    .child(label);
                Some(match (last, tick) {
                    (0, _) => slot.left(px(0.)).right(px(0.)).justify_center(),
                    (_, 0) => slot.left(px(0.)).w(relative(1.0 / 3.0)).justify_start(),
                    (_, tick) if tick == last => {
                        slot.right(px(0.)).w(relative(1.0 / 3.0)).justify_end()
                    }
                    _ => slot
                        .left(relative(1.0 / 3.0))
                        .right(relative(1.0 / 3.0))
                        .justify_center(),
                })
            }))
    }

    fn axis_badge(id: &'static str, text: String, cx: &App) -> AnyElement {
        div()
            .id(id)
            .w_full()
            .h(px(AXIS_BADGE_HEIGHT))
            .flex()
            .items_center()
            .justify_center()
            .px_1()
            .rounded(px(3.))
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().muted)
            .child(
                theme::digits(text, cx.theme().foreground)
                    .text_size(px(READOUT_SIZE))
                    .line_height(px(READOUT_LINE_HEIGHT))
                    .whitespace_nowrap(),
            )
            .into_any_element()
    }

    fn crosshair_axis_badges(
        &self,
        tab: DetailTab,
        price: PriceRange,
        top_inset: f32,
        cx: &App,
    ) -> Vec<AnyElement> {
        let Some(hover) = self.hover else {
            return Vec::new();
        };
        let bounds = self.chart_bounds.get();
        if !charts::pointer_in_chart(bounds, top_inset, hover) {
            return Vec::new();
        }
        let mut badges = Vec::new();
        if let Some(value) = charts::pointer_price(bounds, price, top_inset, hover) {
            let plot_height = (bounds.size.height
                - px(charts::TIME_AXIS_HEIGHT)
                - bounds.size.height * charts::VOLUME_FRACTION
                - px(charts::VOLUME_GAP + top_inset))
            .max(px(20.0));
            let local_y = hover.y - bounds.origin.y;
            let top = (f32::from(local_y) - AXIS_BADGE_HEIGHT * 0.5).clamp(
                top_inset,
                (top_inset + f32::from(plot_height) - AXIS_BADGE_HEIGHT).max(top_inset),
            );
            badges.push(
                div()
                    .absolute()
                    .right(px(0.))
                    .top(px(top))
                    .w(px(charts::AXIS_WIDTH - 4.))
                    .child(Self::axis_badge(
                        "axis-hover-price",
                        format::price(value),
                        cx,
                    ))
                    .into_any_element(),
            );
        }

        let app = self.app.read(cx);
        let selected = match tab {
            DetailTab::Intraday => app.detail.intraday.ready().and_then(|data| {
                let slots = (
                    self.intraday_view.start,
                    self.intraday_view.end.saturating_sub(1),
                );
                let visible = charts::intraday_visible_range(data, slots);
                charts::intraday_point_at(data, visible, bounds, slots, hover.x)
                    .and_then(|index| data.points.get(index))
                    .filter(|point| {
                        let slot = charts::intraday_slot(point.timestamp);
                        slot >= slots.0 && slot <= slots.1
                    })
                    .and_then(|point| {
                        let slot = charts::intraday_slot(point.timestamp);
                        charts::intraday_crosshair_x(bounds, slots, slot)
                            .map(|x| (format::intraday_time(point.timestamp), x, 48.0))
                    })
            }),
            DetailTab::Kline => app.detail.kline.ready().and_then(|data| {
                charts::kline_index_at(
                    bounds,
                    self.kline_view.len(),
                    self.kline_view.start,
                    hover.x,
                )
                .and_then(|index| data.bars.get(index).map(|bar| (index, bar)))
                .and_then(|(index, bar)| {
                    charts::kline_crosshair_x(
                        bounds,
                        self.kline_view.len(),
                        self.kline_view.start,
                        index,
                    )
                    .map(|x| (format::full_date(bar.timestamp), x, TIME_BADGE_WIDTH))
                })
            }),
        };
        if let Some((text, selected_x, width)) = selected {
            let plot_width = (f32::from(bounds.size.width) - charts::AXIS_WIDTH).max(width);
            let left = badge_left(f32::from(selected_x - bounds.origin.x), plot_width, width);
            badges.push(
                div()
                    .absolute()
                    .left(px(left))
                    .bottom(px(0.))
                    .w(px(width))
                    .child(Self::axis_badge("axis-hover-time", text, cx))
                    .into_any_element(),
            );
        }
        badges
    }

    fn chart(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let (tab, intraday, kline) = {
            let app = self.app.read(cx);
            (
                app.detail.tab,
                app.detail.intraday.ready().cloned(),
                app.detail.kline.ready().cloned(),
            )
        };

        let axis_reference = match tab {
            DetailTab::Intraday => intraday.as_ref().map(|data| data.pre_close),
            DetailTab::Kline => None,
        };
        let show_ma_legend =
            tab == DetailTab::Kline && kline.as_ref().is_some_and(|data| !data.bars.is_empty());
        let compact_kline = tab == DetailTab::Kline
            && f32::from(window.bounds().size.width) - 20.0 - charts::AXIS_WIDTH
                < COMPACT_PLOT_WIDTH;
        let kline_top_inset = if compact_kline {
            KLINE_COMPACT_READOUT_INSET
        } else {
            KLINE_READOUT_INSET
        };
        let chart_ready = match tab {
            DetailTab::Intraday => intraday
                .as_ref()
                .is_some_and(|data| !data.points.is_empty()),
            DetailTab::Kline => kline.as_ref().is_some_and(|data| !data.bars.is_empty()),
        };
        let mut ma_values = Vec::new();
        let mut primary_readout = None;
        let mut volume_values = None;
        let (price, body): (PriceRange, AnyElement) = match tab {
            DetailTab::Intraday => {
                let state_error = self
                    .app
                    .read(cx)
                    .detail
                    .intraday
                    .error()
                    .map(str::to_string);
                let loading = self.app.read(cx).detail.intraday.is_loading();
                match intraday {
                    Some(data) if !data.points.is_empty() => {
                        let slots = (
                            self.intraday_view.start,
                            self.intraday_view
                                .end
                                .saturating_sub(1)
                                .max(self.intraday_view.start),
                        );
                        // Points are sparse but the slot axis is dense, so the
                        // visible slice is a partition of the sorted series.
                        let first = data.points.partition_point(|point| {
                            charts::intraday_slot(point.timestamp) < slots.0
                        });
                        let last = data.points.partition_point(|point| {
                            charts::intraday_slot(point.timestamp) <= slots.1
                        });
                        let visible = first..last.max(first);
                        let selected = self
                            .hover
                            .and_then(|hover| {
                                charts::intraday_point_at(
                                    &data,
                                    visible.clone(),
                                    self.chart_bounds.get(),
                                    slots,
                                    hover.x,
                                )
                            })
                            .and_then(|index| data.points.get(index))
                            .filter(|point| {
                                let slot = charts::intraday_slot(point.timestamp);
                                slot >= slots.0 && slot <= slots.1
                            })
                            .or_else(|| data.points[visible.clone()].last());
                        if let Some(point) = selected {
                            let app = self.app.read(cx);
                            let direction =
                                panban_core::direction_for(point.price - data.pre_close);
                            primary_readout = Some(readout_row(
                                "chart-primary-intraday",
                                vec![
                                    chart_metric(
                                        "intraday-price",
                                        "价",
                                        format::price(point.price),
                                        theme::price_color(
                                            cx,
                                            app.settings.display_style,
                                            direction,
                                        ),
                                        cx,
                                    ),
                                    chart_metric(
                                        "intraday-average",
                                        "均",
                                        format::price(point.avg_price),
                                        theme::avg_line(cx),
                                        cx,
                                    ),
                                    chart_metric(
                                        "intraday-previous-close",
                                        "昨收",
                                        format::price(data.pre_close),
                                        cx.theme().muted_foreground,
                                        cx,
                                    ),
                                ],
                                cx,
                            ));
                            volume_values =
                                Some((format::volume(point.volume), format::amount(point.amount)));
                        }
                        let price = PriceRange::from_intraday_points(
                            data.pre_close,
                            &data.points[visible.clone()],
                        )
                        .padded(0.04);
                        let chart = charts::intraday_chart(
                            data.clone(),
                            visible,
                            slots,
                            price,
                            self.hover,
                            self.chart_bounds.clone(),
                            INTRADAY_READOUT_INSET,
                        )
                        .into_any_element();
                        (price, chart)
                    }
                    Some(_) => (
                        PriceRange::new(0.0, 1.0),
                        self.empty(cx, "当日暂无分时数据").into_any_element(),
                    ),
                    None if loading => (
                        PriceRange::new(0.0, 1.0),
                        self.loading(cx, "正在加载分时数据…").into_any_element(),
                    ),
                    None => (
                        PriceRange::new(0.0, 1.0),
                        self.failure(state_error.unwrap_or_else(|| "分时数据不可用".into()), cx),
                    ),
                }
            }
            DetailTab::Kline => {
                let state_error = self.app.read(cx).detail.kline.error().map(str::to_string);
                let loading = self.app.read(cx).detail.kline.is_loading();
                match kline {
                    Some(data) if !data.bars.is_empty() => {
                        let visible: Range<usize> = self.kline_view.start..self.kline_view.end;
                        let averages = moving_averages(&data.bars);
                        let selected = self.kline_selection(data.bars.len());
                        ma_values = averages
                            .iter()
                            .map(|values| values.get(selected).copied().flatten())
                            .collect();
                        if let Some(bar) = data.bars.get(selected) {
                            if !compact_kline || self.hover.is_some() {
                                let metrics = [
                                    ("kline-open", "开", "O", bar.open),
                                    ("kline-high", "高", "H", bar.high),
                                    ("kline-low", "低", "L", bar.low),
                                    ("kline-close", "收", "C", bar.close),
                                ]
                                .into_iter()
                                .map(|(id, label, compact_label, value)| {
                                    if compact_kline {
                                        chart_metric_with_style(
                                            id,
                                            compact_label,
                                            format::price(value),
                                            cx.theme().foreground,
                                            COMPACT_METRIC,
                                            cx,
                                        )
                                    } else {
                                        chart_metric(
                                            id,
                                            label,
                                            format::price(value),
                                            cx.theme().foreground,
                                            cx,
                                        )
                                    }
                                })
                                .collect();
                                primary_readout = Some(if compact_kline {
                                    readout_row_with_gap(
                                        "chart-primary-kline",
                                        metrics,
                                        3.0,
                                        false,
                                        cx,
                                    )
                                } else {
                                    readout_row("chart-primary-kline", metrics, cx)
                                });
                            }
                            volume_values =
                                Some((format::volume(bar.volume), format::amount(bar.amount)));
                        }
                        let mut range = PriceRange::from_bars(&data.bars[visible.clone()]);
                        for values in &averages {
                            for average in values
                                .iter()
                                .skip(visible.start)
                                .take(visible.len())
                                .flatten()
                                .copied()
                            {
                                range.min = range.min.min(average);
                                range.max = range.max.max(average);
                            }
                        }
                        let price = range.padded(0.06);
                        let chart = charts::kline_chart(
                            data.clone(),
                            visible,
                            price,
                            self.hover,
                            self.chart_bounds.clone(),
                            kline_top_inset,
                            averages,
                        )
                        .into_any_element();
                        (price, chart)
                    }
                    Some(_) => (
                        PriceRange::new(0.0, 1.0),
                        self.empty(cx, "暂无日K数据").into_any_element(),
                    ),
                    None if loading => (
                        PriceRange::new(0.0, 1.0),
                        self.loading(cx, "正在加载日K数据…").into_any_element(),
                    ),
                    None => (
                        PriceRange::new(0.0, 1.0),
                        self.failure(state_error.unwrap_or_else(|| "日K数据不可用".into()), cx),
                    ),
                }
            }
        };

        let top_inset = if show_ma_legend {
            kline_top_inset
        } else if primary_readout.is_some() {
            INTRADAY_READOUT_INSET
        } else {
            0.0
        };
        let time_labels = self.time_labels(cx);
        let axis = self.price_axis(cx, price, axis_reference, top_inset);
        let time_axis = self.time_axis(cx, time_labels, tab, top_inset);
        let axis_badges = self.crosshair_axis_badges(tab, price, top_inset, cx);
        let main_readout = (primary_readout.is_some() || show_ma_legend).then(|| {
            div()
                .absolute()
                .left(px(4.))
                .top(px(4.))
                .right(px(charts::AXIS_WIDTH + 4.))
                .flex()
                .flex_col()
                .items_start()
                .gap_0p5()
                .children(primary_readout)
                .when(show_ma_legend, |this| {
                    this.child(readout_row(
                        "chart-ma-legend",
                        MA_PERIODS
                            .iter()
                            .zip(theme::ma_colors(cx))
                            .zip(ma_values)
                            .map(|((period, color), average)| {
                                let value =
                                    average.map(format::price).unwrap_or_else(|| "--".into());
                                theme::digits(format!("MA{period} {value}"), color)
                                    .id(("ma-legend", *period))
                                    .text_size(px(10.))
                                    .line_height(px(12.))
                                    .whitespace_nowrap()
                                    .into_any_element()
                            })
                            .collect(),
                        cx,
                    ))
                })
                .into_any_element()
        });
        let volume_overlay = volume_values.map(|(volume, amount)| {
            div()
                .absolute()
                .left(px(4.))
                .right(px(charts::AXIS_WIDTH + 4.))
                .top(relative(1.0 - charts::VOLUME_FRACTION))
                .flex()
                .child(
                    div()
                        .relative()
                        .top(px(2.0 - charts::TIME_AXIS_HEIGHT))
                        .child(volume_readout(volume, amount, cx)),
                )
                .into_any_element()
        });
        let warning = match tab {
            DetailTab::Intraday => self.app.read(cx).detail.intraday_warning.clone(),
            DetailTab::Kline => self.app.read(cx).detail.kline_warning.clone(),
        }
        .map(|warning| {
            div()
                .absolute()
                .left(px(4.))
                .right(px(charts::AXIS_WIDTH + 4.))
                .bottom(px(charts::TIME_AXIS_HEIGHT + 4.))
                .px_1()
                .rounded(px(3.))
                .bg(cx.theme().warning)
                .child(
                    theme::caption(cx.theme().warning_foreground, warning)
                        .text_size(px(READOUT_SIZE))
                        .truncate(),
                )
                .into_any_element()
        });

        let chart_bounds = self.chart_bounds.clone();
        let view = cx.weak_entity();
        div()
            .relative()
            .flex_1()
            .mx(px(10.0))
            .child(
                div()
                    .id("chart-surface")
                    .relative()
                    .size_full()
                    .track_focus(&self.chart_focus)
                    .role(Role::Image)
                    .aria_label(match tab {
                        DetailTab::Intraday => "分时图",
                        DetailTab::Kline => "日K图",
                    })
                    .on_key_down(cx.listener(Self::handle_chart_key))
                    .on_prepaint(move |bounds, window, _cx| {
                        if chart_bounds.get() != bounds {
                            chart_bounds.set(bounds);
                            let view = view.clone();
                            window.on_next_frame(move |_, cx| {
                                let _ = view.update(cx, |_, cx| cx.notify());
                            });
                        }
                    })
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                        let bounds = this.chart_bounds.get();
                        let x = f32::from(event.position.x) - f32::from(bounds.origin.x);
                        // The chart draws in window coordinates, so the crosshair
                        // must keep the absolute position; only panning needs the
                        // chart-local x.
                        let changed = this.hover != Some(event.position);
                        this.hover = Some(event.position);
                        if this.dragging {
                            this.pan_to(x, bounds, cx);
                        }
                        if changed || this.dragging {
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            window.focus(&this.chart_focus, cx);
                            if event.click_count == 2 {
                                this.reset_chart(cx);
                                return;
                            }
                            this.dragging = true;
                            let bounds = this.chart_bounds.get();
                            this.drag_anchor =
                                f32::from(event.position.x) - f32::from(bounds.origin.x);
                            cx.notify();
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.dragging = false;
                            cx.notify();
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.dragging = false;
                            cx.notify();
                        }),
                    )
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        if !*hovered && this.hover.is_some() {
                            this.hover = None;
                            cx.notify();
                        }
                    }))
                    .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                        this.zoom(event, cx);
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .child(body)
                    .when(chart_ready, |this| {
                        this.child(axis)
                            .child(time_axis)
                            .children(main_readout)
                            .children(volume_overlay)
                            .children(axis_badges)
                    })
                    .children(warning)
                    .when(!chart_ready, |this| {
                        // The empty/loading/failure body is the whole chart.
                        this
                    }),
            )
            .into_any_element()
    }

    fn time_labels(&self, cx: &mut Context<Self>) -> Vec<String> {
        let app = self.app.read(cx);
        match app.detail.tab {
            DetailTab::Intraday => {
                let view = self.intraday_view;
                if view.is_full(charts::SESSION_SLOTS) {
                    vec!["09:30".into(), "11:30/13:00".into(), "15:00".into()]
                } else {
                    let start = view.start.min(charts::SESSION_SLOTS - 1);
                    let end = view
                        .end
                        .saturating_sub(1)
                        .clamp(start, charts::SESSION_SLOTS - 1);
                    vec![
                        slot_clock(start),
                        slot_clock((start + end) / 2),
                        slot_clock(end),
                    ]
                }
            }
            DetailTab::Kline => {
                let Some(data) = app.detail.kline.ready() else {
                    return Vec::new();
                };
                let range = &self.kline_view;
                if range.is_empty() {
                    return Vec::new();
                }
                let mut indices = vec![
                    range.start,
                    (range.start + range.end) / 2,
                    range.end.saturating_sub(1),
                ];
                indices.sort_unstable();
                indices.dedup();
                indices
                    .into_iter()
                    .filter_map(|index| data.bars.get(index))
                    .map(|bar| format::day_label(bar.timestamp))
                    .collect()
            }
        }
    }

    fn pan_to(&mut self, x: f32, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        let delta_px = x - self.drag_anchor;
        let app = self.app.read(cx);
        let (tab, total) = match app.detail.tab {
            DetailTab::Intraday => (DetailTab::Intraday, charts::SESSION_SLOTS),
            DetailTab::Kline => (
                DetailTab::Kline,
                app.detail.kline.ready().map_or(0, |data| data.bars.len()),
            ),
        };
        if total == 0 {
            return;
        }
        let width = f32::from(bounds.size.width) - charts::AXIS_WIDTH;
        let view = match tab {
            DetailTab::Intraday => &mut self.intraday_view,
            DetailTab::Kline => &mut self.kline_view,
        };
        let step = (width / view.len().max(1) as f32).max(1.0);
        let samples = (-delta_px / step).round() as i32;
        if samples != 0 {
            view.pan(samples, total);
            self.drag_anchor = x;
        }
    }

    fn handle_chart_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        if !matches!(key, "left" | "right" | "home" | "end") {
            return;
        }
        let bounds = self.chart_bounds.get();
        if bounds.size.width <= px(0.) {
            return;
        }
        let y = bounds.origin.y + bounds.size.height * 0.4;
        let app = self.app.read(cx);
        match app.detail.tab {
            DetailTab::Intraday => {
                let Some(data) = app.detail.intraday.ready() else {
                    return;
                };
                let slots = (
                    self.intraday_view.start,
                    self.intraday_view.end.saturating_sub(1),
                );
                let visible = charts::intraday_visible_range(data, slots);
                let current = self
                    .hover
                    .and_then(|hover| charts::intraday_slot_at(bounds, slots, hover.x))
                    .unwrap_or(slots.1);
                let target = match key {
                    "left" => current.saturating_sub(1).max(slots.0),
                    "right" => (current + 1).min(slots.1),
                    "home" => slots.0,
                    _ => slots.1,
                };
                let Some(x) = charts::intraday_crosshair_x(bounds, slots, target) else {
                    return;
                };
                let Some(index) = charts::intraday_point_at(data, visible, bounds, slots, x) else {
                    return;
                };
                let Some(sample) = data.points.get(index) else {
                    return;
                };
                let slot = charts::intraday_slot(sample.timestamp);
                if let Some(x) = charts::intraday_crosshair_x(bounds, slots, slot) {
                    self.hover = Some(point(x, y));
                }
            }
            DetailTab::Kline => {
                let Some(data) = app.detail.kline.ready() else {
                    return;
                };
                let total = data.bars.len();
                if total == 0 {
                    return;
                }
                let current = self.kline_selection(total);
                let target = match key {
                    "left" => current.saturating_sub(1),
                    "right" => (current + 1).min(total - 1),
                    "home" => self.kline_view.start.min(total - 1),
                    _ => self.kline_view.end.saturating_sub(1).min(total - 1),
                };
                if let Some(x) = charts::kline_crosshair_x(
                    bounds,
                    self.kline_view.len(),
                    self.kline_view.start,
                    target,
                ) {
                    self.hover = Some(point(x, y));
                }
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn zoom(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let delta = match event.delta {
            ScrollDelta::Pixels(delta) => f32::from(delta.y),
            ScrollDelta::Lines(delta) => delta.y * 16.0,
        };
        if delta.abs() < 0.01 {
            return;
        }
        let bounds = self.chart_bounds.get();
        let plot_width = (f32::from(bounds.size.width) - charts::AXIS_WIDTH).max(1.0);
        let x = f32::from(event.position.x) - f32::from(bounds.origin.x);
        let ratio = ((x - 2.0) / plot_width).clamp(0.0, 1.0);
        let app = self.app.read(cx);
        match app.detail.tab {
            DetailTab::Intraday => {
                self.intraday_view
                    .zoom(delta, ratio, charts::SESSION_SLOTS, 20);
            }
            DetailTab::Kline => {
                let total = app.detail.kline.ready().map_or(0, |data| data.bars.len());
                self.kline_view.zoom(delta, ratio, total, 20);
            }
        }
    }
}

impl Render for DetailWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = self.app.read(cx).detail.tab;
        let header = self.header(cx);
        let tabs = self.tabs(tab, cx);
        let chart = self.chart(window, cx);

        div()
            .size_full()
            .flex()
            .flex_col()
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().window_radius)
            .bg(cx.theme().background)
            .overflow_hidden()
            .child(header)
            .child(tabs)
            .child(chart)
    }
}

/// A second click closes the chart. A different row reuses the same window
/// and chart period, resetting only the symbol-specific viewport and data.
pub(crate) fn toggle(app: Entity<PanBanApp>, symbol: panban_watchlist::Symbol, cx: &mut App) {
    let state = app.read(cx);
    if state.panel_kind() == Some(PanelKind::Detail)
        && state.detail.symbol.as_ref() == Some(&symbol)
    {
        app.update(cx, |app, cx| app.dismiss_panel(cx));
        return;
    }
    app.update(cx, |app, cx| app.open_detail(symbol, cx));
    show(app, cx);
}

pub fn show(app: Entity<PanBanApp>, cx: &mut App) {
    let state = app.read(cx);
    if state.detail.symbol.is_none() {
        return;
    }
    if let Some(handle) = state.detail_window()
        && handle
            .update(cx, |_, window, cx| crate::window_shell::present(window, cx))
            .is_ok()
    {
        return;
    }
    let state = app.read(cx);
    let saved_size = state
        .stored_detail_window
        .map(|s| size(px(s.width as f32), px(s.height as f32)))
        .filter(|s| s.width >= px(MIN_WIDTH) && s.height >= px(MIN_HEIGHT));
    let desired = crate::window_shell::fit_panel_size(
        state,
        saved_size.unwrap_or(size(px(WIDTH), px(HEIGHT))),
        cx,
    );
    let bounds = crate::window_shell::beside_main(state, desired, cx);
    let options = WindowOptions {
        is_resizable: true,
        window_min_size: Some(size(px(MIN_WIDTH), px(MIN_HEIGHT))),
        ..crate::window_shell::panel_options("盘伴 个股", bounds, state.settings.always_on_top)
    };
    crate::window_shell::open_panel(app, PanelKind::Detail, options, cx, DetailWindow::new);
}

#[cfg(test)]
mod tests {
    use super::{badge_left, intervals_overlap, latest_viewport, slot_clock};
    use crate::charts::SESSION_SLOTS;
    use panban_chart::Viewport;

    #[test]
    fn time_badges_stay_inside_the_axis_and_cover_whole_ticks() {
        assert_eq!(badge_left(0.0, 300.0, 76.0), 0.0);
        assert_eq!(badge_left(300.0, 300.0, 76.0), 224.0);
        assert_eq!(badge_left(150.0, 300.0, 76.0), 112.0);
        assert!(intervals_overlap((112.0, 188.0), (100.0, 160.0)));
        assert!(!intervals_overlap((112.0, 188.0), (200.0, 240.0)));
    }

    #[test]
    fn a_slot_renders_as_the_clock_time_it_holds() {
        assert_eq!(slot_clock(0), "09:30");
        assert_eq!(slot_clock(119), "11:29");
        // The lunch break collapses: slot 120 is the close and the reopen, so
        // the minute after it is 13:01 rather than 13:00.
        assert_eq!(slot_clock(120), "11:30");
        assert_eq!(slot_clock(121), "13:01");
        assert_eq!(slot_clock(SESSION_SLOTS - 1), "15:00");
    }

    #[test]
    fn latest_view_preserves_the_current_zoom_width() {
        let view = latest_viewport(Viewport { start: 20, end: 80 }, 240, 120, 60);
        assert_eq!(
            view,
            Viewport {
                start: 60,
                end: 120
            }
        );
        assert_eq!(view.len(), 60);
    }

    #[test]
    fn latest_view_uses_the_default_range_after_reset() {
        let view = latest_viewport(Viewport::full(0), 240, 240, 60);
        assert_eq!(
            view,
            Viewport {
                start: 180,
                end: 240
            }
        );
        assert_eq!(latest_viewport(view, 0, 0, 60), Viewport::full(0));
    }

    #[test]
    fn a_full_session_stays_full_when_returning_to_latest() {
        let view = latest_viewport(
            Viewport::full(SESSION_SLOTS),
            SESSION_SLOTS,
            120,
            SESSION_SLOTS,
        );
        assert_eq!(view, Viewport::full(SESSION_SLOTS));
    }
}

#[cfg(test)]
mod default_view_tests {
    use super::default_kline_viewport;
    use panban_chart::Viewport;

    #[test]
    fn default_daily_view_is_the_latest_sixty_bars() {
        assert_eq!(
            default_kline_viewport(240),
            Viewport {
                start: 180,
                end: 240
            }
        );
        assert_eq!(default_kline_viewport(30), Viewport { start: 0, end: 30 });
        assert_eq!(default_kline_viewport(0), Viewport::full(0));
    }
}
