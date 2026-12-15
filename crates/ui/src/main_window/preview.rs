//! The card that follows the cursor while a row is dragged.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_core::Direction;
use panban_watchlist::Symbol;
use std::time::Duration;

use crate::{rows, theme};

/// Payload carried by a watchlist row drag. The move resolves the current
/// position by symbol, so a quote-driven re-render during the drag cannot
/// stale it.
#[derive(Clone)]
pub(super) struct WatchDrag {
    pub(super) symbol: Symbol,
    pub(super) name: String,
    pub(super) price: String,
    pub(super) change: String,
    pub(super) direction: Direction,
}

/// The small card that follows the cursor while a row is dragged.
pub(super) struct DragPreview {
    pub(super) name: String,
    pub(super) code: String,
    pub(super) price: String,
    pub(super) change: String,
    pub(super) direction: Direction,
    pub(super) style: panban_state::DisplayStyle,
    pub(super) font_size: f32,
    pub(super) width: f32,
}

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let color = theme::change_color(cx, self.style, self.direction);
        let font = self.font_size;
        let text = rows::RowText::preview(font);
        div()
            .w(px(self.width))
            .flex()
            .items_center()
            .gap(px(8.0))
            .px(px((self.font_size * 0.8).max(8.0)))
            .py(px((self.font_size * 0.58).max(5.0)))
            .rounded(cx.theme().radius)
            .bg(cx.theme().popover)
            .border_1()
            .border_color(cx.theme().primary)
            .shadow_lg()
            .child(div().w(px(3.0)).h(px(28.0)).rounded_full().bg(color))
            .child(div().flex_1().child(rows::identity(
                cx,
                self.name.clone(),
                self.code.clone(),
                None::<SharedString>,
                text,
            )))
            .child(rows::values(
                cx,
                self.price.clone(),
                self.change.clone(),
                self.direction,
                self.style,
                text,
            ))
            // A short fade-in makes the card feel picked up rather than
            // teleported under the cursor.
            .with_animation(
                "watch-drag-preview",
                Animation::new(Duration::from_millis(120)).with_easing(ease_out_quint()),
                |preview, delta| preview.opacity(delta),
            )
    }
}
