//! The floating watchlist window: the product's front door.

use std::collections::HashMap;
use std::time::Duration;

use gpui_kit::component::Sizable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_core::{Direction, FeedStatus};
use panban_platform::NativeWindow;
use panban_watchlist::{Board, Symbol};

use crate::app::PanBanApp;
use crate::format;
use crate::metrics::MainLayout;
use crate::theme;

const REORDER_ANIMATION: Duration = Duration::from_millis(180);

struct Row {
    symbol: Symbol,
    name: String,
    code: String,
    board: String,
    price: String,
    change: String,
    direction: Direction,
}

/// Payload carried by a watchlist row drag. The move resolves the current
/// position by symbol, so a quote-driven re-render during the drag cannot
/// stale it.
#[derive(Clone)]
struct WatchDrag {
    symbol: Symbol,
    name: String,
    price: String,
    change: String,
    direction: Direction,
}

/// The small card that follows the cursor while a row is dragged.
struct DragPreview {
    name: String,
    code: String,
    price: String,
    change: String,
    direction: Direction,
    font_size: f32,
    width: f32,
}

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let color = PanBanApp::change_color(self.direction);
        let font = self.font_size;
        let secondary = (font * 0.73).clamp(7.5, 11.0);
        div()
            .w(px(self.width))
            .flex()
            .items_center()
            .gap(px(8.0))
            .px(px((self.font_size * 0.8).max(8.0)))
            .py(px((self.font_size * 0.58).max(5.0)))
            .rounded(px(9.0))
            .bg(rgba(theme::MENU))
            .border_1()
            .border_color(rgba(theme::ACCENT))
            .shadow_lg()
            .child(div().w(px(3.0)).h(px(28.0)).rounded_full().bg(rgba(color)))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .child(theme::text(font).child(self.name.clone()))
                    .child(theme::mono(self.code.clone(), secondary, theme::TEXT_FAINT)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap(px(1.0))
                    .child(theme::mono(self.price.clone(), font, color))
                    .child(theme::mono(self.change.clone(), secondary, color)),
            )
            // A short fade-in makes the card feel picked up rather than
            // teleported under the cursor.
            .with_animation(
                "watch-drag-preview",
                Animation::new(Duration::from_millis(120)).with_easing(ease_out_quint()),
                |preview, delta| preview.opacity(delta),
            )
    }
}

pub struct MainWindow {
    app: Entity<PanBanApp>,
    input: Entity<InputState>,
    /// Tracks the watchlist scroll offset so the insertion line and the drop
    /// index are computed in content coordinates.
    scroll: ScrollHandle,
    /// Insertion slot while a row is dragged: 0 is before the first row,
    /// `watchlist.len()` is after the last one.
    drag_gap: Option<usize>,
    /// Row that is currently lifted into the drag preview.
    drag_source: Option<Symbol>,
    /// Last pointer position during the drag, used by edge auto-scroll.
    drag_position: Point<Pixels>,
    /// -1 near the top edge, +1 near the bottom edge, or `None`.
    autoscroll_direction: Option<f32>,
    autoscroll_generation: u64,
    /// Watchlist order captured when the drag started, used by the FLIP slide.
    drag_order: Vec<Symbol>,
    /// Start offsets for the post-drop slide, keyed by symbol.
    slide: HashMap<Symbol, f32>,
    slide_generation: u64,
    drag_cancel_seen: u64,
    _observe: Subscription,
    _subscriptions: Vec<Subscription>,
}

