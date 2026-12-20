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

use std::sync::OnceLock;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme as _, Colorize, IconName, Sizable as _, Theme, ThemeMode};
use gpui_kit::*;
use panban_core::Direction;
use panban_state::DisplayStyle;

/// Panel surface. Alpha is deliberate: the window itself is transparent so the
/// desktop shows through the glass. This is the theme's `background` role.
const PANEL: u32 = 0x15171CFA;
/// Floating menus sit above the glass surface.
const MENU: u32 = 0x1E2129FA;
/// Amber wash behind warnings (click-through, hotkey failure) and status chips.
const WARN_TINT: u32 = 0xE8B15C1F;
const SURFACE: u32 = 0xFFFFFF0A;
const SURFACE_HOVER: u32 = 0xFFFFFF14;
const HAIRLINE: u32 = 0xFFFFFF14;
const TEXT: u32 = 0xEDEFF3FF;
const TEXT_MUTED: u32 = 0x8C93A0FF;
const ACCENT: u32 = 0x6F87F5FF;
/// Accent at 18%: the background of a selected row, quiet enough to sit under
/// text and strong enough to differ from a plain hover.
const ACCENT_TINT: u32 = 0x6F87F52E;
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
const RADIUS_PANEL: f32 = 14.0;
const RADIUS_CONTROL: f32 = 8.0;

/// GPUI Kit picks the right monospace family per platform (Menlo on macOS,
/// Consolas on Windows). Cache it so the price columns do not hard-code Menlo
/// and silently fall back on Windows.
static MONO_FAMILY: OnceLock<SharedString> = OnceLock::new();

/// Installs PanBan's palette into the Kit's theme. Every window is rendered
/// after this runs, so the roles are resolved once per process.
pub fn install(cx: &mut App) {
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |theme| {
        theme.radius = px(RADIUS_CONTROL);
        theme.radius_lg = px(RADIUS_PANEL);
        theme.font_size = px(12.0);

        let accent = Hsla::from(rgba(ACCENT));
        theme.colors.primary = accent;
        theme.colors.primary_hover = accent.lighten(0.06);
        theme.colors.primary_active = accent.darken(0.06);
        theme.colors.primary_foreground = Hsla::from(rgba(0xFFFFFFFF));
        theme.colors.button_primary = accent;
        theme.colors.button_primary_hover = accent.lighten(0.06);
        theme.colors.button_primary_active = accent.darken(0.06);
        theme.colors.button_primary_foreground = Hsla::from(rgba(0xFFFFFFFF));
        theme.colors.accent = Hsla::from(rgba(ACCENT_TINT));
        theme.colors.accent_foreground = Hsla::from(rgba(TEXT));
        theme.colors.background = Hsla::from(rgba(PANEL));
        theme.colors.foreground = Hsla::from(rgba(TEXT));
        theme.colors.popover = Hsla::from(rgba(MENU));
        theme.colors.popover_foreground = Hsla::from(rgba(TEXT));
        theme.colors.muted = Hsla::from(rgba(SURFACE));
        theme.colors.muted_foreground = Hsla::from(rgba(TEXT_MUTED));
        theme.colors.secondary = Hsla::from(rgba(SURFACE));
        theme.colors.secondary_foreground = Hsla::from(rgba(TEXT));
        theme.colors.secondary_hover = Hsla::from(rgba(SURFACE_HOVER));
        theme.colors.border = Hsla::from(rgba(HAIRLINE));
        theme.colors.input = Hsla::from(rgba(HAIRLINE));
        theme.colors.danger = Hsla::from(rgba(UP));
        theme.colors.danger_foreground = Hsla::from(rgba(TEXT));
        theme.colors.chart_bullish = Hsla::from(rgba(UP));
        theme.colors.chart_bearish = Hsla::from(rgba(DOWN));
        theme.colors.chart_grid = Hsla::from(rgba(GRID));
        theme.colors.ring = accent;
        theme.colors.selection = accent.alpha(0.28);

        // The status families are washes with saturated text, which is how a
        // chip or a hint is drawn. Mapping them lets a Kit component (Tag,
        // Alert, Notification) inherit PanBan's palette instead of the Kit's
        // own dark theme.
        let warning = Hsla::from(rgba(WARN_TINT));
        theme.colors.warning = warning;
        theme.colors.warning_hover = warning.lighten(0.05);
        theme.colors.warning_active = warning.darken(0.05);
        theme.colors.warning_foreground = Hsla::from(rgba(WARN));

        let success = Hsla::from(rgba(SUCCESS_TINT));
        theme.colors.success = success;
        theme.colors.success_hover = success.lighten(0.05);
        theme.colors.success_active = success.darken(0.05);
        theme.colors.success_foreground = Hsla::from(rgba(DOWN));

        // The caret in the palette's query field.
        theme.colors.caret = accent;
    });
    let _ = MONO_FAMILY.set(Theme::global(cx).mono_font_family.clone());
}

/// Chart crosshair: a neutral a little stronger than the grid, which the Kit
/// has no role for.
pub fn crosshair() -> Hsla {
    Hsla::from(rgba(CROSSHAIR))
}

/// The intraday average-price line, which the Kit has no role for.
pub fn avg_line() -> Hsla {
    Hsla::from(rgba(AVG_LINE))
}

/// The daily-K moving-average series, in MA5/10/20/60 order.
pub fn ma_colors() -> [Hsla; 4] {
    MA_COLORS.map(|color| Hsla::from(rgba(color)))
}

/// The muted pair the discreet style uses: the A-share convention drained of
/// saturation, so the colour reads as a tint rather than a warning.
const UP_MUTED: u32 = 0xC9736BFF;
const DOWN_MUTED: u32 = 0x6FA98BFF;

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
        MoveTone::DiscreetUp => Hsla::from(rgba(UP_MUTED)),
        MoveTone::DiscreetDown => Hsla::from(rgba(DOWN_MUTED)),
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
/// accessibility tree, a label carries its text as a `Label` node. The size is
/// the caller's `.text_xs()` / `.text_sm()` / `.text_base()` / … so it comes
/// from the framework's rem scale, and a change to the base font scales it.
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

/// Monospaced digits so prices line up between rows and do not jitter while
/// quotes refresh. The colour is the caller's, read from the theme by role.
#[track_caller]
pub fn mono(content: impl Into<SharedString>, color: Hsla) -> Label {
    let family = MONO_FAMILY
        .get()
        .cloned()
        .unwrap_or_else(|| SharedString::from("monospace"));
    Label::new(content)
        .id(caller_id())
        .font_family(family)
        .line_height(phi())
        .text_color(color)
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
        .py_2()
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(text(title).text_sm().font_weight(FontWeight::NORMAL))
                .child(
                    caption(cx.theme().muted_foreground, subtitle)
                        .text_xs()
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
