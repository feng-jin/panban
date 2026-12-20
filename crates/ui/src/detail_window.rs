//! Individual stock window: intraday and daily-K charts with a crosshair.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::IconName;
use gpui_kit::component::Sizable;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_chart::{MA_PERIODS, PriceRange, Viewport, moving_averages};
use panban_platform::{NativeWindow, WindowController};
use panban_watchlist::Board;

use crate::charts;
use crate::format;
use crate::theme;
use panban_state::{DetailTab, Frame, PanBanApp};
use tracing::{error, info, warn};

const WIDTH: f32 = 336.0;
const HEIGHT: f32 = 282.0;
const MIN_WIDTH: f32 = 280.0;
const MIN_HEIGHT: f32 = 220.0;
const DEFAULT_KLINE_BARS: usize = 60;

pub struct DetailWindow {
    app: Entity<PanBanApp>,
    /// The adopted native window, reused for opacity and topmost updates
    /// instead of re-adopting the handle on every frame.
    native: Option<NativeWindow>,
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
    hint_visible: bool,
    /// Last opacity/topmost state pushed to the native window.
    applied_opacity: f32,
    applied_topmost: bool,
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
        let (opacity, topmost) = {
            let app = app.read(cx);
            (app.detail_opacity, app.settings.always_on_top)
        };
        let native = crate::window_shell::adopt(window, "detail");
        if let Some(native) = &native
            && let Err(error) = native.set_opacity(opacity)
        {
            warn!(%error, "failed to set detail window opacity");
        }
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

