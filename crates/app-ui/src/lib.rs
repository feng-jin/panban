pub mod hover_window;
pub mod theme;

use gpui_kit::App;

/// Prepares global UI state. Must run after `gpui_kit::init`.
pub fn init(cx: &mut App) {
    theme::install(cx);
}
