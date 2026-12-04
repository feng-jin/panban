//! The add-a-stock palette.
//!
//! Modelled on a trading app's search box: one field, a list of hits that
//! carries each stock's live price, arrow keys to move, a +/- control on every
//! row to put the stock in the watchlist or take it out again. Everything that
//! needs a field happens here, so the floating list stays click-and-drag.

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_core::SearchHit;
use panban_state::PanBanApp;
use panban_watchlist::Board;

use crate::theme;

const WIDTH: f32 = 320.0;
const HEIGHT: f32 = 360.0;
/// The header every dialog in this app draws: same height as the settings
/// window's, so switching between them does not move the close button.
const HEADER_HEIGHT: f32 = 40.0;

pub struct SearchWindow {
    app: Entity<PanBanApp>,
    input: Entity<InputState>,
    _observe: Subscription,
    _input: Subscription,
    _keys: Subscription,
}

impl SearchWindow {
    fn new(app: Entity<PanBanApp>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Same frameless chrome as the detail and settings windows: the system
        // traffic lights would otherwise be the one thing on screen that does
        // not match, and they duplicate the × below.
        let _native = crate::window_shell::adopt(window, theme::RADIUS_PANEL, "search");

        let input = cx.new(|cx| {
            // Short enough to survive the 320-point window: the examples were
            // being cut in half, and a truncated hint is worse than a small one.
            InputState::new(window, cx).placeholder("代码、名称或拼音")
        });

        let observe = cx.observe(&app, |_this, _, cx| cx.notify());

        // Typing drives the search; the keys below are handled by the window
        // interceptor so Enter always acts on the highlighted row.
        let subscription = cx.subscribe(&input, |this, state, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                let query = state.read(cx).value().to_string();
                this.app.update(cx, |app, cx| app.search(query, cx));
            }
        });

        let weak = cx.weak_entity();
        let self_id = window.window_handle().window_id();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle().window_id() != self_id {
                return;
            }
            let Some(entity) = weak.upgrade() else {
                return;
            };
            match event.keystroke.key.as_str() {
                "escape" => {
                    entity.update(cx, |this, cx| {
                        let app = this.app.clone();
                        app.update(cx, |app, _| app.set_search_window(None));
                        window.remove_window();
                    });
                }
                "up" => {
                    entity.update(cx, |this, cx| {
                        let app = this.app.clone();
                        app.update(cx, |app, cx| app.select_search(-1, cx));
                    });
                }
                "down" => {
                    entity.update(cx, |this, cx| {
                        let app = this.app.clone();
                        app.update(cx, |app, cx| app.select_search(1, cx));
                    });
                }
                "enter" => {
                    entity.update(cx, |this, cx| {
                        let app = this.app.clone();
                        app.update(cx, |app, cx| app.toggle_selected_search(cx));
                    });
                }
                _ => return,
            }
            cx.stop_propagation();
        });

        let app_for_close = app.clone();
        window.on_window_should_close(cx, move |_window, cx| {
            app_for_close.update(cx, |app, _| app.set_search_window(None));
            true
        });

        let handle = input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);

        Self {
            app,
            input,
            _observe: observe,
            _input: subscription,
            _keys: keys,
        }
    }

    fn toggle(&mut self, symbol: panban_watchlist::Symbol, added: bool, cx: &mut Context<Self>) {
        self.app.update(cx, |app, cx| {
            if added {
                app.remove_symbol(&symbol, cx);
            } else if let Some(hit) = app
                .search
                .hits
                .iter()
                .find(|hit| hit.symbol == symbol)
                .cloned()
            {
                app.add_symbol(&hit, cx);
            }
        });
    }

    /// One result row: name over code, the live quote, and the +/- control -
    /// the shape a trading app uses, because a price is what makes a name
    /// recognisable and a sign is what makes "already added" visible.
    fn row(&self, index: usize, hit: &SearchHit, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let selected = app.search.selected == index;
        let added = app.watchlist.contains(&hit.symbol);

        let board = hit.board.map(Board::label).unwrap_or("A股");
        let subtitle = format!("{} · {}", hit.symbol.code, board);

        let symbol = hit.symbol.clone();
        let symbol_for_open = symbol.clone();
        let symbol_for_button = symbol.clone();
        div()
            .id(index)
            .relative()
            .flex()
            .items_center()
            .gap(px(theme::space::M))
            .px(px(theme::space::S))
            .py(px(5.0))
            .rounded(px(6.0))
            // Selected (keyboard) is tinted with the accent; hover is plain
            // grey, so the two never look like the same thing.
            .when(selected, |this| this.bg(rgba(theme::ACCENT_TINT)))
            .hover(|style| style.bg(rgba(theme::SURFACE_HOVER)))
            // Clicking a stock opens it, exactly like clicking a row in the
            // floating list. Adding and removing live on the + / − control, so
            // looking at a stock never changes the watchlist.
            .on_click(cx.listener(move |this, _, _, cx| {
                let symbol = symbol_for_open.clone();
                this.app.update(cx, |app, cx| app.open_detail(symbol, cx));
                if let Err(error) = crate::detail_window::show(this.app.clone(), cx) {
                    tracing::warn!(%error, "failed to open detail window");
                }
            }))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .child(
                        theme::text(theme::type_size::TITLE)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(hit.name.clone()),
                    )
                    .child(
                        theme::caption(theme::type_size::CAPTION)
                            .text_color(rgba(theme::TEXT_FAINT))
                            .child(subtitle),
                    ),
            )
            .child(
                div()
                    .id(2000 + index)
                    .size(px(20.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .text_size(px(theme::type_size::BODY))
                    .text_color(rgba(if added {
                        theme::TEXT_MUTED
                    } else {
                        theme::ACCENT
                    }))
                    .bg(rgba(theme::SURFACE))
                    .cursor(CursorStyle::PointingHand)
                    .hover(|style| style.bg(rgba(theme::SURFACE_HOVER)))
                    .child(if added { "−" } else { "＋" })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle(symbol_for_button.clone(), added, cx);
                    })),
            )
            .into_any_element()
    }

    fn results(&self, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let hits = app.search.hits.clone();
        let loading = app.search.loading;
        let error = app.search.error.clone();
        let query = app.search.query.clone();

        if let Some(error) = error {
            return div()
                .p(px(theme::space::XL))
                .text_size(px(theme::type_size::SMALL))
                .text_color(rgba(theme::WARN))
                .child(error)
                .into_any_element();
        }
        if hits.is_empty() {
            // An empty field needs no message: the placeholder says what to
            // type and the footer says what the keys do.
            let message = if loading {
                Some("搜索中…")
            } else if query.trim().is_empty() {
                None
            } else {
                Some("没有找到匹配的股票")
            };
            return match message {
                Some(message) => div()
                    .p(px(theme::space::XL))
                    .text_size(px(theme::type_size::SMALL))
                    .text_color(rgba(theme::TEXT_FAINT))
                    .child(message)
                    .into_any_element(),
                None => div().into_any_element(),
            };
        }

        div()
            .flex()
            .flex_col()
            .gap(px(1.0))
            .children(
                hits.iter()
                    .enumerate()
                    .map(|(index, hit)| self.row(index, hit, cx))
                    .collect::<Vec<_>>(),
            )
            .into_any_element()
    }

    fn field(&self) -> AnyElement {
        div()
            .flex()
            .items_center()
            .px(px(theme::space::S))
            // Same radius and inset as a result row: the field is the first
            // row of the same column, not a different widget above it.
            .rounded(px(6.0))
            .bg(rgba(theme::SURFACE))
            .border_1()
            .border_color(rgba(theme::HAIRLINE))
            // The input's own chrome is off: this window already has a surface
            // and a ring, and two of each is what made the palette look foreign.
            .child(
                Input::new(&self.input)
                    .w_full()
                    .h(px(34.0))
                    .appearance(false)
                    .bordered(false)
                    .focus_bordered(false)
                    .cleanable(true)
                    .text_size(px(theme::type_size::HEADER)),
            )
            .into_any_element()
    }
}