        // The user drags this window like any other; remember where they left
        // it so reopening it for another stock does not move it back.
        let bounds_app = app.clone();
        let observe_bounds = cx.observe_window_bounds(window, move |_this, window, cx| {
            let frame = Frame::from_bounds(window.bounds());
            bounds_app.update(cx, |app, cx| app.record_detail_frame(frame, cx));
        });
        let observe = cx.observe(&app, |this, app, cx| {
            let (opacity, topmost) = {
                let app = app.read(cx);
                (app.detail_opacity, app.settings.always_on_top)
            };
            this.apply_native_settings(opacity, topmost);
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
        let view = Self {
            app,
            native,
            applied_opacity: opacity,
            applied_topmost: topmost,
            hover: None,
            chart_bounds: Rc::new(Cell::new(Bounds::default())),
            kline_view: Viewport::full(0),
            intraday_view: Viewport::full(charts::SESSION_SLOTS),
            symbol_seen,
            dragging: false,
            drag_anchor: 0.0,
            hint_visible: true,
            _observe: observe,
            _observe_bounds: observe_bounds,
            _keys: keys,
        };
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(6))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.hint_visible = false;
                cx.notify();
            });
        })
        .detach();
        view
    }

    fn finish_chart_action(&mut self, cx: &mut Context<Self>) {
        self.hover = None;
        self.dragging = false;
        self.hint_visible = false;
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

    fn apply_native_settings(&mut self, opacity: f32, topmost: bool) {
        if let Some(native) = &self.native {
            if (opacity - self.applied_opacity).abs() > 0.001 {
                if let Err(error) = native.set_opacity(opacity) {
                    warn!(%error, "failed to set detail window opacity");
                }
                self.applied_opacity = opacity;
            }
            if topmost != self.applied_topmost {
                if let Err(error) = native.set_always_on_top(topmost) {
                    warn!(%error, "failed to set detail window topmost");
                }
                self.applied_topmost = topmost;
            }
        }
    }

    fn header(&self, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let symbol = app.detail.symbol.clone();
        let (name, code, board, price_text, change_text, direction) = match &symbol {
            Some(symbol) => {
                let name = app
                    .watchlist
                    .get(symbol)
                    .map(|item| item.name.clone())
                    .or_else(|| app.quotes.get(symbol).map(|quote| quote.name.clone()))
                    .unwrap_or_else(|| symbol.code.clone());
                let quote = app.quotes.get(symbol);
                let intraday = app.detail.intraday.ready();
                let (price, change, direction) = if let Some(quote) = quote {
                    (
                        format::price(quote.last),
                        format::percent(quote.change_pct()),
                        quote.direction(),
                    )
                } else if let Some(data) = intraday {
                    let last = data.last().map(|point| point.price).unwrap_or(0.0);
                    let change = data.change_pct().unwrap_or(0.0);
                    (
                        format::price(last),
                        format::percent(change),
                        panban_core::direction_for(change),
                    )
                } else {
                    ("--".into(), "--".into(), panban_core::Direction::Flat)
                };
                (
                    name,
                    symbol.code.clone(),
                    symbol.board().map(Board::label).unwrap_or("A股"),
                    price,
                    change,
                    direction,
                )
            }
            None => (
                "未选择股票".into(),
                String::new(),
                "",
                "--".into(),
                "--".into(),
                panban_core::Direction::Flat,
            ),
        };
        let style = app.settings.display_style;
        let color = theme::change_color(cx, style, direction);
        let price_color = theme::price_color(cx, style, direction);

        div()
            .h(px(50.0))
            .pl_5()
            .pr_2p5()
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .id("detail-titlebar")
                    .flex_1()
                    // Without this the identity refuses to shrink and pushes the
                    // close button off the window.
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .h_full()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap_0p5()
                    .window_control_area(WindowControlArea::Drag)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, window, _| window.start_window_move()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                theme::text(name)
                                    .text_lg()
                                    .font_weight(FontWeight::SEMIBOLD),
                            )
                            .child(theme::mono(code, cx.theme().muted_foreground).text_sm())
                            .child(theme::caption(cx.theme().muted_foreground, board).text_xs()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap_0p5()
                    .child(theme::mono(price_text, price_color).text_2xl())
                    .child(theme::mono(change_text, color).text_sm()),
            )
            .child(theme::close_button("detail-close").on_click(cx.listener(
                |this, _, window, cx| {
                    let frame = Frame::from_bounds(window.bounds());
                    this.app
                        .update(cx, |app, _| app.persist_detail_frame(frame));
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
        let (volume_text, adjustment) = {
            let app = self.app.read(cx);
            // Day-to-date volume, matching the list; a single bar's volume was
            // meaningless in the header.
            let volume = app
                .detail
                .symbol
                .as_ref()
                .and_then(|symbol| app.quotes.get(symbol))
                .map(|quote| quote.volume)
                .unwrap_or(0.0);
            let adjustment = (app.detail.tab == DetailTab::Kline)
                .then(|| app.detail.kline.ready().map(|data| data.adjustment.label()))
                .flatten()
                .map(str::to_string);
            (format::volume(volume), adjustment)
        };

        div()
            .h(px(30.0))
            .px_5()
            .flex()
            .items_center()
            .justify_between()
            .child(
                TabBar::new("detail-tabs")
                    .pill()
                    .small()
                    .selected_index(match tab {
                        DetailTab::Intraday => 0,
                        DetailTab::Kline => 1,
                    })
                    .on_click(cx.listener(|this, index, _, cx| {
                        let tab = match *index {
                            0 => DetailTab::Intraday,
                            _ => DetailTab::Kline,
                        };
                        this.app
                            .update(cx, |app, cx| app.select_detail_tab(tab, cx));
                    }))
                    .child(Tab::new().label("分时"))
                    .child(Tab::new().label("日K")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .when(!controls_visible, |this| {
                        this.child(
                            theme::caption(
                                cx.theme().muted_foreground,
                                format!("成交量 {volume_text}"),
                            )
                            .text_xs(),
                        )
                    })
                    .child(
                        theme::caption(cx.theme().muted_foreground, adjustment.unwrap_or_default())
                            .text_xs()
                            .text_color(cx.theme().muted_foreground),
                    )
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

    fn chart_legend(&self, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let value =
            |value: Option<f64>| value.map(format::price).unwrap_or_else(|| "--".to_string());
        let items: Vec<Label> = match app.detail.tab {
            DetailTab::Intraday => {
                let data = app.detail.intraday.ready();
                let last = data.and_then(|data| data.last());
                vec![
                    theme::mono(
                        format!("价格 {}", value(last.map(|point| point.price))),
                        cx.theme().foreground,
                    )
                    .text_xs(),
                    theme::mono(
                        format!("均价 {}", value(last.map(|point| point.avg_price))),
                        theme::avg_line(),
                    )
                    .text_xs(),
                    theme::mono(
                        format!(
                            "昨收 {}",
                            value(data.map(|data| data.pre_close).filter(|price| *price > 0.0))
                        ),
                        cx.theme().muted_foreground,
                    )
                    .text_xs(),
                ]
            }
            DetailTab::Kline => {
                let selected = self
                    .kline_selection(app.detail.kline.ready().map_or(0, |data| data.bars.len()));
                let averages = app
                    .detail
                    .kline
                    .ready()
                    .map(|data| moving_averages(&data.bars));
                MA_PERIODS
                    .iter()
                    .zip(theme::ma_colors())
                    .enumerate()
                    .map(|(series, (period, color))| {
                        let average = averages
                            .as_ref()
                            .and_then(|values| values[series].get(selected))
                            .copied()
                            .flatten();
                        theme::mono(format!("MA{period} {}", value(average)), color)
                            .text_xs()
                            .id(("ma-legend", series))
                    })
                    .collect()
            }
        };

        div()
            .h(px(18.0))
            .mx(px(10.0))
            .px_1()
            .flex()
            .items_center()
            .gap_1()
            .overflow_hidden()
            .children(items.into_iter().map(|item| item.flex_shrink_0()))
            .into_any_element()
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
                        theme::mono(label, color)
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
                theme::mono(label, cx.theme().muted_foreground)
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
                            this.hint_visible = false;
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
                        this.hint_visible = false;
                        this.zoom(event, cx);
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .child(body)
                    .child(axis)
                    .child(time_axis),
            )
            .when(self.hint_visible, |this| {
                this.child(
                    div()
                        .absolute()
                        .left(px(8.0))
                        .right(px(charts::AXIS_WIDTH + 8.0))
                        .bottom(px(charts::TIME_AXIS_HEIGHT + 6.0))
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .rounded_full()
                                .px_2()
                                .py_1()
                                .bg(cx.theme().popover)
                                .child(
                                    theme::caption(
                                        cx.theme().muted_foreground,
                                        "拖动平移 · 滚轮缩放 · 双击复位",
                                    )
                                    .text_xs(),
                                ),
                        ),
                )
            })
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

    fn footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let tab = app.detail.tab;
        let bounds = self.chart_bounds.get();
        let hover = self.hover;
        let (prev_close, _day_open, _day_high, _day_low) = app
            .detail
            .symbol
            .as_ref()
            .and_then(|symbol| app.quotes.get(symbol))
            .map(|quote| (quote.prev_close, quote.open, quote.high, quote.low))
            .unwrap_or((0.0, 0.0, 0.0, 0.0));

        let muted = cx.theme().muted_foreground;
        let row = |label: &str, value: String, color: Hsla| {
            div()
                .id(label.to_string())
                .flex()
                .items_center()
                .gap_1()
                .child(theme::caption(muted, label.to_string()).text_xs())
                .child(theme::mono(value, color).text_xs())
        };
        let price = |value: f64| {
            if value > 0.0 {
                format::price(value)
            } else {
                "--".to_string()
            }
        };
        let style = app.settings.display_style;
        let pct_color =
            |change: f64| theme::change_color(cx, style, panban_core::direction_for(change));

        let (first, second) = match tab {
            DetailTab::Intraday => {
                let data = app.detail.intraday.ready();
                let index = data.and_then(|data| {
                    hover.and_then(|hover| {
                        let slots = (
                            self.intraday_view.start,
                            self.intraday_view.end.saturating_sub(1),
                        );
                        let slot = charts::intraday_slot_at(bounds, slots, hover.x)?;
                        data.points
                            .iter()
                            .enumerate()
                            .min_by_key(|(_, point)| {
                                charts::intraday_slot(point.timestamp).abs_diff(slot)
                            })
                            .map(|(index, _)| index)
                    })
                });
                let point = data.and_then(|data| {
                    index
                        .and_then(|index| data.points.get(index))
                        .or_else(|| data.last())
                });
                let (time, last, avg, volume, amount) = match point {
                    Some(point) => (
                        format::intraday_time(point.timestamp),
                        point.price,
                        point.avg_price,
                        point.volume,
                        point.amount,
                    ),
                    None => ("--:--".to_string(), 0.0, 0.0, 0.0, 0.0),
                };
                let change = if prev_close > 0.0 {
                    (last - prev_close) / prev_close * 100.0
                } else {
                    0.0
                };
                (
                    vec![
                        row("时间", time, cx.theme().muted_foreground),
                        row("价", price(last), pct_color(change)),
                        row("均", price(avg), theme::avg_line()),
                        row("涨跌", format::percent(change), pct_color(change)),
                    ],
                    vec![
                        row("昨", price(prev_close), cx.theme().muted_foreground),
                        row("量", format::volume(volume), cx.theme().muted_foreground),
                        row("额", format::amount(amount), cx.theme().muted_foreground),
                    ],
                )
            }
            DetailTab::Kline => {
                let data = app.detail.kline.ready();
                let index = data.map(|data| self.kline_selection(data.bars.len()));
                let bar = data
                    .zip(index)
                    .and_then(|(data, index)| data.bars.get(index));
                let (date, open, high, low, close, volume, _amount) = match bar {
                    Some(bar) => (
                        format::full_date(bar.timestamp),
                        bar.open,
                        bar.high,
                        bar.low,
                        bar.close,
                        bar.volume,
                        bar.amount,
                    ),
                    None => ("--".to_string(), 0.0, 0.0, 0.0, 0.0, 0.0, 0.0),
                };
                // Versus the previous close, matching the header and the
                // watchlist; `(close - open) / open` is a different number.
                let change = match (data, index, bar) {
                    (Some(data), Some(index), Some(bar)) => index
                        .checked_sub(1)
                        .and_then(|previous| data.bars.get(previous))
                        .filter(|previous| previous.close > 0.0)
                        .map(|previous| (bar.close - previous.close) / previous.close * 100.0)
                        .unwrap_or(0.0),
                    _ => 0.0,
                };
                (
                    vec![
                        row("日期", date, cx.theme().muted_foreground),
                        row("开", price(open), pct_color(change)),
                        row("高", price(high), pct_color(change)),
                    ],
                    vec![
                        row("低", price(low), pct_color(change)),
                        row("收", price(close), pct_color(change)),
                        row("涨跌", format::percent(change), pct_color(change)),
                        row("量", format::volume(volume), cx.theme().muted_foreground),
                    ],
                )
            }
        };

        div()
            .px_5()
            .py_2()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().flex().items_center().gap_2p5().children(first))
            .child(div().flex().items_center().gap_2p5().children(second))
            .into_any_element()
    }
}

impl Render for DetailWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = self.app.read(cx).detail.tab;
        let header = self.header(cx);
        let tabs = self.tabs(tab, cx);
        let legend = self.chart_legend(cx);
        let chart = self.chart(cx);
        let footer = self.footer(cx);

        div()
            .size_full()
            .flex()
            .flex_col()
            .rounded(cx.theme().radius_lg)
            .bg(cx.theme().background)
            .overflow_hidden()
            .child(header)
            .child(tabs)
            .child(legend)
            .child(chart)
            .child(footer)
            .with_animation(
                "detail-panel-enter",
                Animation::new(crate::window_shell::PANEL_ENTER).with_easing(ease_out_quint()),
                |panel, delta| panel.opacity(delta),
            )
    }
}

/// Focuses the detail window (switching its stock) or creates it.
pub fn show(app: Entity<PanBanApp>, cx: &mut App) {
    if app.read(cx).detail.symbol.is_none() {
        return;
    }
    if let Some(handle) = app.read(cx).detail_window() {
        handle
            .update(cx, |_, window, cx| crate::window_shell::present(window, cx))
            .ok();
        return;
    }

    let window_size = size(px(WIDTH), px(HEIGHT));
    // A frame saved on a display that is gone would reopen this window
    // off-screen, focused and unrecoverable.
    let displays: Vec<Bounds<Pixels>> = cx
        .displays()
        .iter()
        .map(|display| display.visible_bounds())
        .collect();
    let stored = app.read(cx).stored_detail_window.filter(|window| {
        panban_state::frame_is_reachable(window, &displays, MIN_WIDTH as u32, MIN_HEIGHT as u32)
    });
    let main_bounds = app.read(cx).stored_main_window.map(|window| {
        Bounds::new(
            point(px(window.x as f32), px(window.y as f32)),
            size(px(window.width as f32), px(window.height as f32)),
        )
    });
    let bounds = match stored {
        Some(window) => Bounds::new(
            point(px(window.x as f32), px(window.y as f32)),
            size(
                px(window.width.max(MIN_WIDTH as u32) as f32),
                px(window.height.max(MIN_HEIGHT as u32) as f32),
            ),
        ),
        None => main_bounds
            .filter(|_| !displays.is_empty())
            .map(|main| crate::window_shell::adjacent_bounds(main, window_size, &displays))
            .unwrap_or_else(|| Bounds::centered(None, window_size, cx)),
    };
    info!("opening the detail window");
    let floating = app.read(cx).settings.always_on_top;
    let options = WindowOptions {
        is_resizable: true,
        window_min_size: Some(size(px(MIN_WIDTH), px(MIN_HEIGHT))),
        ..crate::window_shell::panel_options("盘伴 个股", bounds, floating)
    };

    // Same as Settings: activate first so a click that arrives while another app
    // is frontmost still opens this window in front of it.
    cx.activate(true);
    let app_for_window = app.clone();
    let opened = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| DetailWindow::new(app_for_window, window, cx))
    });
    cx.spawn(async move |cx| match opened.await {
        Ok((handle, _view)) => {
            app.update(cx, |app, _| app.set_detail_window(Some(handle)));
            let _ = handle.update(cx, |_, window, cx| crate::window_shell::present(window, cx));
        }
        Err(error) => error!(%error, "failed to open the detail window"),
    })
    .detach();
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
