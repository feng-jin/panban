//! The floating window's drag strip and its search overlay.
//!
//! There is no title bar any more: the strip is empty, and everything the
//! chrome used to do lives in the tray menu.

use gpui_kit::component::input::Input;
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_watchlist::Board;

use super::MainWindow;
use crate::metrics::MainLayout;
use crate::rows;
use crate::theme;

impl MainWindow {
    /// A thin strip that exists only to be grabbed.
    ///
    /// The window has no title bar, no buttons and no footer: everything the
    /// chrome used to do lives in the tray menu, which costs no pixels. What
    /// is left here is the drag handle, plus a "模拟" badge when the mock
    /// source is in use.
    pub(super) fn drag_strip(
        &self,
        layout: MainLayout,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let locked = self.app.read(cx).settings.locked;
        let is_mock = self.app.read(cx).is_mock();
        div()
            .id("titlebar-drag")
            .h(px(layout.strip))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_end()
            .px(px(layout.strip_pad))
            .when(!locked, |this| {
                this.window_control_area(WindowControlArea::Drag)
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if this.app.read(cx).settings.locked {
                        return;
                    }
                    window.start_window_move();
                }),
            )
            .when(is_mock, |this| {
                this.child(
                    div()
                        .px(px(layout.strip_pad))
                        .rounded(px(3.0))
                        .bg(rgba(theme::WARN_TINT))
                        .text_size(px(layout.badge_font))
                        .text_color(rgba(theme::WARN))
                        .child("模拟"),
                )
            })
    }

    pub(super) fn search_overlay(
        &self,
        layout: MainLayout,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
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
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if already {
                                return;
                            }
                            this.app
                                .update(cx, |app, cx| app.add_symbol(&hit_for_add, cx));
                        }))
                        .child(rows::identity(
                            name,
                            code,
                            Some(board),
                            rows::RowText::search(&layout),
                        ))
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
}