impl MainWindow {
    fn new(app: Entity<PanBanApp>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx
            .new(|cx| InputState::new(window, cx).placeholder("输入名称或代码，如 茅台 / 600519"));
        let subscription =
            cx.subscribe(&input, |this, state, event: &InputEvent, cx| match event {
                InputEvent::Change => {
                    let query = state.read(cx).value().to_string();
                    this.app.update(cx, |app, cx| app.search(query, cx));
                }
                InputEvent::PressEnter { .. } => {
                    let first = this.app.read(cx).search.hits.first().cloned();
                    if let Some(hit) = first {
                        this.app.update(cx, |app, cx| app.add_symbol(&hit, cx));
                    }
                }
                InputEvent::Focus | InputEvent::Blur => {}
            });

        // Adopt the native window and apply the persisted settings. The handle
        // is keyed to this GPUI window and dropped when the window closes.
        let layout = MainLayout::for_compact(app.read(cx).settings.compact);
        match NativeWindow::new(&*window) {
            Ok(native) => {
                if let Err(error) = native.make_frameless() {
                    tracing::error!(%error, "failed to hide native window chrome");
                }
                if let Err(error) = native.set_corner_radius(f64::from(layout.radius)) {
                    tracing::error!(%error, "failed to round the native window");
                }
                let handle = window.window_handle();
                app.update(cx, |app, _| app.attach_main_window(native, handle));
            }
            Err(error) => {
                tracing::error!(%error, "failed to adopt the native window");
            }
        }

        // The floating window is hidden, never destroyed: the tray entry and the
        // global hotkey must be able to bring it back. This also keeps the
        // adopted native handle valid for the lifetime of the GPUI window.
        let hide_on_close = app.clone();
        window.on_window_should_close(cx, move |_window, cx| {
            hide_on_close.update(cx, |app, _| app.hide_main_window());
            false
        });

        let initial_bounds = window.bounds();
        app.update(cx, |app, _| app.record_frame(initial_bounds));
        let drag_cancel_seen = app.read(cx).drag_cancel;

        let bounds_app = app.clone();
        let bounds = cx.observe_window_bounds(window, move |_this, window, cx| {
            let bounds = window.bounds();
            bounds_app.update(cx, |app, _| app.record_frame(bounds));
        });
        let observe = cx.observe(&app, |this, app, cx| {
            let cancel = app.read(cx).drag_cancel;
            if cancel != this.drag_cancel_seen {
                this.drag_cancel_seen = cancel;
                this.cancel_drag(cx);
            }
            cx.notify();
        });
        Self {
            app,
            input,
            scroll: ScrollHandle::new(),
            drag_gap: None,
            drag_source: None,
            drag_position: point(px(0.0), px(0.0)),
            autoscroll_direction: None,
            autoscroll_generation: 0,
            drag_order: Vec::new(),
            slide: HashMap::new(),
            slide_generation: 0,
            drag_cancel_seen,
            _observe: observe,
            _subscriptions: vec![subscription, bounds],
        }
    }

    fn rows(app: &PanBanApp) -> Vec<Row> {
        app.watchlist
            .items()
            .iter()
            .map(|item| {
                let symbol = item.symbol.clone();
                let quote = app.quotes.get(&symbol);
                let direction = quote.map(|q| q.direction()).unwrap_or(Direction::Flat);
                Row {
                    code: symbol.code.clone(),
                    board: symbol
                        .board()
                        .map(Board::label)
                        .unwrap_or("A股")
                        .to_string(),
                    name: quote
                        .map(|q| q.name.clone())
                        .filter(|name| !name.is_empty())
                        .unwrap_or_else(|| item.name.clone()),
                    price: quote
                        .map(|q| format::price(q.last))
                        .unwrap_or_else(|| "--".into()),
                    change: quote
                        .map(|q| format::percent(q.change_pct()))
                        .unwrap_or_else(|| "--".into()),
                    direction,
                    symbol,
                }
            })
            .collect()
    }

