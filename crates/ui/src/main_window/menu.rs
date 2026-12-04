//! The two context menus: one for a stock, one for the widget.
//!
//! A row's menu only ever talks about that stock and the list; the window menu
//! only ever talks about the widget itself. They stay separate because this
//! window is 129 points tall - one menu holding both would not fit.

use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_state::ContextMenu;
use panban_watchlist::Symbol;

use super::MainWindow;
use crate::metrics::MainLayout;
use crate::theme;

impl MainWindow {
    /// The menu for whatever was right-clicked, if anything was.
    pub(super) fn context_menu(
        &self,
        layout: MainLayout,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let menu = self.app.read(cx).menu.clone()?;
        let (x, y) = menu.position();
        let frame = self.app.read(cx).last_frame();
        let window_width = frame
            .map(|frame| frame.width as f32)
            .unwrap_or(layout.width);
        let window_height = frame
            .map(|frame| frame.height as f32)
            .unwrap_or(layout.window_height() as f32);
        let height = match menu {
            ContextMenu::Stock { .. } => layout.menu_height,
            ContextMenu::Window { .. } => layout.menu_short_height,
        };
        let x = x.min((window_width - layout.menu_width - 4.0).max(4.0));
        // Flip above the pointer when the menu would fall outside the window.
        let y = if y + height > window_height - 4.0 {
            (y - height).max(4.0)
        } else {
            y
        };

        let items = match menu {
            ContextMenu::Stock { symbol, .. } => self.stock_menu(symbol, layout, cx),
            ContextMenu::Window { .. } => self.window_menu(layout, cx),
        };

        Some(
            div()
                .absolute()
                .inset_0()
                .child(div().id("menu-dismiss").absolute().inset_0().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.app.update(cx, |app, cx| app.close_menu(cx));
                    }),
                ))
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
                        .children(items),
                )
                .into_any_element(),
        )
    }

    /// Actions about one stock: open it, move it, drop it.
    fn stock_menu(
        &self,
        symbol: Symbol,
        layout: MainLayout,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let open = {
            let symbol = symbol.clone();
            move |this: &mut Self, cx: &mut Context<Self>| {
                this.app
                    .update(cx, |app, cx| app.open_detached(symbol.clone(), cx));
                if let Err(error) = crate::detail_window::show(this.app.clone(), cx) {
                    tracing::warn!(%error, "failed to open detail window");
                }
            }
        };
        let up = {
            let symbol = symbol.clone();
            move |this: &mut Self, cx: &mut Context<Self>| {
                this.app
                    .update(cx, |app, cx| app.move_symbol(&symbol, -1, cx));
            }
        };
        let down = {
            let symbol = symbol.clone();
            move |this: &mut Self, cx: &mut Context<Self>| {
                this.app
                    .update(cx, |app, cx| app.move_symbol(&symbol, 1, cx));
            }
        };
        let remove = move |this: &mut Self, cx: &mut Context<Self>| {
            this.app
                .update(cx, |app, cx| app.remove_symbol(&symbol, cx));
        };

        // No title row: the menu opens on the row it belongs to, and in a
        // 129-point window a title is the difference between fitting and being
        // clipped at the bottom edge.
        vec![
            self.menu_item("menu-open", "独立窗口打开", layout, open, cx),
            self.menu_item("menu-up", "上移", layout, up, cx),
            self.menu_item("menu-down", "下移", layout, down, cx),
            Self::menu_separator(),
            self.menu_danger("menu-remove", "删除自选", layout, remove, cx),
        ]
    }

    /// Actions about the widget: add, configure, hide. The same three live in
    /// the tray, which is where you reach them while the window is hidden.
    fn window_menu(&self, layout: MainLayout, cx: &mut Context<Self>) -> Vec<AnyElement> {
        vec![
            self.menu_item(
                "menu-add",
                "添加自选…",
                layout,
                |this, cx| {
                    this.app.update(cx, |app, cx| app.open_search(cx));
                },
                cx,
            ),
            Self::menu_separator(),
            self.menu_item(
                "menu-settings",
                "设置…",
                layout,
                |this, cx| {
                    this.app.update(cx, |app, cx| app.close_menu(cx));
                    if let Err(error) = crate::settings_window::show(this.app.clone(), cx) {
                        tracing::warn!(%error, "failed to open settings window");
                    }
                },
                cx,
            ),
            self.menu_item(
                "menu-hide",
                "隐藏悬浮窗",
                layout,
                |this, cx| {
                    this.app.update(cx, |app, _| app.hide_main_window());
                },
                cx,
            ),
        ]
    }

    fn menu_item(
        &self,
        id: &'static str,
        label: &'static str,
        layout: MainLayout,
        handler: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let item = div()
            .id(id)
            .px(px(layout.menu_pad + 2.0))
            .py(px(layout.menu_item_pad))
            .rounded(px((layout.row_radius - 1.0).max(3.0)))
            .text_size(px(layout.menu_font))
            .text_color(rgba(theme::TEXT))
            .cursor(CursorStyle::PointingHand)
            .hover(|style| style.bg(rgba(theme::SURFACE_HOVER)))
            .child(label);
        item.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                handler(this, cx);
            }),
        )
        .into_any_element()
    }

    /// The one action that cannot be undone gets its own colour.
    fn menu_danger(
        &self,
        id: &'static str,
        label: &'static str,
        layout: MainLayout,
        handler: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let item = div()
            .id(id)
            .px(px(layout.menu_pad + 2.0))
            .py(px(layout.menu_item_pad))
            .rounded(px((layout.row_radius - 1.0).max(3.0)))
            .text_size(px(layout.menu_font))
            .text_color(rgba(theme::UP))
            .cursor(CursorStyle::PointingHand)
            .hover(|style| style.bg(rgba(theme::SURFACE_HOVER)))
            .child(label);
        item.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                handler(this, cx);
            }),
        )
        .into_any_element()
    }

    fn menu_separator() -> AnyElement {
        div()
            .mx(px(3.0))
            .my(px(3.0))
            .h(px(1.0))
            .bg(rgba(theme::HAIRLINE))
            .into_any_element()
    }
}