impl Render for SearchWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let field = self.field();
        let results = self.results(cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .rounded(px(theme::RADIUS_PANEL))
            .bg(rgba(theme::PANEL))
            .overflow_hidden()
            .child(
                div()
                    .h(px(HEADER_HEIGHT))
                    .pl(px(theme::space::XL))
                    .pr(px(theme::space::M))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .id("search-titlebar")
                            .flex_1()
                            .h_full()
                            .flex()
                            .items_center()
                            .window_control_area(WindowControlArea::Drag)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|_, _, window, _| window.start_window_move()),
                            )
                            .child(
                                theme::text(theme::type_size::TITLE)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("添加自选"),
                            ),
                    )
                    .child(
                        theme::glyph_button("search-close", "×").on_click(cx.listener(
                            |this, _, window, cx| {
                                this.app.update(cx, |app, _| app.set_search_window(None));
                                window.remove_window();
                            },
                        )),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .px(px(theme::space::XXL))
                    .pb(px(theme::space::M))
                    .child(field),
            )
            .child(
                div()
                    .id("search-results")
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .px(px(theme::space::XXL))
                    .pb(px(theme::space::S))
                    .child(results),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .px(px(theme::space::XXL))
                    .py(px(theme::space::M))
                    .text_size(px(theme::type_size::CAPTION))
                    .text_color(rgba(theme::TEXT_FAINT))
                    .child("↑↓ 选择 · Enter 添加/移除 · 点击查看行情 · Esc 关闭"),
            )
    }
}

/// Opens the palette, or brings it forward when it is already open.
pub fn show(app: Entity<PanBanApp>, cx: &mut App) -> anyhow::Result<()> {
    if let Some(handle) = app.read(cx).search_window() {
        if handle
            .update(cx, |_, window, cx| crate::window_shell::present(window, cx))
            .is_ok()
        {
            return Ok(());
        }
        app.update(cx, |app, _| app.set_search_window(None));
    }

    let window_size = size(px(WIDTH), px(HEIGHT));
    let bounds = Bounds::centered(None, window_size, cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(crate::window_shell::titlebar("盘伴 添加自选")),
        kind: WindowKind::Normal,
        focus: true,
        show: true,
        is_resizable: false,
        window_background: WindowBackgroundAppearance::Blurred,
        app_owns_titlebar_drag: true,
        ..Default::default()
    };

    cx.activate(true);
    let app_for_window = app.clone();
    let (handle, _view) = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| SearchWindow::new(app_for_window, window, cx))
    })
    .map_err(|error| anyhow::anyhow!("open_window failed: {error}"))?;
    app.update(cx, |app, _| app.set_search_window(Some(handle)));
    let _ = handle.update(cx, |_, window, cx| crate::window_shell::present(window, cx));
    Ok(())
}
