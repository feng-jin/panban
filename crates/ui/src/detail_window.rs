//! Individual stock window: intraday and daily-K charts with a crosshair.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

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

const WIDTH: f32 = 352.0;
const HEIGHT: f32 = 290.0;
const MIN_WIDTH: f32 = 300.0;
const MIN_HEIGHT: f32 = 220.0;
const DEFAULT_KLINE_BARS: usize = 60;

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
            let symbol = app.read(cx).detail.symbol.clone();
            if symbol != this.symbol_seen {
                this.symbol_seen = symbol;
                // A new stock starts at the full session / default daily-K window.
                this.intraday_view = Viewport::full(charts::SESSION_SLOTS);
                this.kline_view = Viewport::full(0);
                this.hover = None;
            }
            cx.notify();
        });
        let symbol_seen = app.read(cx).detail.symbol.clone();
        Self {
            app,
            hover: None,
            chart_bounds: Rc::new(Cell::new(Bounds::default())),
            kline_view: Viewport::full(0),
            intraday_view: Viewport::full(charts::SESSION_SLOTS),
            symbol_seen,
            dragging: false,
            drag_anchor: 0.0,
            _observe: observe,
            _observe_bounds: observe_bounds,
            _keys: keys,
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
        let quote = symbol.and_then(|s| app.quotes.get(s));
        let name = symbol
            .and_then(|s| app.watchlist.get(s))
            .map(|item| item.name.clone())
            .or_else(|| quote.map(|q| q.name.clone()))
            .unwrap_or_default();
        let code = symbol
            .map(|s| {
                format!(
                    "{} · {}",
                    s.code,
                    s.board().map(Board::label).unwrap_or("A股")
                )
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
                theme::digits(stale.map(String::from).unwrap_or(change), change_color)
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
            .and_then(|s| app.quotes.get(s));
        let info = if let Some(quote) = stale_quote {
            format!(
                "上次 {}",
                panban_core::clock::format_clock(quote.updated_at)
            )
        } else if tab == DetailTab::Kline {
            app.detail
                .kline
                .ready()
                .map(|data| data.adjustment.label().to_owned())
                .unwrap_or_default()
        } else {
            app.last_update_label.clone()
        };
        let source = if app.is_mock() {
            "模拟"
        } else {
            app.data_source.label()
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

    fn failure(&self, message: String, cx: &mut Context<Self>) -> AnyElement {
        let symbol = self.app.read(cx).detail.symbol.clone();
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
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(symbol) = symbol.clone() {
                            this.app.update(cx, |app, cx| app.open_detail(symbol, cx));
                        }
                    })),
            )
            .into_any_element()
    }

    fn price_axis(&self, cx: &App, price: PriceRange, reference: Option<f64>) -> impl IntoElement {
        let labels: Vec<(String, Hsla)> = (0..5)
            .map(|index| {
                let ratio = 1.0 - index as f64 / 4.0;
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
            .top(px(0.0))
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
                            .text_xs()
                            .id(("axis-price", tick))
                            .whitespace_nowrap()
                    }),
            )
    }

    fn time_axis(&self, cx: &App, labels: Vec<String>) -> impl IntoElement {
        div()
            .absolute()
            .bottom(px(0.0))
            .left(px(2.0))
            .right(px(charts::AXIS_WIDTH))
            .h(px(charts::TIME_AXIS_HEIGHT))
            .flex()
            .items_center()
            .justify_between()
            .children(labels.into_iter().enumerate().map(|(tick, label)| {
                theme::digits(label, cx.theme().muted_foreground)
                    .text_xs()
                    .id(("axis-time", tick))
            }))
    }

    fn chart(&mut self, cx: &mut Context<Self>) -> AnyElement {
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
                        let total = charts::SESSION_SLOTS;
                        if self.intraday_view.is_empty() {
                            self.intraday_view = Viewport::full(total);
                        }
                        self.intraday_view.clamp(total);
                        if self.intraday_view.is_full(total) {
                            self.intraday_view = Viewport::full(total);
                        }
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
                        )
                        .into_any_element();
                        (price, chart)
                    }
                    Some(_) => (
                        PriceRange::new(0.0, 1.0),
                        self.loading(cx, "当日暂无分时数据").into_any_element(),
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
                        let total = data.bars.len();
                        if self.kline_view.is_empty() {
                            self.kline_view = default_kline_viewport(total);
                        }
                        self.kline_view.clamp(total);
                        let visible: Range<usize> = self.kline_view.start..self.kline_view.end;
                        let averages = moving_averages(&data.bars);
                        let mut range = PriceRange::from_bars(&data.bars[visible.clone()]);
                        for values in averages {
                            for average in values
                                .into_iter()
                                .skip(visible.start)
                                .take(visible.len())
                                .flatten()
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
                        )
                        .into_any_element();
                        (price, chart)
                    }
                    Some(_) => (
                        PriceRange::new(0.0, 1.0),
                        self.loading(cx, "暂无日K数据").into_any_element(),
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

        let time_labels = self.time_labels(cx);
        let axis = self.price_axis(cx, price, axis_reference);
        let time_axis = self.time_axis(cx, time_labels);

        div()
            .relative()
            .flex_1()
            .mx(px(10.0))
            .child(
                div()
                    .id("chart-surface")
                    .relative()
                    .size_full()
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                        let bounds = this.chart_bounds.get();
                        let x = f32::from(event.position.x) - f32::from(bounds.origin.x);
                        // The chart draws in window coordinates, so the crosshair
                        // must keep the absolute position; only panning needs the
                        // chart-local x.
                        this.hover = Some(event.position);
                        if this.dragging {
                            this.pan_to(x, bounds, cx);
                        }
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _, cx| {
                            if event.click_count == 2 {
                                this.reset_chart(cx);
                                return;
                            }
                            this.dragging = true;
                            this.drag_anchor = f32::from(event.position.x);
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
                    .child(axis)
                    .child(time_axis),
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
                [
                    range.start,
                    (range.start + range.end) / 2,
                    range.end.saturating_sub(1),
                ]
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

    fn footer(&self, width: Pixels, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let tab = app.detail.tab;
        let bounds = self.chart_bounds.get();
        let hover = self.hover;
        let prev_close = app
            .detail
            .intraday
            .ready()
            .map(|d| d.pre_close)
            .filter(|price| *price > 0.)
            .or_else(|| {
                app.detail
                    .symbol
                    .as_ref()
                    .and_then(|s| app.quotes.get(s))
                    .map(|q| q.prev_close)
            })
            .unwrap_or_default();
        let muted = cx.theme().muted_foreground;
        let foreground = cx.theme().foreground;
        let mut field = 0usize;
        let mut value = |text: String, color: Hsla| {
            field += 1;
            theme::digits(text, color)
                .id(("chart-readout", field))
                .text_size(px(11.))
                .line_height(px(14.))
                .whitespace_nowrap()
        };
        let mut second_line_date = None;
        let bar = || {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_1()
                .overflow_hidden()
        };
        let mut info = bar();
        let mut extra = bar();
        match tab {
            DetailTab::Intraday => {
                if let Some(data) = app.detail.intraday.ready() {
                    let slot = hover.and_then(|p| {
                        charts::intraday_slot_at(
                            bounds,
                            (
                                self.intraday_view.start,
                                self.intraday_view.end.saturating_sub(1),
                            ),
                            p.x,
                        )
                    });
                    let selected = slot
                        .and_then(|s| {
                            data.points
                                .iter()
                                .min_by_key(|p| charts::intraday_slot(p.timestamp).abs_diff(s))
                        })
                        .or_else(|| data.last());
                    if let Some(p) = selected {
                        info = info
                            .child(value(format::intraday_time(p.timestamp), muted))
                            .child(value(format!("价 {}", format::price(p.price)), foreground))
                            .child(value(
                                format!("均 {}", format::price(p.avg_price)),
                                theme::avg_line(cx),
                            ))
                            .child(value(format!("量 {}", format::volume(p.volume)), muted));
                        extra = extra
                            .child(value(format!("昨收 {}", format::price(prev_close)), muted))
                            .child(value(format!("成交额 {}", format::amount(p.amount)), muted));
                    }
                }
            }
            DetailTab::Kline => {
                if let Some(data) = app.detail.kline.ready()
                    && let Some(p) = data.bars.get(self.kline_selection(data.bars.len()))
                {
                    let date = format::full_date(p.timestamp);
                    if width < px(WIDTH) {
                        extra = extra.child(value(date.clone(), muted));
                        second_line_date = Some(date);
                    } else {
                        info = info.child(value(date, muted));
                    }
                    for (key, number) in [
                        ("开", p.open),
                        ("高", p.high),
                        ("低", p.low),
                        ("收", p.close),
                    ] {
                        info = info.child(value(
                            format!("{key} {}", format::price(number)),
                            foreground,
                        ));
                    }
                    extra = extra.child(value(format!("量 {}", format::volume(p.volume)), muted));
                    if second_line_date.is_none() {
                        for (period, color) in MA_PERIODS.iter().zip(theme::ma_colors(cx)) {
                            extra = extra.child(value(format!("MA{period}"), color));
                        }
                    }
                }
            }
        }

        let warning = match tab {
            DetailTab::Intraday => app.detail.intraday_warning.clone(),
            DetailTab::Kline => app.detail.kline_warning.clone(),
        };

        div()
            .px_3()
            .h(px(40.))
            .flex_shrink_0()
            .border_t_1()
            .border_color(cx.theme().border)
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(2.))
            .child(info)
            .child(if let Some(warning) = warning {
                let warning = match second_line_date {
                    Some(date) => format!("{date}  {warning}"),
                    None => warning,
                };
                div().child(
                    theme::caption(cx.theme().warning_foreground, warning)
                        .text_size(px(11.))
                        .truncate(),
                )
            } else {
                extra
            })
            .into_any_element()
    }
}

impl Render for DetailWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = self.app.read(cx).detail.tab;
        let header = self.header(cx);
        let tabs = self.tabs(tab, cx);
        let chart = self.chart(cx);
        let footer = self.footer(window.viewport_size().width, cx);

        div()
            .size_full()
            .flex()
            .flex_col()
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius_lg)
            .bg(cx.theme().background)
            .overflow_hidden()
            .child(header)
            .child(tabs)
            .child(chart)
            .child(footer)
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
    let bounds = crate::window_shell::beside_main(
        state,
        saved_size.unwrap_or(size(px(WIDTH), px(HEIGHT))),
        cx,
    );
    let options = WindowOptions {
        is_resizable: true,
        window_min_size: Some(size(px(MIN_WIDTH), px(MIN_HEIGHT))),
        ..crate::window_shell::panel_options("盘伴 个股", bounds, state.settings.always_on_top)
    };
    crate::window_shell::open_panel(app, PanelKind::Detail, options, cx, DetailWindow::new);
}

#[cfg(test)]
mod tests {
    use super::{latest_viewport, slot_clock};
    use crate::charts::SESSION_SLOTS;
    use panban_chart::Viewport;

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
