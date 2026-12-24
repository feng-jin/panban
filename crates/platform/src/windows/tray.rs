use std::sync::mpsc;

use tracing::{debug, warn};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu,
    DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, GetSystemMetrics, IDI_APPLICATION,
    IMAGE_ICON, LR_MONOCHROME, LoadIconW, LoadImageW, MF_CHECKED, MF_GRAYED, MF_SEPARATOR,
    MF_STRING, MSG, PM_NOREMOVE, PeekMessageW, PostMessageW, PostQuitMessage, RegisterClassW,
    SM_CXSMICON, SetForegroundWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD,
    TrackPopupMenu, TranslateMessage, WM_APP, WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONUP, WM_NULL,
    WM_RBUTTONUP, WNDCLASSW,
};

use crate::events::{PlatformEvent, push};
use crate::tray::{self, TrayError};

const WM_TRAYICON: u32 = WM_APP + 1;
/// Resource id build.rs gives `assets/icon.ico` (winresource's default).
const APP_ICON_RESOURCE: usize = 1;
const CLASS_NAME: &[u16] = &[
    b'P' as u16,
    b'a' as u16,
    b'n' as u16,
    b'B' as u16,
    b'a' as u16,
    b'n' as u16,
    b'T' as u16,
    b'r' as u16,
    b'a' as u16,
    b'y' as u16,
    0,
];

const CMD_TOGGLE_WINDOW: usize = 1;
const CMD_ALWAYS_ON_TOP: usize = 2;
const CMD_PASSTHROUGH: usize = 3;
const CMD_LOCKED: usize = 4;
const CMD_SETTINGS: usize = 5;
const CMD_UPDATE: usize = 6;
const CMD_QUIT: usize = 7;
const CMD_SEARCH: usize = 8;
/// Not a command: marks a separator in the builder below.
const CMD_SEPARATOR: usize = 0;
const CMD_RESTORE: usize = 9;
const CMD_SUMMARY: usize = 10;

fn wide(text: &str, buffer: &mut [u16]) {
    let mut count = 0;
    for unit in text.encode_utf16() {
        if count + 1 >= buffer.len() {
            break;
        }
        buffer[count] = unit;
        count += 1;
    }
    buffer[count] = 0;
}

unsafe fn show_menu(hwnd: HWND) {
    let menu = unsafe { CreatePopupMenu() };
    if menu.is_null() {
        return;
    }

    // The menu is rebuilt on every right click, so checkmarks and labels come
    // straight from the state the UI published.
    let state = tray::menu_state();
    let mut buffer = [0u16; 64];
    let mut add = |label: &str, command: usize, checked: bool| {
        if command == CMD_SEPARATOR {
            unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null()) };
            return;
        }
        let disabled = command == CMD_SUMMARY || (command == CMD_SEARCH && !state.can_search);
        let flags =
            MF_STRING | if checked { MF_CHECKED } else { 0 } | if disabled { MF_GRAYED } else { 0 };
        wide(label, &mut buffer);
        unsafe { AppendMenuW(menu, flags, command, buffer.as_ptr()) };
    };

    add(&state.summary, CMD_SUMMARY, false);
    add("", CMD_SEPARATOR, false);
    add(
        if state.visible {
            "全部收起"
        } else {
            "显示悬浮窗"
        },
        CMD_TOGGLE_WINDOW,
        false,
    );
    if state.passthrough {
        add("恢复交互", CMD_RESTORE, false);
    }
    add("添加自选…", CMD_SEARCH, false);
    add("", CMD_SEPARATOR, false);
    add("始终置顶", CMD_ALWAYS_ON_TOP, state.always_on_top);
    add("鼠标穿透", CMD_PASSTHROUGH, state.passthrough);
    add("锁定位置", CMD_LOCKED, state.locked);
    add("", CMD_SEPARATOR, false);
    add("设置…", CMD_SETTINGS, false);
    add("检查更新…", CMD_UPDATE, false);
    add("", CMD_SEPARATOR, false);
    add("退出盘伴", CMD_QUIT, false);

    let mut point = unsafe { std::mem::zeroed() };
    unsafe {
        GetCursorPos(&mut point);
        SetForegroundWindow(hwnd);
    }
    let command = unsafe {
        TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_LEFTALIGN | TPM_BOTTOMALIGN,
            point.x,
            point.y,
            0,
            hwnd,
            std::ptr::null(),
        )
    } as usize;
    unsafe {
        DestroyMenu(menu);
        // Required so the menu closes when the user clicks elsewhere.
        PostMessageW(hwnd, WM_NULL, 0, 0);
    }

    match command {
        CMD_RESTORE => push(PlatformEvent::RestoreInteraction),
        CMD_TOGGLE_WINDOW => push(PlatformEvent::ToggleMainWindow),
        CMD_ALWAYS_ON_TOP => push(PlatformEvent::ToggleAlwaysOnTop),
        CMD_PASSTHROUGH => push(PlatformEvent::TogglePassthrough),
        CMD_LOCKED => push(PlatformEvent::ToggleLocked),
        CMD_SEARCH => push(PlatformEvent::OpenSearch),
        CMD_SETTINGS => push(PlatformEvent::OpenSettings),
        CMD_UPDATE => push(PlatformEvent::CheckForUpdates),
        CMD_QUIT => push(PlatformEvent::Quit),
        _ => {}
    }
}

