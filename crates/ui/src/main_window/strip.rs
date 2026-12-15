//! The floating window's drag strip and its search overlay.
//!
//! There is no title bar any more: the strip is empty, and everything the
//! chrome used to do lives in the tray menu.

use super::MainWindow;
use crate::metrics::MainLayout;
use crate::theme;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::tag::Tag;
use gpui_kit::prelude::*;
use gpui_kit::*;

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
            // macOS drags through `start_window_move`; Windows has no
            // platform implementation of it and drags through this hit-test
            // area instead. Each platform ignores the other, and a view may
            // not branch on the target, so both are registered.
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
                    Tag::warning()
                        .xsmall()
                        .text_size(rems(layout.badge_rem))
                        .child(
                            theme::caption(cx.theme().muted_foreground, "模拟")
                                .text_size(rems(layout.badge_rem))
                                .text_color(cx.theme().warning_foreground),
                        ),
                )
            })
    }
}
