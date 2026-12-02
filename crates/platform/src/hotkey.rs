use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modifiers {
    /// ⌥⇧ on macOS, Ctrl+Shift on Windows.
    OptionShift,
    /// ⌃⌥ on macOS, Ctrl+Alt on Windows.
    ControlAlt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Space,
    P,
    K,
    Slash,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hotkey {
    pub modifiers: Modifiers,
    pub key: Key,
}

impl Hotkey {
    pub const fn new(modifiers: Modifiers, key: Key) -> Self {
        Self { modifiers, key }
    }
}

impl Default for Hotkey {
    fn default() -> Self {
        #[cfg(target_os = "macos")]
        let modifiers = Modifiers::OptionShift;
        #[cfg(target_os = "windows")]
        let modifiers = Modifiers::OptionShift;
        Self::new(modifiers, Key::Space)
    }
}

impl std::fmt::Display for Hotkey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let modifiers = match self.modifiers {
            Modifiers::OptionShift => {
                if cfg!(target_os = "macos") {
                    "⌥ + ⇧"
                } else {
                    "Ctrl + Shift"
                }
            }
            Modifiers::ControlAlt => {
                if cfg!(target_os = "macos") {
                    "⌃ + ⌥"
                } else {
                    "Ctrl + Alt"
                }
            }
        };
        let key = match self.key {
            Key::Space => "Space",
            Key::P => "P",
            Key::K => "K",
            Key::Slash => "/",
        };
        write!(f, "{modifiers} + {key}")
    }
}

#[derive(Debug, Error)]
pub enum HotkeyError {
    #[error("the operating system refused the hotkey {hotkey} (code {code})")]
    Rejected { hotkey: Hotkey, code: i32 },
    #[error("global hotkeys are only available on the main thread")]
    NotMainThread,
    #[error("global hotkey support failed to initialise: {0}")]
    Unavailable(String),
}

/// Keeps a global hotkey registered; dropping it unregisters.
pub struct HotkeyHandle {
    inner: imp::HotkeyRegistration,
}

impl HotkeyHandle {
    /// `callback` may run on a helper thread (Windows) and must be
    /// thread-safe; it should only enqueue work.
    pub fn register(
        hotkey: Hotkey,
        callback: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self, HotkeyError> {
        Ok(Self {
            inner: imp::register(hotkey, Box::new(callback))?,
        })
    }
}

impl Drop for HotkeyHandle {
    fn drop(&mut self) {
        self.inner.unregister();
    }
}

#[cfg(target_os = "macos")]
use crate::macos::hotkey as imp;

#[cfg(target_os = "windows")]
use crate::windows::hotkey as imp;

pub(crate) type Callback = Box<dyn Fn() + Send + Sync>;
