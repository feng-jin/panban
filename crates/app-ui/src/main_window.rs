//! The floating watchlist window: the product's front door.

use gpui_kit::component::Sizable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_core::{Direction, FeedStatus};
use panban_platform::{NativeWindow, WindowController};
use panban_watchlist::{Board, Symbol};

use crate::app::PanBanApp;
use crate::format;
use crate::metrics;
use crate::theme;

pub const DEFAULT_WIDTH: f32 = 248.0;
pub const DEFAULT_HEIGHT: f32 = 372.0;
pub const MIN_WIDTH: f32 = 176.0;
pub const MIN_HEIGHT: f32 = 96.0;

struct Row {
    symbol: Symbol,
    name: String,
    code: String,
    board: String,
    price: String,
    change: String,
    direction: Direction,
}

pub struct MainWindow {
    app: Entity<PanBanApp>,
    /// True while the header is being dragged to move the window.
    title_drag: bool,
    input: Entity<InputState>,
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

        // Capture Escape before the input method can swallow it.
        if let Err(error) = panban_platform::keyboard::install_local_key_monitor(&*window) {
            tracing::warn!(%error, "failed to install the key monitor");
        }

        // Adopt the native window and apply the persisted settings.
        match NativeWindow::new(&*window) {
            Ok(native) => {
                if let Err(error) = native.make_frameless() {
                    tracing::error!(%error, "failed to hide native window chrome");
                }
                if let Err(error) = native.set_corner_radius(f64::from(theme::RADIUS_PANEL)) {
                    tracing::error!(%error, "failed to round the native window");
                }
                app.update(cx, |app, _| app.attach_main_window(native));
            }
            Err(error) => {
                tracing::error!(%error, "failed to adopt the native window");
            }
        }

