//! Actions requested by native UI (tray menu, global hotkey) and consumed by the
//! UI layer on its next frame.
//!
//! Native callbacks run on the main thread on macOS but on a helper thread on
//! Windows, and GPUI owns its own event loop, so we never touch application
//! state from a native callback. Callbacks append to this queue; the UI drains
//! it from a task running on GPUI's foreground executor.

use std::sync::Mutex;

use tracing::warn;

/// Semantic keys the platform layer recognises. UI decides what they mean.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppKey {
    Escape,
    Enter,
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseKind {
    Down,
    Drag,
    Up,
}

/// Pointer position in window coordinates (top-left origin).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MouseEvent {
    pub kind: MouseKind,
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PlatformEvent {
    /// A key pressed while one of our windows had focus.
    Key(AppKey),
    /// Raw pointer activity, used for list drag-reordering.
    Mouse(MouseEvent),
    /// The global hotkey was pressed: turn click-through off so the user can
    /// interact with the window again.
    RestoreInteraction,
    /// Tray asked for the main window.
    ShowMainWindow,
    /// Tray asked to hide the main window.
    HideMainWindow,
    /// Tray asked to quit the application.
    Quit,
}

static QUEUE: Mutex<Vec<PlatformEvent>> = Mutex::new(Vec::new());

pub fn push(event: PlatformEvent) {
    match QUEUE.lock() {
        Ok(mut queue) => queue.push(event),
        Err(poisoned) => {
            // A panic in a previous consumer must not silently drop UI actions.
            poisoned.into_inner().push(event);
            warn!("platform event queue was poisoned; recovered");
        }
    }
}

/// Takes every pending event in arrival order.
pub fn drain() -> Vec<PlatformEvent> {
    match QUEUE.lock() {
        Ok(mut queue) => std::mem::take(&mut *queue),
        Err(poisoned) => std::mem::take(&mut *poisoned.into_inner()),
    }
}
