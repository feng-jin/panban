use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use tracing::{debug, warn};

use crate::hotkey::{Callback, Hotkey, HotkeyError, Key, Modifiers};

// Carbon's RegisterEventHotKey is still the only public API that registers a
// system-wide shortcut without asking for Accessibility permission, which a
// stock ticker widget has no business asking for.
#[repr(C)]
#[derive(Clone, Copy)]
struct EventHotKeyID {
    signature: u32,
    id: u32,
}

#[repr(C)]
struct EventTypeSpec {
    event_class: u32,
    event_kind: u32,
}

/// `'keyb'`
const K_EVENT_CLASS_KEYBOARD: u32 = 0x6B65_7962;
const K_EVENT_HOT_KEY_PRESSED: u32 = 5;
const NO_ERR: i32 = 0;
const HOTKEY_SIGNATURE: u32 = u32::from_be_bytes(*b"PNBN");

const OPTION_KEY: u32 = 1 << 11;
const SHIFT_KEY: u32 = 1 << 9;
const CONTROL_KEY: u32 = 1 << 12;

type EventHandlerProcPtr =
    Option<unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i32>;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> *mut c_void;
    fn InstallEventHandler(
        target: *mut c_void,
        handler: EventHandlerProcPtr,
        num_types: usize,
        types: *const EventTypeSpec,
        user_data: *mut c_void,
        out_ref: *mut *mut c_void,
    ) -> i32;
    // Note the real Carbon order: key code, then modifiers, then the ID.
    fn RegisterEventHotKey(
        key_code: u32,
        modifiers: u32,
        hotkey_id: EventHotKeyID,
        target: *mut c_void,
        options: u32,
        out_ref: *mut *mut c_void,
    ) -> i32;
    fn UnregisterEventHotKey(hotkey: *mut c_void) -> i32;
}

static CALLBACKS: Mutex<Vec<(u32, Callback)>> = Mutex::new(Vec::new());
static HANDLER_STATUS: OnceLock<i32> = OnceLock::new();
static NEXT_ID: AtomicU32 = AtomicU32::new(1);

unsafe extern "C" fn hotkey_pressed(
    _call_ref: *mut c_void,
    _event: *mut c_void,
    _user_data: *mut c_void,
) -> i32 {
    tracing::debug!("carbon hotkey event received");
    match CALLBACKS.lock() {
        Ok(callbacks) => {
            for (_, callback) in callbacks.iter() {
                callback();
            }
        }
        Err(poisoned) => {
            for (_, callback) in poisoned.into_inner().iter() {
                callback();
            }
        }
    }
    NO_ERR
}

fn install_handler() -> Result<(), HotkeyError> {
    // Cache the status, not just "already attempted": a failed install must be
    // reported again on the next registration instead of looking successful.
    let status = *HANDLER_STATUS.get_or_init(|| {
        let types = EventTypeSpec {
            event_class: K_EVENT_CLASS_KEYBOARD,
            event_kind: K_EVENT_HOT_KEY_PRESSED,
        };
        let mut handler_ref: *mut c_void = std::ptr::null_mut();
        let status = unsafe {
            InstallEventHandler(
                GetApplicationEventTarget(),
                Some(hotkey_pressed),
                1,
                &types,
                std::ptr::null_mut(),
                &mut handler_ref,
            )
        };
        tracing::debug!(status, "carbon hotkey handler installed");
        status
    });
    if status != NO_ERR {
        return Err(HotkeyError::Unavailable(format!(
            "InstallEventHandler returned {status}"
        )));
    }
    Ok(())
}

fn carbon_modifiers(modifiers: Modifiers) -> u32 {
    match modifiers {
        Modifiers::OptionShift => OPTION_KEY | SHIFT_KEY,
        Modifiers::ControlAlt => CONTROL_KEY | OPTION_KEY,
    }
}

fn carbon_key_code(key: Key) -> u32 {
    // Carbon virtual key codes (kVK_*).
    match key {
        Key::Space => 49,
        Key::P => 35,
        Key::K => 40,
        Key::Slash => 44,
    }
}

pub struct HotkeyRegistration {
    hotkey_ref: *mut c_void,
    id: u32,
}

pub fn register(hotkey: Hotkey, callback: Callback) -> Result<HotkeyRegistration, HotkeyError> {
    install_handler()?;

    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let mut hotkey_ref: *mut c_void = std::ptr::null_mut();
    let status = unsafe {
        RegisterEventHotKey(
            carbon_key_code(hotkey.key),
            carbon_modifiers(hotkey.modifiers),
            EventHotKeyID {
                signature: HOTKEY_SIGNATURE,
                id,
            },
            GetApplicationEventTarget(),
            0,
            &mut hotkey_ref,
        )
    };
    if status != NO_ERR {
        return Err(HotkeyError::Rejected {
            hotkey,
            code: status,
        });
    }

    match CALLBACKS.lock() {
        Ok(mut callbacks) => callbacks.push((id, callback)),
        Err(poisoned) => poisoned.into_inner().push((id, callback)),
    }
    debug!(%hotkey, "registered global hotkey");

    Ok(HotkeyRegistration { hotkey_ref, id })
}

impl HotkeyRegistration {
    pub fn unregister(&mut self) {
        if self.hotkey_ref.is_null() {
            return;
        }
        let status = unsafe { UnregisterEventHotKey(self.hotkey_ref) };
        if status != NO_ERR {
            warn!(status, "UnregisterEventHotKey failed");
        }
        self.hotkey_ref = std::ptr::null_mut();
        if let Ok(mut callbacks) = CALLBACKS.lock() {
            // Remove this registration's callback, not whichever entry happens
            // to be last: re-registration order is not guaranteed.
            callbacks.retain(|(callback_id, _)| *callback_id != self.id);
        }
    }
}
