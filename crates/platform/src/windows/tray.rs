use std::sync::mpsc;

use tracing::debug;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, IDI_APPLICATION, LoadIconW, MF_SEPARATOR,
    MF_STRING, MSG, PM_NOREMOVE, PeekMessageW, PostMessageW, PostQuitMessage, RegisterClassW,
    SetForegroundWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, TrackPopupMenu,
    TranslateMessage, WM_APP, WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP,
    WNDCLASSW,
};

use crate::events::{PlatformEvent, push};
use crate::tray::TrayError;

const WM_TRAYICON: u32 = WM_APP + 1;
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

const CMD_SHOW: usize = 1;
const CMD_HIDE: usize = 2;
const CMD_RESTORE: usize = 3;
const CMD_QUIT: usize = 4;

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

    let mut buffer = [0u16; 64];
    let entries: [(&str, usize); 4] = [
        ("显示盘伴", CMD_SHOW),
        ("隐藏盘伴", CMD_HIDE),
        ("恢复鼠标交互", CMD_RESTORE),
        ("退出盘伴", CMD_QUIT),
    ];
    for (index, (label, command)) in entries.iter().enumerate() {
        if index == 2 {
            unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null()) };
        }
        wide(label, &mut buffer);
        unsafe { AppendMenuW(menu, MF_STRING, *command, buffer.as_ptr()) };
    }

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
        CMD_SHOW => push(PlatformEvent::ShowMainWindow),
        CMD_HIDE => push(PlatformEvent::HideMainWindow),
        CMD_RESTORE => push(PlatformEvent::RestoreInteraction),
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

            let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
            data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            data.hWnd = hwnd;
            data.uID = 1;
            data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
            data.uCallbackMessage = WM_TRAYICON;
            data.hIcon = unsafe { LoadIconW(std::ptr::null_mut(), IDI_APPLICATION) };
            wide("盘伴 PanBan", &mut data.szTip);

            let added = unsafe { Shell_NotifyIconW(NIM_ADD, &data) } != 0;
            let _ = ready_tx.send((hwnd as isize, added));
            if !added {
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
            tracing::warn!("the tray thread panicked");
        }
    }
}