    fn header(
        &self,
        layout: MainLayout,
        passthrough: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let app = self.app.clone();
        let is_mock = self.app.read(cx).is_mock();
        let drag_area = div()
            .id("titlebar-drag")
            .flex_1()
            .h_full()
            .flex()
            .items_center()
            .gap(px((layout.header * 0.06).max(1.0)))
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    // Drag lock: the whole point is that a stray drag cannot
                    // move the widget.
                    if this.app.read(cx).settings.locked {
                        return;
                    }
                    window.start_window_move();
                }),
            )
            .child(
                div()
                    .size(px((layout.header * 0.17).max(4.0)))
                    .rounded_full()
                    .bg(rgba(if passthrough {
                        theme::WARN
                    } else {
                        theme::DOWN
                    })),
            )
            .child(
                theme::text(layout.header_font)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("盘伴"),
            )
            .when(!layout.compact, |this| {
                this.child(
                    div()
                        .text_size(px(layout.brand_font))
                        .text_color(rgba(theme::TEXT_FAINT))
                        .child("PANBAN"),
                )
            })
            .when(is_mock, |this| {
                this.child(
                    div()
                        .px(px(layout.header_pad_tight))
                        .py(px(1.0))
                        .rounded(px(3.0))
                        .bg(rgba(theme::WARN_TINT))
                        .text_size(px(layout.badge_font))
                        .text_color(rgba(theme::WARN))
                        .child("模拟"),
                )
            });

        div()
            .h(px(layout.header))
            .flex_shrink_0()
            .pl(px(layout.header_pad))
            .pr(px(layout.header_pad_tight))
            .flex()
            .items_center()
            .child(drag_area)
            .child(
                theme::glyph_button_sized("add-stock", "+", layout.control, layout.glyph_font)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        app.update(cx, |app, cx| app.open_search(cx));
                        // Every entry starts from a clean field.
                        this.input
                            .update(cx, |state, cx| state.set_value("", window, cx));
                        let handle = this.input.read(cx).focus_handle(cx);
                        window.focus(&handle, cx);
                    })),
            )
            .child(
                theme::glyph_button_sized("settings", "⚙", layout.control, layout.glyph_font)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Err(error) = crate::settings_window::show(this.app.clone(), cx) {
                            tracing::warn!(%error, "failed to open settings window");
                        }
                    })),
            )
            .child(
                theme::glyph_button_sized("hide-to-tray", "×", layout.control, layout.glyph_font)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app.update(cx, |app, _| app.hide_main_window());
                    })),
            )
    }

    fn row(
        &self,
        layout: MainLayout,
        index: usize,
        row: Row,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let color = PanBanApp::change_color(row.direction);
        let selected = self.app.read(cx).detail.symbol.as_ref() == Some(&row.symbol);
        let symbol = row.symbol.clone();
        // A stable id follows the stock across reorders, so hover/click state
        // does not jump to whichever row happened to occupy this index.
        let row_id = SharedString::from(format!("watch-row-{}-{:?}", symbol.code, symbol.market));
        let menu_symbol = symbol.clone();
        let click_symbol = symbol.clone();
        let drag = WatchDrag {
            symbol: row.symbol.clone(),
            name: row.name.clone(),
            price: row.price.clone(),
            change: row.change.clone(),
            direction: row.direction,
        };
        let font = layout.list_font;
        let secondary = layout.secondary_font;
        let board_font = layout.board_font;
        let view = cx.entity();

        let row = div()
            .id(row_id)
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_between()
            .px(px(layout.row_pad))
            .h(px(layout.row))
            .rounded(px(layout.row_radius))
            .cursor(CursorStyle::PointingHand)
            .when(selected, |this| this.bg(rgba(theme::SURFACE_HOVER)))
            .when(self.drag_source.as_ref() == Some(&symbol), |this| {
                this.opacity(0.3)
            })
            .hover(|style| style.bg(rgba(theme::SURFACE_HOVER)))
            .on_click(cx.listener(move |this, _, _window, cx| {
                let symbol = click_symbol.clone();
                // Drill into the stock inside this window; no second window.
                this.app.update(cx, |app, cx| app.open_detail(symbol, cx));
                if let Err(error) = crate::detail_window::show(this.app.clone(), cx) {
                    tracing::warn!(%error, "failed to open detail window");
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    let x = f32::from(event.position.x);
                    let y = f32::from(event.position.y);
                    this.app.update(cx, |app, cx| {
                        app.open_row_menu(menu_symbol.clone(), x, y, cx)
                    });
                }),
            )
            .on_drag(drag, move |drag, _, _, cx| {
                // Capture the order before anything moves: the drop animation
                // interpolates every row from here to its new slot.
                let order = view
                    .read(cx)
                    .app
                    .read(cx)
                    .watchlist
                    .items()
                    .iter()
                    .map(|item| item.symbol.clone())
                    .collect();
                view.update(cx, |this, cx| {
                    this.drag_order = order;
                    this.drag_gap = None;
                    this.drag_source = Some(drag.symbol.clone());
                    this.app.update(cx, |app, _| app.drag_active = true);
                    cx.notify();
                });
                cx.new(|_| DragPreview {
                    name: drag.name.clone(),
                    code: drag.symbol.code.clone(),
                    price: drag.price.clone(),
                    change: drag.change.clone(),
                    direction: drag.direction,
                    font_size: font,
                    width: layout.preview_width,
                })
            })
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<WatchDrag>, window, cx| {
                    this.update_drag_gap(event.event.position, window, cx);
                }),
            )
            .on_drop(cx.listener(move |this, dragged: &WatchDrag, _, cx| {
                this.finish_drag(dragged, index, cx);
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        theme::text(font)
                            .font_weight(FontWeight::MEDIUM)
                            .child(row.name),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(theme::mono(row.code, secondary, theme::TEXT_FAINT))
                            .child(
                                div()
                                    .text_size(px(board_font))
                                    .text_color(rgba(theme::TEXT_FAINT))
                                    .child(row.board),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap(px(2.0))
                    .child(theme::mono(row.price, font, color))
                    .child(theme::mono(row.change, secondary, color)),
            );

        let Some(offset) = self.slide.get(&symbol).copied() else {
            return row.into_any_element();
        };
        let animation_id = ElementId::Name(SharedString::from(format!(
            "watch-slide-{}-{}",
            self.slide_generation, symbol.code
        )));
        row.with_animation(
            animation_id,
            Animation::new(REORDER_ANIMATION).with_easing(ease_out_quint()),
            move |row, delta| row.relative().top(px(offset * (1.0 - delta))),
        )
        .into_any_element()
    }

    /// Maps the pointer to an insertion slot. The list is a normal scrolling
    /// viewport, so the slot is computed in content coordinates; this is also
    /// what lets the insertion line sit exactly between two rows.
    fn update_drag_gap(
        &mut self,
        position: Point<Pixels>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.drag_source.is_none() {
            return;
        }
        self.drag_position = position;
        let layout = MainLayout::for_compact(self.app.read(cx).settings.compact);
        let bounds = self.scroll.bounds();
        let inside = position.x >= bounds.left()
            && position.x <= bounds.right()
            && position.y >= bounds.top()
            && position.y <= bounds.bottom();
        if !inside {
            self.set_autoscroll(None, cx);
            if self.drag_gap.take().is_some() {
                cx.notify();
            }
            return;
        }

        // Holding a dragged row near an edge scrolls the viewport, so the
        // gesture also works for rows that start outside the two-row viewport.
        let edge = (layout.row * 0.35).max(12.0);
        let direction = if position.y < bounds.top() + px(edge) {
            Some(-1.0)
        } else if position.y > bounds.bottom() - px(edge) {
            Some(1.0)
        } else {
            None
        };
        self.set_autoscroll(direction, cx);

        let len = self.app.read(cx).watchlist.len();
        let gap = self.drag_gap_at(position, len, layout);
        if self.drag_gap != gap {
            self.drag_gap = gap;
            cx.notify();
        }
    }

    fn drag_gap_at(
        &self,
        position: Point<Pixels>,
        len: usize,
        layout: MainLayout,
    ) -> Option<usize> {
        let bounds = self.scroll.bounds();
        if position.x < bounds.left()
            || position.x > bounds.right()
            || position.y < bounds.top()
            || position.y > bounds.bottom()
        {
            return None;
        }
        let y = f32::from(position.y - bounds.top() - self.scroll.offset().y);
        if y <= 0.0 {
            return Some(0);
        }
        let step = layout.row_step();
        let index = (y / step).floor() as usize;
        if index >= len {
            return Some(len);
        }
        let within = y - index as f32 * step;
        let gap = if within > layout.row * 0.5 {
            index + 1
        } else {
            index
        };
        Some(gap.min(len))
    }

    fn set_autoscroll(&mut self, direction: Option<f32>, cx: &mut Context<Self>) {
        if self.autoscroll_direction == direction {
            return;
        }
        if let Some(direction) = direction {
            let at_limit = if direction < 0.0 {
                self.scroll.offset().y >= px(0.0)
            } else {
                self.scroll.offset().y <= -self.scroll.max_offset().y
            };
            if at_limit {
                // Cancel a task started for the opposite edge before returning.
                self.stop_autoscroll();
                return;
            }
        }
        self.autoscroll_direction = direction;
        self.autoscroll_generation = self.autoscroll_generation.wrapping_add(1);
        let generation = self.autoscroll_generation;
        let Some(direction) = direction else {
            return;
        };

        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let keep = this
                    .update(cx, |this, cx| {
                        if this.autoscroll_generation != generation || this.drag_source.is_none() {
                            return false;
                        }
                        let current = f32::from(this.scroll.offset().y);
                        let max = f32::from(this.scroll.max_offset().y);
                        // The scroll offset is negative below the first row, so
                        // dragging towards the bottom edge decreases it.
                        let next = (current - direction * 10.0).clamp(-max, 0.0);
                        if (next - current).abs() < 0.5 {
                            this.autoscroll_direction = None;
                            return false;
                        }
                        this.scroll.set_offset(point(px(0.0), px(next)));
                        let len = this.app.read(cx).watchlist.len();
                        let layout = MainLayout::for_compact(this.app.read(cx).settings.compact);
                        let gap = this.drag_gap_at(this.drag_position, len, layout);
                        if this.drag_gap != gap {
                            this.drag_gap = gap;
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        })
        .detach();
    }

    fn stop_autoscroll(&mut self) {
        self.autoscroll_direction = None;
        self.autoscroll_generation = self.autoscroll_generation.wrapping_add(1);
    }

    fn finish_drag(&mut self, dragged: &WatchDrag, row_index: usize, cx: &mut Context<Self>) {
        self.stop_autoscroll();
        let was_active = self.drag_source.take().is_some();
        let gap = self.drag_gap.take();
        if !was_active {
            self.drag_order.clear();
            cx.notify();
            return;
        }
        let gap = gap.unwrap_or(row_index);
        let old_order = std::mem::take(&mut self.drag_order);
        let changed = self.app.update(cx, |app, cx| {
            app.drag_active = false;
            app.move_symbol_to_gap(&dragged.symbol, gap, cx)
        });
        if changed {
            self.animate_reorder(&old_order, cx);
        }
        cx.notify();
    }

    fn cancel_drag(&mut self, cx: &mut Context<Self>) {
        self.stop_autoscroll();
        if self.app.read(cx).drag_active {
            self.app.update(cx, |app, _| app.drag_active = false);
        }
        let had_source = self.drag_source.take().is_some();
        if self.drag_gap.take().is_some() || !self.drag_order.is_empty() || had_source {
            self.drag_order.clear();
            cx.notify();
        }
    }

    /// FLIP: after the model has already reordered, start every row at its old
    /// vertical offset and animate it back to zero. Rows that did not move get
    /// no animation element at all.
    fn animate_reorder(&mut self, old_order: &[Symbol], cx: &mut Context<Self>) {
        let new_order: Vec<Symbol> = self
            .app
            .read(cx)
            .watchlist
            .items()
            .iter()
            .map(|item| item.symbol.clone())
            .collect();
        let old_positions: HashMap<Symbol, usize> = old_order
            .iter()
            .cloned()
            .enumerate()
            .map(|(index, symbol)| (symbol, index))
            .collect();

        let step = MainLayout::for_compact(self.app.read(cx).settings.compact).row_step();
        self.slide.clear();
        for (new_index, symbol) in new_order.iter().enumerate() {
            let Some(old_index) = old_positions.get(symbol).copied() else {
                continue;
            };
            let offset = (old_index as f32 - new_index as f32) * step;
            if offset.abs() > 0.5 {
                self.slide.insert(symbol.clone(), offset);
            }
        }
        self.slide_generation = self.slide_generation.wrapping_add(1);

        // Drop the offsets once the rows have settled, so ordinary renders do
        // not keep wrapping every row in an animation element.
        let generation = self.slide_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(220))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.slide_generation == generation {
                    this.slide.clear();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn list(&self, layout: MainLayout, rows: Vec<Row>, cx: &mut Context<Self>) -> AnyElement {
        if rows.is_empty() {
            let app = self.app.clone();
            return div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(layout.body_side + 4.0))
                .child(
                    div()
                        .text_size(px(layout.empty_font))
                        .text_color(rgba(theme::TEXT_MUTED))
                        .child("还没有自选股"),
                )
                .child(
                    Button::new("empty-add")
                        .label("搜索股票")
                        .small()
                        .primary()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            app.update(cx, |app, cx| app.open_search(cx));
                            this.input
                                .update(cx, |state, cx| state.set_value("", window, cx));
                            let handle = this.input.read(cx).focus_handle(cx);
                            window.focus(&handle, cx);
                        })),
                )
                .into_any_element();
        }

        let row_count = rows.len();
        let children: Vec<AnyElement> = rows
            .into_iter()
            .enumerate()
            .map(|(index, row)| self.row(layout, index, row, cx))
            .collect();
        let mut list = div()
            .id("watchlist")
            .relative()
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .flex()
            .flex_col()
            .gap(px(layout.gap))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.cancel_drag(cx)),
            )
            .children(children);

        if let Some(gap) = self.drag_gap {
            // A thin accent line sits exactly on the gap boundary, in content
            // coordinates, so it scrolls with the rows and never shifts layout.
            let step = layout.row_step();
            let content_height = row_count as f32 * step - layout.gap;
            let top = (gap as f32 * step - 1.5).clamp(0.0, (content_height - 3.0).max(0.0));
            list = list.child(
                div()
                    .absolute()
                    .left(px(layout.body_side))
                    .right(px(layout.body_side))
                    .top(px(top))
                    .h(px(3.0))
                    .rounded_full()
                    .bg(rgba(theme::ACCENT)),
            );
        }
        list.into_any_element()
    }

    fn search_overlay(&self, layout: MainLayout, cx: &mut Context<Self>) -> impl IntoElement {
        let app = self.app.read(cx);
        let hits = app.search.hits.clone();
        let loading = app.search.loading;
        let error = app.search.error.clone();

        let results = if let Some(error) = error {
            div()
                .p(px(layout.body_side + 2.0))
                .text_size(px(layout.list_font))
                .text_color(rgba(theme::WARN))
                .child(error)
        } else if hits.is_empty() {
            div()
                .p(px(layout.body_side + 2.0))
                .text_size(px(layout.list_font))
                .text_color(rgba(theme::TEXT_FAINT))
                .child(if loading {
                    "搜索中…"
                } else {
                    "输入名称或代码开始搜索"
                })
        } else {
            div()
                .flex()
                .flex_col()
                .children(hits.into_iter().enumerate().map(|(index, hit)| {
                    let name = hit.name.clone();
                    let code = hit.symbol.code.clone();
                    let board = hit.board.map(Board::label).unwrap_or("A股");
                    let hit_for_add = hit.clone();
                    let already = self.app.read(cx).watchlist.contains(&hit_for_add.symbol);
                    div()
                        .id(1000 + index)
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(layout.row_pad))
                        .py(px((layout.row_pad * 0.75).max(4.0)))
                        .rounded(px(layout.row_radius))
                        .cursor(CursorStyle::PointingHand)
                        .hover(|style| style.bg(rgba(theme::SURFACE_HOVER)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if already {
                                return;
                            }
                            this.app
                                .update(cx, |app, cx| app.add_symbol(&hit_for_add, cx));
                            fit_height(this, window, cx);
                        }))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(theme::text(layout.list_font).child(name))
                                .child(
                                    div()
                                        .flex()
                                        .gap(px((layout.row_pad * 0.5).max(3.0)))
                                        .child(theme::mono(
                                            code,
                                            layout.secondary_font,
                                            theme::TEXT_FAINT,
                                        ))
                                        .child(
                                            div()
                                                .text_size(px(layout.board_font))
                                                .text_color(rgba(theme::TEXT_FAINT))
                                                .child(board),
                                        ),
                                ),
                        )
                        .child(if already {
                            div()
                                .text_size(px(layout.secondary_font))
                                .text_color(rgba(theme::TEXT_FAINT))
                                .child("已添加")
                                .into_any_element()
                        } else {
                            div()
                                .text_size(px(layout.list_font + 2.0))
                                .text_color(rgba(theme::ACCENT))
                                .child("+")
                                .into_any_element()
                        })
                }))
        };

        div()
            .id("search-page")
            .size_full()
            .rounded(px(layout.radius))
            .bg(rgba(theme::PANEL_SOLID))
            .flex()
            .flex_col()
            .p(px(layout.body_side + 2.0))
            .gap(px(layout.body_side + 1.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(layout.body_side))
                    .child(
                        div().flex_1().child(
                            Input::new(&self.input)
                                .w_full()
                                .text_size(px(layout.list_font + 1.0)),
                        ),
                    )
                    .child(
                        theme::glyph_button_sized(
                            "close-search",
                            "×",
                            layout.control,
                            layout.glyph_font,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.app.update(cx, |app, cx| app.close_search(cx));
                        })),
                    ),
            )
            .child(
                div()
                    .id("search-results")
                    .flex_1()
                    .overflow_y_scroll()
                    .child(results),
            )
            .child(
                div()
                    .text_size(px(layout.secondary_font))
                    .text_color(rgba(theme::TEXT_FAINT))
                    .child(if layout.compact {
                        "回车添加 · × 返回"
                    } else {
                        "回车添加第一条结果 · 点击右上角 × 返回"
                    }),
            )
    }

    fn footer(&self, layout: MainLayout, cx: &mut Context<Self>) -> impl IntoElement {
        let app = self.app.read(cx);
        let status = app.feed_status();
        let count = app.watchlist.len();
        let color = match status {
            FeedStatus::Live => theme::DOWN,
            FeedStatus::Closed => theme::TEXT_FAINT,
            FeedStatus::Delayed => theme::WARN,
            FeedStatus::Stale | FeedStatus::Offline => theme::UP,
        };
        let label = status.label().to_string();
        let updated = app.last_update_label.clone();
        let session = app.session.label().to_string();
        let status_text = if status == FeedStatus::Closed {
            session
        } else {
            label
        };
        // The compact footer drops "自选" so the timestamp keeps a visible gap
        // at the 140pt minimum width.
        let footer_text = if layout.compact {
            format!("{count}只 · {status_text}")
        } else {
            format!("自选 {count} 只 · {status_text}")
        };

        div()
            .h(px(layout.footer))
            .flex_shrink_0()
            .px(px(layout.footer_pad))
            .flex()
            .items_center()
            .justify_between()
            .border_t_1()
            .border_color(rgba(theme::HAIRLINE))
            .bg(rgba(theme::PANEL_SOLID))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px((layout.footer_pad * 0.6).max(3.0)))
                    .child(
                        div()
                            .size(px((layout.footer_font * 0.5).max(3.0)))
                            .rounded_full()
                            .bg(rgba(color)),
                    )
                    .child(
                        div()
                            .text_size(px(layout.footer_font))
                            .text_color(rgba(theme::TEXT_MUTED))
                            .child(footer_text),
                    ),
            )
            .child(theme::mono(updated, layout.footer_font, theme::TEXT_FAINT))
    }

    fn row_menu(&self, layout: MainLayout, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.app.read(cx).row_menu.clone()?;
        let symbol = menu.symbol.clone();
        let name = self
            .app
            .read(cx)
            .watchlist
            .get(&symbol)
            .map(|item| item.name.clone())
            .unwrap_or_else(|| symbol.code.clone());
        let frame = self.app.read(cx).last_frame;
        let window_width = frame
            .map(|frame| frame.width as f32)
            .unwrap_or(layout.width);
        let window_height = frame
            .map(|frame| frame.height as f32)
            .unwrap_or(layout.window_height() as f32);
        let x = menu
            .x
            .min((window_width - layout.menu_width - 4.0).max(4.0));
        // Flip above the row when the menu would fall outside the window.
        let y = if menu.y + layout.menu_height > window_height - 4.0 {
            (menu.y - layout.menu_height).max(4.0)
        } else {
            menu.y
        };
        let remove_symbol = symbol.clone();
        let move_up_symbol = symbol.clone();
        let move_down_symbol = symbol.clone();
        let open_symbol = symbol.clone();

        Some(
            div()
                .absolute()
                .inset_0()
                .child(
                    div()
                        .id("row-menu-dismiss")
                        .absolute()
                        .inset_0()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.app.update(cx, |app, cx| app.close_row_menu(cx));
                            }),
                        ),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(layout.menu_width))
                        .p(px(layout.menu_pad))
                        .rounded(px(layout.row_radius + 1.0))
                        .bg(rgba(theme::MENU))
                        .border_1()
                        .border_color(rgba(theme::HAIRLINE))
                        .shadow_lg()
                        .child(
                            div()
                                .text_size(px(layout.menu_title_font))
                                .text_color(rgba(theme::TEXT_FAINT))
                                .px(px(layout.menu_pad + 2.0))
                                .py(px((layout.menu_item_pad * 0.6).max(1.0)))
                                .child(name),
                        )
                        .child(
                            div()
                                .id("menu-open")
                                .px(px(layout.menu_pad + 2.0))
                                .py(px(layout.menu_item_pad))
                                .rounded(px((layout.row_radius - 1.0).max(3.0)))
                                .text_size(px(layout.menu_font))
                                .text_color(rgba(theme::TEXT))
                                .cursor(CursorStyle::PointingHand)
                                .hover(|style| style.bg(rgba(theme::SURFACE_HOVER)))
                                .child("独立窗口查看")
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.app.update(cx, |app, cx| {
                                            app.open_detached(open_symbol.clone(), cx)
                                        });
                                        if let Err(error) =
                                            crate::detail_window::show(this.app.clone(), cx)
                                        {
                                            tracing::warn!(%error, "failed to open detail window");
                                        }
                                    }),
                                ),
                        )
                        .child(
                            div()
                                .id("menu-up")
                                .px(px(layout.menu_pad + 2.0))
                                .py(px(layout.menu_item_pad))
                                .rounded(px((layout.row_radius - 1.0).max(3.0)))
                                .text_size(px(layout.menu_font))
                                .text_color(rgba(theme::TEXT))
                                .cursor(CursorStyle::PointingHand)
                                .hover(|style| style.bg(rgba(theme::SURFACE_HOVER)))
                                .child("上移")
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener({
                                        let symbol = move_up_symbol.clone();
                                        move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.app.update(cx, |app, cx| {
                                                app.move_symbol(&symbol, -1, cx)
                                            });
                                        }
                                    }),
                                ),
                        )
                        .child(
                            div()
                                .id("menu-down")
                                .px(px(layout.menu_pad + 2.0))
                                .py(px(layout.menu_item_pad))
                                .rounded(px((layout.row_radius - 1.0).max(3.0)))
                                .text_size(px(layout.menu_font))
                                .text_color(rgba(theme::TEXT))
                                .cursor(CursorStyle::PointingHand)
                                .hover(|style| style.bg(rgba(theme::SURFACE_HOVER)))
                                .child("下移")
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener({
                                        let symbol = move_down_symbol.clone();
                                        move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.app.update(cx, |app, cx| {
                                                app.move_symbol(&symbol, 1, cx)
                                            });
                                        }
                                    }),
                                ),
                        )
                        .child(
                            div()
                                .id("menu-remove")
                                .px(px(layout.menu_pad + 2.0))
                                .py(px(layout.menu_item_pad))
                                .rounded(px((layout.row_radius - 1.0).max(3.0)))
                                .text_size(px(layout.menu_font))
                                .text_color(rgba(theme::UP))
                                .cursor(CursorStyle::PointingHand)
                                .hover(|style| style.bg(rgba(theme::SURFACE_HOVER)))
                                .child("删除自选")
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.app.update(cx, |app, cx| {
                                            app.remove_symbol(&remove_symbol, cx)
                                        });
                                        fit_height(this, window, cx);
                                    }),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
}

