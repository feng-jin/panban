//! Single-instance guard.
//!
//! A second copy would install a second tray item, fail to register the global
//! hotkey and race the first one on the SQLite file. The guard is advisory: if
//! it cannot be created the app still starts, because losing the guard is far
//! less harmful than refusing to launch.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum InstanceError {
    #[error("another PanBan instance is already running")]
    AlreadyRunning,
    #[error("could not create the instance guard: {0}")]
    Unavailable(String),
}

/// Held for the lifetime of the process; dropping it releases the guard.
pub struct InstanceGuard {
    // Held only for its Drop.
    _inner: imp::Guard,
}

impl InstanceGuard {
    /// Claims the single-instance slot, or reports that another process holds it.
    pub fn acquire() -> Result<Self, InstanceError> {
        Ok(Self {
            _inner: imp::acquire()?,
        })
    }
}

/// Best-effort attempt to bring the already-running instance forward.
pub fn focus_existing() {
    imp::focus_existing();
}

#[cfg(target_os = "macos")]
mod imp {
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::PathBuf;
    use std::process::Command;

    use super::InstanceError;

    pub struct Guard {
        _listener: UnixListener,
        path: PathBuf,
    }

    fn socket_path() -> Result<PathBuf, InstanceError> {
        let home = std::env::var_os("HOME")
            .ok_or_else(|| InstanceError::Unavailable("HOME is unset".into()))?;
        Ok(PathBuf::from(home)
            .join("Library/Application Support/PanBan")
            .join("instance.sock"))
    }

    pub fn acquire() -> Result<Guard, InstanceError> {
        let path = socket_path()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| InstanceError::Unavailable(error.to_string()))?;
        }
        // A socket that answers means a live instance; one that does not is a
        // leftover from a crash and can be replaced.
        if UnixStream::connect(&path).is_ok() {
            return Err(InstanceError::AlreadyRunning);
        }
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path)
            .map_err(|error| InstanceError::Unavailable(error.to_string()))?;
        Ok(Guard {
            _listener: listener,
            path,
        })
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }

    pub fn focus_existing() {
        // LaunchServices activates the running copy when it is asked to open the
        // same bundle again.
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let Some(bundle) = exe
            .ancestors()
            .find(|path| path.extension().is_some_and(|extension| extension == "app"))
        else {
            return;
        };
        let _ = Command::new("/usr/bin/open").arg(bundle).status();
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HWND};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowW, SW_SHOWNORMAL, SetForegroundWindow, ShowWindow,
    };

    use super::InstanceError;

    pub struct Guard(isize);

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn acquire() -> Result<Guard, InstanceError> {
        let name = wide(r"Local\PanBanSingleInstance");
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        if handle.is_null() {
            return Err(InstanceError::Unavailable(
                "CreateMutexW returned a null handle".into(),
            ));
        }
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe { CloseHandle(handle) };
            return Err(InstanceError::AlreadyRunning);
        }
        Ok(Guard(handle as isize))
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0 as _) };
        }
    }

    pub fn focus_existing() {
        // The floating window's title is set in main_window::open, so a second
        // launch can raise it without an IPC channel.
        let title = wide(crate::window::WINDOW_TITLE);
        let window: HWND = unsafe { FindWindowW(std::ptr::null(), title.as_ptr()) };
        if window.is_null() {
            return;
        }
        unsafe {
            ShowWindow(window, SW_SHOWNORMAL);
            SetForegroundWindow(window);
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod imp {
    use super::InstanceError;

    pub struct Guard;

    pub fn acquire() -> Result<Guard, InstanceError> {
        Ok(Guard)
    }

    pub fn focus_existing() {}
}