        let observe = cx.observe(&app, |_, _, cx| cx.notify());
        Self {
            app,
            title_drag: false,
            input,
            _observe: observe,
            _subscriptions: vec![subscription],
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

    fn header(&self, passthrough: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let app = self.app.clone();
        let is_mock = self.app.read(cx).is_mock();
        let drag_area = div()
            .id("titlebar-drag")
            .flex_1()
            .h_full()
            .flex()
            .items_center()
            .gap_2()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    #[cfg(target_os = "macos")]
                    {
                        let _ = (this, cx);
                        window.start_window_move();
                    }
                    #[cfg(not(target_os = "macos"))]
                    {
                        this.title_drag = true;
                        if let Ok(native) = NativeWindow::new(&*window)
                            && let Err(error) = native.begin_drag()
                        {
                            tracing::warn!(%error, "failed to start window drag");
                        }
                        cx.notify();
                    }
                }),
            )
            .child(div().size(px(6.0)).rounded_full().bg(rgba(if passthrough {
                theme::WARN
            } else {
                theme::DOWN
            })))
            .child(
                theme::text(13.0)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("盘伴"),
            )
            .child(
                div()
                    .text_size(px(9.0))
                    .text_color(rgba(theme::TEXT_FAINT))
                    .child("PANBAN"),
            )
            .when(is_mock, |this| {
                this.child(
                    div()
                        .px(px(4.0))
                        .py(px(1.0))
                        .rounded(px(3.0))
                        .bg(rgba(theme::WARN_TINT))
                        .text_size(px(8.5))
                        .text_color(rgba(theme::WARN))
                        .child("模拟"),
                )
            });

        div()
            .h(px(36.0))
            .flex_shrink_0()
            .pl(px(10.0))
            .pr(px(4.0))
            .flex()
            .items_center()
            .child(drag_area)
            .child(theme::glyph_button("add-stock", "+").on_click(cx.listener(
                move |this, _, window, cx| {
                    app.update(cx, |app, cx| app.open_search(cx));
                    // Every entry starts from a clean field.
                    this.input
                        .update(cx, |state, cx| state.set_value("", window, cx));
                    let handle = this.input.read(cx).focus_handle(cx);
                    window.focus(&handle, cx);
                },
            )))
            .child(theme::glyph_button("settings", "⚙").on_click(cx.listener(
                move |this, _, _, cx| {
                    if let Err(error) = crate::settings_window::show(this.app.clone(), cx) {
                        tracing::warn!(%error, "failed to open settings window");
                    }
                },
            )))
            .child(
                theme::glyph_button("hide-to-tray", "×").on_click(cx.listener(|this, _, _, cx| {
                    this.app.update(cx, |app, _| app.hide_main_window());
                })),
            )
    }

    fn row(&self, index: usize, row: Row, cx: &mut Context<Self>) -> AnyElement {
        let color = PanBanApp::change_color(row.direction);
        let selected = self.app.read(cx).detail.symbol.as_ref() == Some(&row.symbol);
        let symbol = row.symbol.clone();
        let click_app = self.app.clone();
        let menu_symbol = symbol.clone();

        div()
            .id(index)
            .flex()
            .items_center()
            .justify_between()
            .px(px(8.0))
            .h(px(metrics::ROW))
            .rounded(px(7.0))
            .cursor(CursorStyle::PointingHand)
            .when(selected, |this| this.bg(rgba(theme::SURFACE_HOVER)))
            .hover(|style| style.bg(rgba(theme::SURFACE_HOVER)))
            .on_click(cx.listener(move |this, _, _window, cx| {
                let symbol = symbol.clone();
                // Drill into the stock inside this window; no second window.
                this.app.update(cx, |app, cx| app.open_detail(symbol, cx));
                if let Err(error) = crate::detail_window::show(this.app.clone(), cx) {
                    tracing::warn!(%error, "failed to open detail window");
                }
                let _ = &click_app;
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
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        theme::text(13.0)
                            .font_weight(FontWeight::MEDIUM)
                            .child(row.name),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(theme::mono(row.code, 9.5, theme::TEXT_FAINT))
                            .child(
                                div()
                                    .text_size(px(8.5))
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
                    .child(theme::mono(row.price, 13.0, color))
                    .child(theme::mono(row.change, 9.5, color)),
            )
            .into_any_element()
    }

    fn list(&self, rows: Vec<Row>, cx: &mut Context<Self>) -> AnyElement {
        if rows.is_empty() {
            let app = self.app.clone();
            return div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .child(
                    div()
                        .text_size(px(12.0))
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

        let children: Vec<AnyElement> = rows
            .into_iter()
            .enumerate()
            .map(|(index, row)| self.row(index, row, cx))
            .collect();
        div()
            .id("watchlist")
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(1.0))
            .children(children)
            .into_any_element()
    }

    fn search_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let app = self.app.read(cx);
        let hits = app.search.hits.clone();
        let loading = app.search.loading;
        let error = app.search.error.clone();

        let results = if let Some(error) = error {
            div()
                .p(px(10.0))
                .text_size(px(11.0))
                .text_color(rgba(theme::WARN))
                .child(error)
        } else if hits.is_empty() {
            div()
                .p(px(10.0))
                .text_size(px(11.0))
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
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(px(7.0))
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
                                .child(theme::text(12.0).child(name))
                                .child(
                                    div()
                                        .flex()
                                        .gap(px(4.0))
                                        .child(theme::mono(code, 9.5, theme::TEXT_FAINT))
                                        .child(
                                            div()
                                                .text_size(px(9.0))
                                                .text_color(rgba(theme::TEXT_FAINT))
                                                .child(board),
                                        ),
                                ),
                        )
                        .child(if already {
                            div()
                                .text_size(px(10.0))
                                .text_color(rgba(theme::TEXT_FAINT))
                                .child("已添加")
                                .into_any_element()
                        } else {
                            div()
                                .text_size(px(14.0))
                                .text_color(rgba(theme::ACCENT))
                                .child("+")
                                .into_any_element()
                        })
                }))
        };

        div()
            .id("search-page")
            .size_full()
            .rounded(px(theme::RADIUS_PANEL))
            .bg(rgba(theme::PANEL_SOLID))
            .flex()
            .flex_col()
            .p(px(10.0))
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().flex_1().child(Input::new(&self.input).w_full()))
                    .child(
                        theme::glyph_button("close-search", "×").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.app.update(cx, |app, cx| app.close_search(cx));
                            },
                        )),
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
                    .text_size(px(9.5))
                    .text_color(rgba(theme::TEXT_FAINT))
                    .child("回车添加第一条结果 · 点击右上角 × 返回"),
            )
    }

    fn footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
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

        div()
            .h(px(26.0))
            .flex_shrink_0()
            .px(px(10.0))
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
                    .gap(px(6.0))
                    .child(div().size(px(5.0)).rounded_full().bg(rgba(color)))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(rgba(theme::TEXT_MUTED))
                            .child(format!("自选 {count} 只 · {status_text}")),
                    ),
            )
            .child(theme::mono(updated, 10.0, theme::TEXT_FAINT))
    }

    fn row_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        const MENU_HEIGHT: f32 = 132.0;
        let menu = self.app.read(cx).row_menu.clone()?;
        let symbol = menu.symbol.clone();
        let name = self
            .app
            .read(cx)
            .watchlist
            .get(&symbol)
            .map(|item| item.name.clone())
            .unwrap_or_else(|| symbol.code.clone());
        let x = menu.x;
        let window_height = self
            .app
            .read(cx)
            .last_frame
            .map(|frame| frame.height as f32)
            .unwrap_or(162.0);
        // Flip above the row when the menu would fall outside the window.
        let y = if menu.y + MENU_HEIGHT > window_height - 4.0 {
            (menu.y - MENU_HEIGHT).max(4.0)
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
                        .w(px(150.0))
                        .p(px(4.0))
                        .rounded(px(8.0))
                        .bg(rgba(theme::MENU))
                        .border_1()
                        .border_color(rgba(theme::HAIRLINE))
                        .shadow_lg()
                        .child(
                            div()
                                .text_size(px(9.5))
                                .text_color(rgba(theme::TEXT_FAINT))
                                .px(px(6.0))
                                .py(px(3.0))
                                .child(name),
                        )
                        .child(
                            div()
                                .id("menu-open")
                                .px(px(6.0))
                                .py(px(5.0))
                                .rounded(px(5.0))
                                .text_size(px(11.0))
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
                                .px(px(6.0))
                                .py(px(5.0))
                                .rounded(px(5.0))
                                .text_size(px(11.0))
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
                                .px(px(6.0))
                                .py(px(5.0))
                                .rounded(px(5.0))
                                .text_size(px(11.0))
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
                                .px(px(6.0))
                                .py(px(5.0))
                                .rounded(px(5.0))
                                .text_size(px(11.0))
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
        let rows = Self::rows(self.app.read(cx));
        let passthrough = self.app.read(cx).settings.passthrough;
        let hotkey_label = self.app.read(cx).hotkey_label.clone();
        let hotkey_error = self.app.read(cx).hotkey_error.clone();
        let search_open = self.app.read(cx).search.open;
        let row_menu = self.row_menu(cx);

        let mut body = div()
            .relative()
            .flex_1()
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .px(px(6.0))
            .pb(px(6.0))
            .gap(px(2.0));

        if passthrough {
            body = body.child(
                div()
                    .mx(px(4.0))
                    .mb(px(4.0))
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(8.0))
                    .bg(rgba(theme::WARN_TINT))
                    .text_size(px(10.5))
                    .text_color(rgba(theme::WARN))
                    .child(format!("鼠标穿透中 · 按 {hotkey_label} 恢复")),
            );
        }
        if let Some(error) = hotkey_error {
            body = body.child(
                div()
                    .mx(px(4.0))
                    .mb(px(4.0))
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(8.0))
                    .bg(rgba(theme::WARN_TINT))
                    .text_size(px(10.0))
                    .text_color(rgba(theme::WARN))
                    .child(error),
            );
        }

        body = body.child(self.list(rows, cx));

        let main_panel = div()
            .relative()
            .size_full()
            .on_mouse_move(cx.listener(|this, _, window, cx| {
                if this.title_drag {
                    if let Ok(native) = NativeWindow::new(&*window) {
                        let _ = native.drag_to_cursor();
                    }
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, window, _| {
                    if this.title_drag {
                        this.title_drag = false;
                        if let Ok(native) = NativeWindow::new(&*window) {
                            native.end_drag();
                        }
                    }
                }),
            )
            .flex()
            .flex_col()
            .rounded(px(theme::RADIUS_PANEL))
            .bg(rgba(theme::PANEL))
            .overflow_hidden()
            .child(self.header(passthrough, cx))
            .child(body)
            .child(self.footer(cx));

        // Search replaces the whole panel: no overlay, so a click can never slip
        // through to the list or the header buttons underneath.
        let panel = if search_open {
            self.search_overlay(cx).into_any_element()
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

        div().size_full().child(panel)
    }
}

/// Opens the floating window (or reports why it could not be created).
/// A saved frame is only used when part of it still lands on a connected
/// display; otherwise the window opens at the default position.
fn frame_is_reachable(window: &panban_storage::StoredWindow, displays: &[Bounds<Pixels>]) -> bool {
    if window.width < MIN_WIDTH as u32 || window.height < MIN_HEIGHT as u32 {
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

pub fn open(app: Entity<PanBanApp>, cx: &mut App) -> anyhow::Result<()> {
    let window_size = size(px(DEFAULT_WIDTH), px(app.read(cx).desired_height() as f32));
    let displays: Vec<Bounds<Pixels>> = cx
        .displays()
        .iter()
        .map(|display| display.visible_bounds())
        .collect();
    let stored = app
        .read(cx)
        .stored_main_window
        .filter(|window| frame_is_reachable(window, &displays));
    let bounds = match stored {
        Some(window) => Bounds::new(
            point(px(window.x as f32), px(window.y as f32)),
            size(px(DEFAULT_WIDTH), px(app.read(cx).desired_height() as f32)),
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

    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("盘伴 PanBan".into()),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        kind: WindowKind::Normal,
        focus: true,
        show: true,
        is_movable: true,
        is_resizable: true,
        is_minimizable: true,
        window_background: WindowBackgroundAppearance::Blurred,
        window_min_size: Some(size(px(MIN_WIDTH), px(MIN_HEIGHT))),
        app_owns_titlebar_drag: true,
        ..Default::default()
    };

    gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| MainWindow::new(app, window, cx))
    })
    .map_err(|error| anyhow::anyhow!("open_window failed: {error}"))?;
    Ok(())
}