fn fit_height(this: &mut MainWindow, window: &mut Window, cx: &mut Context<MainWindow>) {
    let height = this.app.read(cx).desired_height();
    let width = window.bounds().size.width;
    window.resize(size(width, px(height as f32)));
}

impl Render for MainWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = MainLayout::for_compact(self.app.read(cx).settings.compact);
        let rows = Self::rows(self.app.read(cx));
        let passthrough = self.app.read(cx).settings.passthrough;
        let hotkey_label = self.app.read(cx).hotkey_label.clone();
        let hotkey_error = self.app.read(cx).hotkey_error.clone();
        let search_open = self.app.read(cx).search.open;
        let row_menu = self.row_menu(layout, cx);

        let mut body = div()
            .relative()
            .flex_1()
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .px(px(layout.body_side))
            .pb(px(layout.body_bottom))
            .gap(px((layout.body_side * 0.33).max(1.0)));

        if passthrough {
            body = body.child(
                div()
                    .mx(px((layout.body_side * 0.67).max(2.0)))
                    .mb(px((layout.body_side * 0.67).max(2.0)))
                    .px(px(layout.body_side + 2.0))
                    .py(px((layout.row * 0.15).max(4.0)))
                    .rounded(px(layout.row_radius + 1.0))
                    .bg(rgba(theme::WARN_TINT))
                    .text_size(px(layout.warning_font))
                    .text_color(rgba(theme::WARN))
                    .child(format!("鼠标穿透中 · 按 {hotkey_label} 恢复")),
            );
        }
        if let Some(error) = hotkey_error {
            body = body.child(
                div()
                    .mx(px((layout.body_side * 0.67).max(2.0)))
                    .mb(px((layout.body_side * 0.67).max(2.0)))
                    .px(px(layout.body_side + 2.0))
                    .py(px((layout.row * 0.15).max(4.0)))
                    .rounded(px(layout.row_radius + 1.0))
                    .bg(rgba(theme::WARN_TINT))
                    .text_size(px((layout.warning_font * 0.95).max(8.0)))
                    .text_color(rgba(theme::WARN))
                    .child(error),
            );
        }

        body = body.child(self.list(layout, rows, cx));

        let main_panel = div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .rounded(px(layout.radius))
            .bg(rgba(theme::PANEL))
            .overflow_hidden()
            .child(self.header(layout, passthrough, cx))
            .child(body)
            .child(self.footer(layout, cx));

        // Search replaces the whole panel: no overlay, so a click can never slip
        // through to the list or the header buttons underneath.
        let panel = if search_open {
            self.search_overlay(layout, cx).into_any_element()
        } else {
            main_panel.into_any_element()
        };

        let panel = match row_menu {
            Some(menu) => div()
                .size_full()
                .relative()
                .child(panel)
                .child(menu)
                .into_any_element(),
            None => panel,
        };

        div()
            .id("main-root")
            .size_full()
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.cancel_drag(cx)),
            )
            .child(panel)
    }
}

