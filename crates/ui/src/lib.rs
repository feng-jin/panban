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

use std::borrow::Cow;

use gpui_kit::{App, AssetSource, SharedString, assets};

// The component bundle excludes these two toolbar glyphs. Embed just those
// additions, and let Kit supply the rest of its controls' assets as usual.
assets::icon_assets!(ToolbarIcons, [PanelTop, ChartLine]);

pub struct DesktopAssets;

impl AssetSource for DesktopAssets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<Cow<'static, [u8]>>> {
        if path == "panban-icon.png" {
            return Ok(Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icon-small.png"
            ))));
        }
        match ToolbarIcons.load(path)? {
            Some(icon) => Ok(Some(icon)),
            None => assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<SharedString>> {
        let mut icons = assets::Assets.list(path)?;
        icons.extend(ToolbarIcons.list(path)?);
        Ok(icons)
    }
}

/// Prepares global UI state. Must run after `gpui_kit::init`.
pub fn init(cx: &mut App) {
    theme::install(cx);
}
