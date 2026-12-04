//! The row menu: one destructive action, so it still fits this window.

use gpui_kit::prelude::*;
use gpui_kit::*;

use super::MainWindow;
use crate::metrics::MainLayout;
use crate::theme;

/// One item, one line: the menu is sized to the window it opens in.
const MENU_HEIGHT: f32 = 38.0;

impl MainWindow {
    pub(super) fn row_menu(
        &self,
        layout: MainLayout,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let menu = self.app.read(cx).row_menu.clone()?;
        let frame = self.app.read(cx).last_frame();
        let window_width = frame
            .map(|frame| frame.width as f32)
            .unwrap_or(layout.width);
        let window_height = frame
            .map(|frame| frame.height as f32)
            .unwrap_or(layout.window_height() as f32);
        let width = layout.menu_width * 0.72;
        let x = menu.x.min((window_width - width - 4.0).max(4.0));
        // Flip above the pointer when it would fall outside the window.
        let y = if menu.y + MENU_HEIGHT > window_height - 4.0 {
            (menu.y - MENU_HEIGHT).max(4.0)
        } else {
            menu.y
        };
        let symbol = menu.symbol.clone();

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
                        .w(px(width))
                        .p(px(layout.menu_pad))
                        .rounded(px(layout.row_radius + 1.0))
                        .bg(rgba(theme::MENU))
                        .border_1()
                        .border_color(rgba(theme::HAIRLINE))
                        .shadow_lg()
                        .child(
                            div()
                                .id("row-menu-remove")
                                .px(px(layout.menu_pad + 2.0))
                                .py(px(layout.menu_item_pad))
                                .rounded(px((layout.row_radius - 1.0).max(3.0)))
                                .text_size(px(layout.menu_font))
                                .text_color(rgba(theme::UP))
                                .cursor(CursorStyle::PointingHand)
                                .hover(|style| style.bg(rgba(theme::SURFACE_HOVER)))
                                .child("移除自选")
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.app
                                            .update(cx, |app, cx| app.remove_symbol(&symbol, cx));
                                        this.app.update(cx, |app, cx| app.close_row_menu(cx));
                                    }),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
}
