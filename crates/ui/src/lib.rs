pub mod charts;
pub mod detail_window;
pub mod drag;
pub mod format;
pub mod main_window;
pub mod metrics;
pub mod rows;
pub mod search_window;
pub mod settings_window;
pub mod theme;
pub mod window_shell;

use gpui_kit::App;

/// Prepares global UI state. Must run after `gpui_kit::init`.
pub fn init(cx: &mut App) {
    theme::install(cx);
}