/// Opens the floating window (or reports why it could not be created).
/// A saved frame is only used when part of it still lands on a connected
/// display; otherwise the window opens at the default position.
fn frame_is_reachable(
    window: &panban_storage::StoredWindow,
    displays: &[Bounds<Pixels>],
    layout: MainLayout,
) -> bool {
    if window.width < layout.min_width as u32 || window.height < layout.min_height as u32 {
        return false;
    }
    let saved = Bounds::new(
        point(px(window.x as f32), px(window.y as f32)),
        size(px(window.width as f32), px(window.height as f32)),
    );
    displays.iter().any(|display| {
        saved.origin.x < display.origin.x + display.size.width
            && saved.origin.x + saved.size.width > display.origin.x
            && saved.origin.y < display.origin.y + display.size.height
            && saved.origin.y + saved.size.height > display.origin.y
    })
}

pub fn open(
    app: Entity<PanBanApp>,
    requested_bounds: Option<Bounds<Pixels>>,
    focus: bool,
    cx: &mut App,
) -> anyhow::Result<()> {
    let layout = MainLayout::for_compact(app.read(cx).settings.compact);
    let window_size = size(px(layout.width), px(app.read(cx).desired_height() as f32));
    let displays: Vec<Bounds<Pixels>> = cx
        .displays()
        .iter()
        .map(|display| display.visible_bounds())
        .collect();
    let stored = app
        .read(cx)
        .stored_main_window
        .filter(|window| frame_is_reachable(window, &displays, layout));
    // The preset width is the default ceiling; a user who narrowed the window
    // (down to the profile minimum) keeps that width across restarts.
    let saved_width = stored
        .as_ref()
        .map(|window| window.width as f32)
        .filter(|width| *width >= layout.min_width && *width <= layout.width)
        .unwrap_or(layout.width);
    let bounds = match stored {
        Some(window) => Bounds::new(
            point(px(window.x as f32), px(window.y as f32)),
            size(px(saved_width), px(app.read(cx).desired_height() as f32)),
        ),
        None => match cx.primary_display() {
            Some(display) => {
                let visible = display.visible_bounds();
                Bounds::new(
                    point(
                        visible.origin.x + visible.size.width - window_size.width - px(28.0),
                        visible.origin.y + px(28.0),
                    ),
                    window_size,
                )
            }
            None => Bounds::centered(None, window_size, cx),
        },
    };

    let bounds = requested_bounds.unwrap_or(bounds);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("盘伴 PanBan".into()),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        kind: WindowKind::Normal,
        focus,
        show: true,
        is_movable: true,
        is_resizable: true,
        is_minimizable: true,
        window_background: WindowBackgroundAppearance::Blurred,
        // The live window cannot change its minimum size after creation, so
        // always allow the compact minimum; the standard profile is a
        // recommended size, not a hard floor.
        window_min_size: Some(size(
            px(MainLayout::COMPACT.min_width),
            px(MainLayout::COMPACT.min_height),
        )),
        app_owns_titlebar_drag: true,
        ..Default::default()
    };

    gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| MainWindow::new(app, window, cx))
    })
    .map_err(|error| anyhow::anyhow!("open_window failed: {error}"))?;
    Ok(())
}
