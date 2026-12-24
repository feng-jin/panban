//! PanBan's theme: the only place a colour value is written down.
//!
//! The palette is installed into GPUI Kit's `Theme`, and every view reads it
//! back by semantic role — `cx.theme().foreground`, `cx.theme().border`,
//! `cx.theme().chart_bullish` — so changing the palette is one edit here
//! instead of a crawl through the windows. Roles the Kit does not define
//! (chart grid, crosshair, moving averages) are product tokens and are exposed
//! as the small reader functions at the bottom of this file.
//!
//! Values are written as `0xRRGGBBAA`, the format GPUI's `rgba()` takes.

use std::sync::{Arc, LazyLock};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme as _, Colorize, IconName, Sizable as _, Theme, ThemeMode};
use gpui_kit::*;
use panban_core::Direction;
use panban_state::DisplayStyle;

/// Solid panels keep quotes legible. Only the user's opacity setting lets the desktop through.
const PANEL: u32 = 0x1C1E22FF;
/// Floating menus sit above the glass surface.
const MENU: u32 = 0x27292EFF;
/// Amber wash behind warnings (click-through, hotkey failure) and status chips.
const WARN_TINT: u32 = 0xE8B15C1F;
const SURFACE: u32 = 0x27292EFF;
const SURFACE_HOVER: u32 = 0xFFFFFF14;
const HAIRLINE: u32 = 0xFFFFFF17;
const TEXT: u32 = 0xE2E4E8FF;
const TEXT_MUTED: u32 = 0xA0A6AFFF;
const ACCENT: u32 = 0x8EB9FFFF;
/// Selected row and toolbar background.
const ACCENT_TINT: u32 = 0x6BA5FF1E;
/// A-share convention: rising is red.
const UP: u32 = 0xF0564AFF;
/// A-share convention: falling is green.
const DOWN: u32 = 0x30C27CFF;
const WARN: u32 = 0xE8B15CFF;
/// Wash behind a success chip, the green counterpart of `WARN_TINT`.
const SUCCESS_TINT: u32 = 0x30C27C2E;
/// Chart grid and crosshair: neutrals with no Kit role of their own.
const GRID: u32 = 0xFFFFFF10;
const CROSSHAIR: u32 = 0xFFFFFF40;
/// Intraday average-price line.
const AVG_LINE: u32 = 0xE8C558FF;
/// Daily-K MA5, MA10, MA20 and MA60, matching the common desktop chart palette.
const MA_COLORS: [u32; 4] = [0x6E9EFFFF, AVG_LINE, 0xD685E8FF, 0x7DA95CFF];
const RADIUS_PANEL: f32 = 13.0;
const RADIUS_CONTROL: f32 = 8.0;

/// Use the UI font's tabular figures for quotes, times and codes.
static FIGURES: LazyLock<FontFeatures> =
    LazyLock::new(|| FontFeatures(Arc::new(vec![("tnum".into(), 1)])));

/// Install semantic colors at launch and on a system appearance change.
pub fn install(cx: &mut App) {
    let mode = ThemeMode::from(cx.window_appearance());
    Theme::change(mode, None, cx);
    let color = |dark, light| Hsla::from(rgba(if mode.is_dark() { dark } else { light }));
    Theme::update(cx, |theme| {
        theme.radius = px(RADIUS_CONTROL);
        theme.radius_lg = px(RADIUS_PANEL);
        theme.window_radius = px(crate::metrics::MainLayout::STANDARD.radius);
        theme.font_size = px(12.0);

        let accent = color(ACCENT, 0x2163BBFF);
        let control = color(0x4B8BF4FF, 0x397EE0FF);
        let track = color(0x36393FFF, 0xE6E8ECFF);
        theme.colors.primary = accent;
        theme.colors.primary_hover = accent.lighten(0.06);
        theme.colors.primary_active = accent.darken(0.06);
        theme.colors.primary_foreground = color(PANEL, 0xFFFFFFFF);
        theme.colors.button_primary = control;
        theme.colors.button_primary_hover = control.lighten(0.06);
        theme.colors.button_primary_active = control.darken(0.06);
        theme.colors.button_primary_foreground = Hsla::from(rgba(0xFFFFFFFF));
        theme.colors.accent = color(ACCENT_TINT, 0x336DC714);
        theme.colors.accent_foreground = color(TEXT, 0x23262BFF);
        theme.colors.background = color(PANEL, 0xF6F7F9FF);
        theme.colors.foreground = color(TEXT, 0x23262BFF);
        theme.colors.popover = color(MENU, 0xFFFFFFFF);
        theme.colors.popover_foreground = color(TEXT, 0x23262BFF);
        theme.colors.muted = color(SURFACE, 0xFFFFFFFF);
        theme.colors.muted_foreground = color(TEXT_MUTED, 0x626771FF);
        theme.colors.secondary = track;
        theme.colors.tab_bar_segmented = track;
        theme.colors.tab_active_foreground = theme.colors.foreground;
        theme.colors.switch = track;
        theme.colors.switch_thumb = Hsla::from(rgba(0xFFFFFFFF));
        theme.colors.slider_bar = control;
        theme.colors.slider_thumb = control;
        theme.colors.secondary_foreground = color(TEXT, 0x23262BFF);
        theme.colors.secondary_hover = color(SURFACE_HOVER, 0x1C305017);
        theme.colors.border = color(HAIRLINE, 0x131C3019);
        theme.colors.input = color(HAIRLINE, 0x131C3019);
        theme.colors.danger = color(UP, 0xC53636FF);
        theme.colors.danger_foreground = color(TEXT, 0x23262BFF);
        theme.colors.chart_bullish = color(UP, 0xC53636FF);
        theme.colors.chart_bearish = color(DOWN, 0x087A50FF);
        theme.colors.chart_grid = color(GRID, 0x1B2F4915);
        theme.colors.ring = accent;
        theme.colors.selection = accent.alpha(0.28);

        // The status families are washes with saturated text, which is how a
        // chip or a hint is drawn. Mapping them lets a Kit component (Tag,
        // Alert, Notification) inherit PanBan's palette instead of the Kit's
        // own dark theme.
        let warning = color(WARN_TINT, 0xAA6C1615);
        theme.colors.warning = warning;
        theme.colors.warning_hover = warning.lighten(0.05);
        theme.colors.warning_active = warning.darken(0.05);
        theme.colors.warning_foreground = color(WARN, 0x985B0AFF);

        let success = color(SUCCESS_TINT, 0x057E5117);
        theme.colors.success = success;
        theme.colors.success_hover = success.lighten(0.05);
        theme.colors.success_active = success.darken(0.05);
        theme.colors.success_foreground = color(DOWN, 0x087A50FF);

        // The caret in the palette's query field.
        theme.colors.caret = accent;
    });
}

