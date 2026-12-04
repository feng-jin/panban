//! The right-click menu on a watchlist row.

use gpui_kit::prelude::*;
use gpui_kit::*;

use super::MainWindow;
use crate::metrics::MainLayout;
use crate::theme;

impl MainWindow {
    pub(super) fn row_menu(
        &self,
        layout: MainLayout,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let menu = self.app.read(cx).row_menu.clone()?;
        let symbol = menu.symbol.clone();
        let name = self
            .app
            .read(cx)
            .watchlist
            .get(&symbol)
            .map(|item| item.name.clone())
            .unwrap_or_else(|| symbol.code.clone());
        let frame = self.app.read(cx).last_frame();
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
                            // The window has no buttons, so the menu that a
                            // right-click already opens is where "add" belongs:
                            // no trip to the menu bar for the common case.
                            div()
                                .id("menu-add")
                                .px(px(layout.menu_pad + 2.0))
                                .py(px(layout.menu_item_pad))
                                .rounded(px((layout.row_radius - 1.0).max(3.0)))
                                .text_size(px(layout.menu_font))
                                .text_color(rgba(theme::TEXT))
                                .cursor(CursorStyle::PointingHand)
                                .hover(|style| style.bg(rgba(theme::SURFACE_HOVER)))
                                .child("添加自选…")
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.app.update(cx, |app, cx| app.open_search(cx));
                                    }),
                                ),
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
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.app.update(cx, |app, cx| {
                                            app.remove_symbol(&remove_symbol, cx)
                                        });
                                    }),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
}
