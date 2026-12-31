//! Keep the picked-up stock identifiable, with the same data as its row.
use crate::{metrics::MainLayout, rows::QuoteRow};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_watchlist::Symbol;

#[derive(Clone)]
pub(super) struct WatchDrag {
    pub(super) symbol: Symbol,
    pub(super) quote: QuoteRow,
    pub(super) layout: MainLayout,
}

pub(super) struct DragPreview {
    pub(super) drag: WatchDrag,
    pub(super) style: panban_state::DisplayStyle,
}

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = self.drag.layout;
        div()
            .w(px(layout.preview_width))
            .h(px(layout.row))
            .flex()
            .items_center()
            .px(px(layout.row_pad))
            .rounded(cx.theme().radius)
            .bg(cx.theme().popover)
            .border_1()
            .border_color(cx.theme().border)
            .shadow_sm()
            .child(
                self.drag
                    .quote
                    .render(&self.drag.symbol.code, layout, self.style, cx),
            )
    }
}
