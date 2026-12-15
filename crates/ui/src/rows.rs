//! Row primitives shared by the watchlist and its drag preview.
//!
//! The two surfaces show the same two blocks — a name over its code/board and
//! a price over its change — with different type sizes. Keeping the blocks here
//! means a tweak to one shows up in the other instead of drifting.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_core::Direction;

use crate::metrics::MainLayout;
use crate::theme;

/// Type sizes and micro-spacing for one row rendering.
#[derive(Clone, Copy)]
pub struct RowText {
    pub name: f32,
    pub secondary: f32,
    pub board: f32,
    pub name_weight: FontWeight,
    pub gap: f32,
    pub inner_gap: f32,
    // All four are rem multipliers, so the profile and the framework's scale
    // speak the same unit.
}

impl RowText {
    /// The floating watchlist's rows.
    pub fn from_layout(layout: &MainLayout) -> Self {
        Self {
            name: layout.list_rem,
            secondary: layout.secondary_rem,
            board: layout.board_rem,
            name_weight: FontWeight::MEDIUM,
            gap: 0.125,
            inner_gap: 0.25,
        }
    }

    /// The card that follows the cursor while a row is dragged.
    pub fn preview(font: f32) -> Self {
        let secondary = font * 0.73;
        Self {
            name: font,
            secondary,
            board: secondary,
            name_weight: FontWeight::NORMAL,
            gap: 0.125,
            inner_gap: 0.25,
        }
    }
}

/// Name above code + board.
pub fn identity(
    cx: &App,
    name: impl Into<SharedString>,
    code: impl Into<SharedString>,
    board: Option<impl Into<SharedString>>,
    text: RowText,
) -> Div {
    let name: SharedString = name.into();
    let code: SharedString = code.into();
    let board: Option<SharedString> = board.map(Into::into);
    let mut meta = div()
        .flex()
        .items_center()
        .gap(rems(text.inner_gap))
        .child(theme::mono(code, cx.theme().muted_foreground).text_size(rems(text.secondary)));
    if let Some(board) = board {
        meta = meta
            .child(theme::caption(cx.theme().muted_foreground, board).text_size(rems(text.board)));
    }
    div()
        .flex()
        .flex_col()
        .gap(rems(text.gap))
        .child(
            theme::text(name)
                .text_size(rems(text.name))
                .font_weight(text.name_weight),
        )
        .child(meta)
}

/// Price above change, right aligned.
pub fn values(
    cx: &App,
    price: impl Into<SharedString>,
    change: impl Into<SharedString>,
    direction: Direction,
    style: panban_state::DisplayStyle,
    text: RowText,
) -> Div {
    let price: SharedString = price.into();
    let change: SharedString = change.into();
    let color = theme::change_color(cx, style, direction);
    div()
        .flex()
        .flex_col()
        .items_end()
        .gap(rems(text.gap))
        .child(
            theme::mono(price, theme::price_color(cx, style, direction)).text_size(rems(text.name)),
        )
        .child(theme::mono(change, color).text_size(rems(text.secondary)))
}
