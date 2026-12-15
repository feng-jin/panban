//! The add-a-stock palette.
//!
//! GPUI Kit owns the query field, keyboard navigation and virtualized results.
//! PanBanApp owns the remote search and the watchlist; custom rows only add the
//! stock-specific presentation and the open-detail / add-remove actions.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::command::{Command, CommandItem, CommandState};
use gpui_kit::component::empty::{Empty, EmptyHeader, EmptyTitle};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::{IconName, Sizable as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_core::SearchHit;
use panban_state::PanBanApp;
use panban_watchlist::Board;

use crate::theme;
use tracing::{error, info};

const WIDTH: f32 = 320.0;
const HEIGHT: f32 = 360.0;

pub struct SearchWindow {
    app: Entity<PanBanApp>,
    command: Entity<CommandState>,
    _observe: Subscription,
}

impl SearchWindow {
    fn new(app: Entity<PanBanApp>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let _native = crate::window_shell::adopt(window, "search");
        let command = cx.new(|cx| CommandState::new(window, cx));
        let observe = cx.observe(&app, |_this, _, cx| cx.notify());

        let app_for_close = app.clone();
        window.on_window_should_close(cx, move |_window, cx| {
            app_for_close.update(cx, |app, _| app.set_search_window(None));
            true
        });

        let focus = command.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        Self {
            app,
            command,
            _observe: observe,
        }
    }

    fn item(
        accent: Hsla,
        muted: Hsla,
        app: &Entity<PanBanApp>,
        hit: SearchHit,
        added: bool,
    ) -> CommandItem {
        let identity = SharedString::from(format!("{}-{:?}", hit.symbol.code, hit.symbol.market));
        let name = hit.name.clone();
        let subtitle = format!(
            "{} · {}",
            hit.symbol.code,
            hit.board.map(Board::label).unwrap_or("A股")
        );
        let open_app = app.clone();
        let open_symbol = hit.symbol.clone();
        let toggle_app = app.clone();
        let toggle_hit = hit.clone();

        CommandItem::new()
            .label(hit.name.clone())
            .keywords([hit.symbol.code.clone()])
            .child(move |_, _| {
                let open_app = open_app.clone();
                let open_symbol = open_symbol.clone();
                let toggle_app = toggle_app.clone();
                let toggle_hit = toggle_hit.clone();
                div()
                    .id(SharedString::from(format!("search-open-{identity}")))
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        open_app.update(cx, |app, cx| app.open_detail(open_symbol.clone(), cx));
                        crate::detail_window::show(open_app.clone(), cx);
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                theme::text(name.clone())
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD),
                            )
                            .child(theme::caption(muted, subtitle.clone()).text_xs()),
                    )
                    .child(
                        Button::new(SharedString::from(format!("search-toggle-{identity}")))
                            .ghost()
                            .xsmall()
                            .compact()
                            .size(px(22.0))
                            .icon(if added {
                                IconName::Minus
                            } else {
                                IconName::Plus
                            })
                            .text_color(if added { muted } else { accent })
                            // No tooltip: the Kit draws one as a popup window,
                            // and dismissing it while the palette closes aborts
                            // AppKit. The accessible name states the action.
                            .accessibility_label(if added {
                                "移除自选"
                            } else {
                                "添加自选"
                            })
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                toggle_app.update(cx, |app, cx| {
                                    if added {
                                        app.remove_symbol(&toggle_hit.symbol, cx);
                                    } else {
                                        app.add_symbol(&toggle_hit, cx);
                                    }
                                });
                            }),
                    )
            })
    }

    fn palette(&self, cx: &mut Context<Self>) -> Command {
        let (hits, loading, error, query) = {
            let app = self.app.read(cx);
            let hits = app
                .search
                .hits
                .iter()
                .cloned()
                .map(|hit| {
                    let added = app.watchlist.contains(&hit.symbol);
                    (hit, added)
                })
                .collect::<Vec<_>>();
            (
                hits,
                app.search.loading,
                app.search.error.clone(),
                app.search.query.clone(),
            )
        };
        let accent = cx.theme().primary;
        let muted = cx.theme().muted_foreground;
        let items = if error.is_some() {
            Vec::new()
        } else {
            hits.into_iter()
                .map(|(hit, added)| Self::item(accent, muted, &self.app, hit, added))
                .collect::<Vec<_>>()
        };

        let query_app = self.app.clone();
        let confirm_app = self.app.clone();
        let cancel_app = self.app.clone();
        let header_app = self.app.clone();
        Command::new(&self.command)
            .filterable(false)
            .bordered(false)
            .small()
            .size_full()
            .max_h(px(260.0))
            .placeholder("代码、名称或拼音")
            .items(items)
            .on_query(move |query, _, cx| {
                query_app.update(cx, |app, cx| app.search(query.to_string(), cx));
            })
            .on_confirm(move |index, _, cx| {
                confirm_app.update(cx, |app, cx| app.toggle_search_hit(index.row, cx));
            })
            .on_cancel(move |window, cx| {
                cancel_app.update(cx, |app, _| app.set_search_window(None));
                crate::window_shell::close_later(window, cx);
            })
            .empty(move |_, _, _| {
                let error = error.clone();
                let query = query.clone();
                let message = match error {
                    Some(error) => Some(error),
                    None if loading => Some("搜索中…".to_string()),
                    None if query.trim().is_empty() => None,
                    None => Some("没有找到匹配的股票".to_string()),
                };
                Empty::new().header(
                    EmptyHeader::new().title(
                        EmptyTitle::new()
                            .text_sm()
                            .text_color(muted)
                            .when_some(message, |this, message| this.child(message)),
                    ),
                )
            })
            .header(move |_, _, _| {
                let app = header_app.clone();
                div()
                    .h(px(crate::window_shell::HEADER_HEIGHT))
                    .pl_4()
                    .pr_2p5()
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
                            .on_mouse_down(MouseButton::Left, |_, window, _| {
                                window.start_window_move()
                            })
                            .child(
                                theme::text("添加自选")
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD),
                            ),
                    )
                    .child(
                        theme::close_button("search-close").on_click(move |_, window, cx| {
                            app.update(cx, |app, _| app.set_search_window(None));
                            crate::window_shell::close_later(window, cx);
                        }),
                    )
            })
            .footer(move |_, _, _| {
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_2()
                    .px_5()
                    .py_2p5()
                    .text_xs()
                    .text_color(muted)
                    .child(Kbd::label("↑↓"))
                    .child(theme::caption(muted, "选择").text_xs())
                    .child(Kbd::label("Enter"))
                    .child(theme::caption(muted, "添加/移除").text_xs())
                    .child(Kbd::label("Esc"))
                    .child(theme::caption(muted, "关闭").text_xs())
            })
    }
}

impl Render for SearchWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .rounded(cx.theme().radius_lg)
            .bg(cx.theme().background)
            .overflow_hidden()
            .child(self.palette(cx))
    }
}

/// Opens the palette, or brings it forward when it is already open.
pub fn show(app: Entity<PanBanApp>, cx: &mut App) {
    if let Some(handle) = app.read(cx).search_window() {
        handle
            .update(cx, |_, window, cx| crate::window_shell::present(window, cx))
            .ok();
        return;
    }

    let window_size = size(px(WIDTH), px(HEIGHT));
    let bounds = Bounds::centered(None, window_size, cx);
    info!("opening the search window");
    let floating = app.read(cx).settings.always_on_top;
    let options = crate::window_shell::panel_options("盘伴 添加自选", bounds, floating);

    cx.activate(true);
    let app_for_window = app.clone();
    let opened = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| SearchWindow::new(app_for_window, window, cx))
    });
    cx.spawn(async move |cx| match opened.await {
        Ok((handle, _view)) => {
            app.update(cx, |app, _| app.set_search_window(Some(handle)));
            let _ = handle.update(cx, |_, window, cx| crate::window_shell::present(window, cx));
        }
        Err(error) => error!(%error, "failed to open the search window"),
    })
    .detach();
}
