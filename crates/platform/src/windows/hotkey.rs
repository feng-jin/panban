use std::sync::Mutex;
use std::sync::mpsc;

use tracing::debug;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_SHIFT, RegisterHotKey, UnregisterHotKey,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, HWND_MESSAGE, MSG, PM_NOREMOVE,
    PeekMessageW, PostThreadMessageW, RegisterClassW, TranslateMessage, WM_HOTKEY, WM_QUIT,
    WNDCLASSW,
};

use crate::hotkey::{Callback, Hotkey, HotkeyError, Key, Modifiers};

const HOTKEY_ID: i32 = 1;
const CLASS_NAME: &[u16] = &[
    b'P' as u16,
    b'a' as u16,
    b'n' as u16,
    b'B' as u16,
    b'a' as u16,
    b'n' as u16,
    b'H' as u16,
    b'o' as u16,
    b't' as u16,
    b'k' as u16,
    b'e' as u16,
    b'y' as u16,
    0,
];

static CALLBACKS: Mutex<Vec<Callback>> = Mutex::new(Vec::new());

unsafe extern "system" fn hotkey_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_HOTKEY {
        match CALLBACKS.lock() {
            Ok(callbacks) => {
                for callback in callbacks.iter() {
                    callback();
                }
            }
            Err(poisoned) => {
                for callback in poisoned.into_inner().iter() {
                    callback();
                }
            }
        }
        return 0;
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

fn modifiers(modifiers: Modifiers) -> u32 {
    match modifiers {
        Modifiers::OptionShift => MOD_CONTROL | MOD_SHIFT,
        Modifiers::ControlAlt => MOD_CONTROL | MOD_ALT,
    }
}

fn virtual_key(key: Key) -> u32 {
    match key {
        // VK_SPACE
        Key::Space => 0x20,
        // 'P'
        Key::P => 0x50,
        // 'K'
        Key::K => 0x4B,
        // VK_OEM_2
        Key::Slash => 0xBF,
    }
}

pub struct HotkeyRegistration {
    thread_id: u32,
    hwnd: isize,
    thread: Option<std::thread::JoinHandle<()>>,
}

pub fn register(hotkey: Hotkey, callback: Callback) -> Result<HotkeyRegistration, HotkeyError> {
    let (ready_tx, ready_rx) = mpsc::channel::<(isize, u32, bool, u32)>();
    let mods = modifiers(hotkey.modifiers);
    let vk = virtual_key(hotkey.key);

    let thread = std::thread::Builder::new()
        .name("panban-hotkey".into())
        .spawn(move || {
            // Creating the queue first makes the unregister path (a posted
            // WM_QUIT) and GetMessage work.
            let mut msg: MSG = unsafe { std::mem::zeroed() };
            unsafe { PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE) };
            let thread_id = unsafe { GetCurrentThreadId() };

            let instance = unsafe { GetModuleHandleW(std::ptr::null()) };
            let window_class = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(hotkey_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: instance,
                hIcon: std::ptr::null_mut(),
                hCursor: std::ptr::null_mut(),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: CLASS_NAME.as_ptr(),
            };
            unsafe { RegisterClassW(&window_class) };

            let title: &[u16] = &[
                b'P' as u16,
                b'a' as u16,
                b'n' as u16,
                b'B' as u16,
                b'a' as u16,
                b'n' as u16,
                0,
            ];
            let hwnd = unsafe {
                CreateWindowExW(
                    0,
                    CLASS_NAME.as_ptr(),
                    title.as_ptr(),
                    0,
                    0,
                    0,
                    0,
                    0,
                    HWND_MESSAGE,
                    std::ptr::null_mut(),
                    instance,
                    std::ptr::null(),
                )
            };

            if hwnd.is_null() {
                let error = unsafe { windows_sys::Win32::Foundation::GetLastError() };
                let _ = ready_tx.send((0, thread_id, false, error));
                return;
            }

            let registered = unsafe { RegisterHotKey(hwnd, HOTKEY_ID, mods, vk) } != 0;
            let error = unsafe { windows_sys::Win32::Foundation::GetLastError() };
            let _ = ready_tx.send((hwnd as isize, thread_id, registered, error));
            if !registered {
                return;
            }

            match CALLBACKS.lock() {
                Ok(mut callbacks) => callbacks.push(callback),
                Err(poisoned) => poisoned.into_inner().push(callback),
            }

            loop {
                let mut msg: MSG = unsafe { std::mem::zeroed() };
                let result = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
                if result == 0 || result == -1 || msg.message == WM_QUIT {
                    break;
                }
                unsafe {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }

            unsafe { UnregisterHotKey(hwnd, HOTKEY_ID) };
            if let Ok(mut callbacks) = CALLBACKS.lock() {
                callbacks.clear();
            }
        })
        .map_err(|error| HotkeyError::Unavailable(error.to_string()))?;

    let (hwnd, thread_id, registered, error) = ready_rx
        .recv()
        .map_err(|error| HotkeyError::Unavailable(error.to_string()))?;
    if !registered {
        let _ = thread.join();
        return Err(HotkeyError::Rejected {
            hotkey,
            code: error as i32,
        });
    }
    debug!(%hotkey, "registered global hotkey");

    Ok(HotkeyRegistration {
        thread_id,
        hwnd,
        thread: Some(thread),
    })
}

impl HotkeyRegistration {
    pub fn unregister(&mut self) {
        if self.hwnd == 0 {
            return;
        }
        // The registering thread owns the hotkey and unregisters it before it
        // exits. Posting WM_QUIT and joining guarantees that cleanup has run
        // before the handle is dropped.
        unsafe {
            PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0);
        }
        self.hwnd = 0;
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            tracing::warn!("the global-hotkey thread panicked");
        }
    }
}