pub fn watch_background(cx: &App) -> Hsla {
    Hsla::from(rgba(if cx.theme().is_dark() {
        0x1B1D21FF
    } else {
        0xFCFCFDFF
    }))
}

pub fn selected_segment(cx: &App) -> Hsla {
    Hsla::from(rgba(if cx.theme().is_dark() {
        0x555963FF
    } else {
        0xFFFFFFFF
    }))
}

/// Chart crosshair: a neutral a little stronger than the grid, which the Kit
/// has no role for.
pub fn crosshair(cx: &App) -> Hsla {
    Hsla::from(rgba(if cx.theme().is_dark() {
        CROSSHAIR
    } else {
        0x172D5166
    }))
}

/// The intraday average-price line, which the Kit has no role for.
pub fn avg_line(cx: &App) -> Hsla {
    Hsla::from(rgba(if cx.theme().is_dark() {
        AVG_LINE
    } else {
        0xA96C16FF
    }))
}

/// The daily-K moving-average series, in MA5/10/20/60 order.
pub fn ma_colors(cx: &App) -> [Hsla; 4] {
    let colors = if cx.theme().is_dark() {
        MA_COLORS
    } else {
        [0x4377CAFF, 0xA96C16FF, 0x9756ABFF, 0x557D33FF]
    };
    colors.map(|color| Hsla::from(rgba(color)))
}

/// The muted pair the discreet style uses: the A-share convention drained of
/// saturation, so the colour reads as a tint rather than a warning.
const UP_MUTED: u32 = 0xE2A09AFF;
const DOWN_MUTED: u32 = 0x83C4A3FF;

/// The colour a price change is painted with, under the chosen style.
///
/// Standard is the A-share convention at full strength; discreet keeps the hue
/// and drops the shout; minimal carries no hue at all, because the sign in the
/// text already says which way the price moved.
pub fn change_color(cx: &App, style: DisplayStyle, direction: Direction) -> Hsla {
    let theme = cx.theme();
    match move_tone(style, direction) {
        MoveTone::Up => theme.chart_bullish,
        MoveTone::Down => theme.chart_bearish,
        MoveTone::DiscreetUp => Hsla::from(rgba(if theme.is_dark() {
            UP_MUTED
        } else {
            0xA94F49FF
        })),
        MoveTone::DiscreetDown => Hsla::from(rgba(if theme.is_dark() {
            DOWN_MUTED
        } else {
            0x277352FF
        })),
        MoveTone::Muted => theme.muted_foreground,
    }
}

/// Colour for the price itself. Only the standard style colours it; the other
/// two keep the number neutral, which halves the coloured area on screen.
pub fn price_color(cx: &App, style: DisplayStyle, direction: Direction) -> Hsla {
    match style {
        DisplayStyle::Standard => change_color(cx, style, direction),
        _ => cx.theme().foreground,
    }
}

