use thiserror::Error;

#[derive(Debug, Error)]
pub enum TrayError {
    #[error("the tray entry is only available on the main thread")]
    NotMainThread,
    #[error("the system tray is unavailable: {0}")]
    Unavailable(String),
}

/// A menu-bar (macOS) or notification-area (Windows) entry that mirrors the
/// window actions users need when the window itself is hidden or click-through.
///
/// The menu always offers show/hide, "restore interaction" and quit, so a
/// click-through window can never trap the user.
pub struct TrayHandle {
    // Kept alive for as long as the application holds the tray entry.
    _inner: imp::TrayRegistration,
}

impl TrayHandle {
    pub fn install() -> Result<Self, TrayError> {
        Ok(Self {
            _inner: imp::install()?,
        })
    }
}

#[cfg(target_os = "macos")]
use crate::macos::tray as imp;

#[cfg(target_os = "windows")]
use crate::windows::tray as imp;