unsafe extern "system" fn tray_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_TRAYICON => {
            let event = lparam as u32;
            if event == WM_RBUTTONUP || event == WM_LBUTTONUP || event == WM_CONTEXTMENU {
                unsafe { show_menu(hwnd) };
            }
            0
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

pub struct TrayRegistration {
    hwnd: isize,
    thread: Option<std::thread::JoinHandle<()>>,
}

pub fn install() -> Result<TrayRegistration, TrayError> {
    let (ready_tx, ready_rx) = mpsc::channel::<(isize, bool)>();
    let thread = std::thread::Builder::new()
        .name("panban-tray".into())
        .spawn(move || {
            // Create the queue before any posting so the window procedure and
            // the shutdown path have a message loop to return to.
            let mut msg: MSG = unsafe { std::mem::zeroed() };
            unsafe { PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE) };

            let instance = unsafe { GetModuleHandleW(std::ptr::null()) };
            let window_class = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(tray_proc),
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
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    instance,
                    std::ptr::null(),
                )
            };
            if hwnd.is_null() {
                let _ = ready_tx.send((0, false));
                return;
            }

            // build.rs embeds the multi-resolution icon group as resource 1.
            // Asking for the notification-area size lets Windows pick the
            // 16px/20px artwork, which is drawn bolder on purpose.
            let module = unsafe { GetModuleHandleW(std::ptr::null()) };
            let glyph = unsafe { GetSystemMetrics(SM_CXSMICON) };
            let tray_icon = unsafe {
                LoadImageW(
                    module,
                    APP_ICON_RESOURCE as *const u16,
                    IMAGE_ICON,
                    glyph,
                    glyph,
                    LR_MONOCHROME,
                )
            };

            let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
            data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            data.hWnd = hwnd;
            data.uID = 1;
            data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
            data.uCallbackMessage = WM_TRAYICON;
            data.hIcon = if tray_icon.is_null() {
                unsafe { LoadIconW(std::ptr::null_mut(), IDI_APPLICATION) }
            } else {
                tray_icon
            };
            wide("盘伴 PanBan", &mut data.szTip);

            let added = unsafe { Shell_NotifyIconW(NIM_ADD, &data) } != 0;
            let _ = ready_tx.send((hwnd as isize, added));
            if !added {
                if !tray_icon.is_null() {
                    unsafe { DestroyIcon(tray_icon) };
                }
                return;
            }
            debug!("installed notification-area icon");

            loop {
                let mut msg: MSG = unsafe { std::mem::zeroed() };
                let result = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
                if result == 0 || result == -1 {
                    break;
                }
                unsafe {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }

            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &data);
                DestroyWindow(hwnd);
                if !tray_icon.is_null() {
                    DestroyIcon(tray_icon);
                }
            }
        })
        .map_err(|error| TrayError::Unavailable(error.to_string()))?;

    let (hwnd, added) = ready_rx
        .recv()
        .map_err(|error| TrayError::Unavailable(error.to_string()))?;
    if !added {
        let _ = thread.join();
        return Err(TrayError::Unavailable("Shell_NotifyIconW failed".into()));
    }

    Ok(TrayRegistration {
        hwnd,
        thread: Some(thread),
    })
}

impl Drop for TrayRegistration {
    fn drop(&mut self) {
        if self.hwnd == 0 {
            return;
        }
        unsafe {
            PostMessageW(self.hwnd as HWND, WM_DESTROY, 0, 0);
        }
        self.hwnd = 0;
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            warn!("the tray thread panicked");
        }
    }
}