/// What a price move should be painted as, before it becomes a colour.
///
/// Kept separate from the palette so the rule can be tested without an app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MoveTone {
    Up,
    Down,
    DiscreetUp,
    DiscreetDown,
    Muted,
}

fn move_tone(style: DisplayStyle, direction: Direction) -> MoveTone {
    match (style, direction) {
        (DisplayStyle::Standard, Direction::Up) => MoveTone::Up,
        (DisplayStyle::Standard, Direction::Down) => MoveTone::Down,
        (DisplayStyle::Discreet, Direction::Up) => MoveTone::DiscreetUp,
        (DisplayStyle::Discreet, Direction::Down) => MoveTone::DiscreetDown,
        // Minimal has no hue at all, and a flat move never borrows one.
        (_, Direction::Flat) | (DisplayStyle::Minimal, _) => MoveTone::Muted,
    }
}

/// Text in PanBan's primary tone.
///
/// A `Label`, not a bare string child: plain text stays out of the
/// accessibility tree, a label carries its text as a `Label` node.
#[track_caller]
pub fn text(content: impl Into<SharedString>) -> Label {
    Label::new(content).id(caller_id()).line_height(phi())
}

/// Secondary labels: captions, units, hints. The tone is the caller's, so a
/// closure that has already read the theme does not capture the whole app.
#[track_caller]
pub fn caption(color: Hsla, content: impl Into<SharedString>) -> Label {
    Label::new(content)
        .id(caller_id())
        .line_height(phi())
        .text_color(color)
}

/// Equal digit advances keep changing prices aligned without widening punctuation.
#[track_caller]
pub fn digits(content: impl Into<SharedString>, color: Hsla) -> Label {
    caption(color, content).font_features(FIGURES.clone())
}

/// A label's identity in the accessibility tree.
///
/// `Label::new` names itself after the line that calls it. Inside these
/// helpers that line is the helper, so every label built here would share one
/// id and the a11y tree would drop all but the first. `#[track_caller]` on the
/// helper makes this the caller's line, which is what the label would have had
/// if it were built at the call site.
#[track_caller]
fn caller_id() -> String {
    let location = std::panic::Location::caller();
    format!("{}:{}", location.file(), location.line())
}

/// A compact icon button for windows that draw their own close control.
///
/// No tooltip: the Kit renders one as a popup window, and dismissing that popup
/// while the parent window is closing makes AppKit invalidate a touch-bar
/// observation twice and abort the process. The icon and the accessible name
/// carry the meaning instead.
pub fn close_button(id: &'static str) -> Button {
    Button::new(id)
        .ghost()
        .xsmall()
        .compact()
        .icon(IconName::Close)
        .size(px(22.0))
        .accessibility_label("关闭")
}

/// A labelled row with a control on the right. The label column flexes and
/// truncates so long copy can never push the control out of the panel.
pub fn setting_row(
    cx: &App,
    title: &'static str,
    subtitle: impl Into<SharedString>,
    control: impl IntoElement,
) -> impl IntoElement {
    div()
        // The row owns an id so the two labels inside it are distinct even
        // though one line builds every row.
        .id(title)
        .flex()
        .items_center()
        .gap_3()
        .min_h(px(48.))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(
                    text(title)
                        .text_size(px(12.))
                        .font_weight(FontWeight::NORMAL),
                )
                .child(
                    caption(cx.theme().muted_foreground, subtitle)
                        .text_size(px(10.5))
                        .truncate(),
                ),
        )
        .child(div().flex_shrink_0().child(control))
}

#[cfg(test)]
mod tests {
    // Explicit imports: `use super::*` would pull in gpui's own #[test] macro.
    use super::{MoveTone, move_tone};
    use panban_core::Direction;
    use panban_state::DisplayStyle;

    #[test]
    fn each_style_paints_the_same_move_differently() {
        // The standard style is the A-share convention at full strength.
        assert_eq!(
            move_tone(DisplayStyle::Standard, Direction::Up),
            MoveTone::Up
        );
        assert_eq!(
            move_tone(DisplayStyle::Standard, Direction::Down),
            MoveTone::Down
        );

        // The discreet style keeps the hue and drops the shout.
        assert_eq!(
            move_tone(DisplayStyle::Discreet, Direction::Up),
            MoveTone::DiscreetUp
        );
        assert_eq!(
            move_tone(DisplayStyle::Discreet, Direction::Down),
            MoveTone::DiscreetDown
        );

        // The minimal style has no hue: the sign is the only signal.
        assert_eq!(
            move_tone(DisplayStyle::Minimal, Direction::Up),
            MoveTone::Muted
        );
        assert_eq!(
            move_tone(DisplayStyle::Minimal, Direction::Down),
            MoveTone::Muted
        );
    }

    #[test]
    fn a_flat_move_never_borrows_a_direction_colour() {
        for style in DisplayStyle::ALL {
            assert_eq!(move_tone(style, Direction::Flat), MoveTone::Muted);
        }
    }
}
