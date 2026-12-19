//! Launch at login.
//!
//! macOS registers a per-user LaunchAgent that opens the app bundle; Windows
//! writes the usual `HKCU\...\Run` value. Both are reversible from the settings
//! switch, and the on-disk registration is the source of truth: the stored
//! preference is reconciled against it on startup so a user who removed the
//! agent by hand does not see a lying switch.

#[cfg(target_os = "macos")]
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistrationState {
    Disabled,
    Current,
    Other,
}

pub fn registration_state() -> RegistrationState {
    imp::registration_state()
}

/// Whether PanBan is currently registered to start at login.
pub fn is_enabled() -> bool {
    registration_state() != RegistrationState::Disabled
}

/// Registers or removes the login item. `Err` is a message meant for the UI.
pub fn set_enabled(enabled: bool) -> Result<(), String> {
    imp::set_enabled(enabled)
}

#[cfg(target_os = "macos")]
mod imp {
    use super::{PathBuf, RegistrationState};
    use std::fs;
    use std::path::Path;

    const LABEL: &str = "app.panban.desktop";

    fn plist_path() -> Result<PathBuf, String> {
        let home = std::env::var_os("HOME").ok_or("HOME is unset")?;
        Ok(PathBuf::from(home)
            .join("Library/LaunchAgents")
            .join(format!("{LABEL}.plist")))
    }

    /// The `.app` bundle when running from one, otherwise the executable.
    fn launch_target() -> Result<PathBuf, String> {
        let exe = std::env::current_exe().map_err(|error| error.to_string())?;
        for ancestor in exe.ancestors() {
            if ancestor
                .extension()
                .is_some_and(|extension| extension == "app")
            {
                return Ok(ancestor.to_path_buf());
            }
        }
        Ok(exe)
    }

    fn escape(value: &str) -> String {
        value
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    }

    pub fn registration_state() -> RegistrationState {
        if plist_path().map(|path| path.exists()).unwrap_or(false) {
            RegistrationState::Current
        } else {
            RegistrationState::Disabled
        }
    }

    pub fn set_enabled(enabled: bool) -> Result<(), String> {
        let path = plist_path()?;
        if !enabled {
            return match fs::remove_file(&path) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(format!("无法删除登录项：{error}")),
            };
        }

        let target = launch_target()?;
        // Opening the bundle through LaunchServices keeps the app's identity
        // (icon, bundle id) instead of launching the inner binary.
        let arguments: Vec<String> = if target.extension().is_some_and(|ext| ext == "app") {
            vec![
                "/usr/bin/open".to_string(),
                "-a".to_string(),
                target.display().to_string(),
            ]
        } else {
            vec![target.display().to_string()]
        };
        let program = arguments
            .iter()
            .map(|argument| format!("        <string>{}</string>", escape(argument)))
            .collect::<Vec<_>>()
            .join("\n");
        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LABEL}</string>
    <key>ProgramArguments</key>
    <array>
{program}
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>ProcessType</key>
    <string>Interactive</string>
</dict>
</plist>
"#
        );

        if let Some(parent) = Path::new(&path).parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("无法创建 LaunchAgents：{error}"))?;
        }
        fs::write(&path, plist).map_err(|error| format!("无法写入登录项：{error}"))
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use super::RegistrationState;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, REG_VALUE_TYPE,
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    };

    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const VALUE_NAME: &str = "PanBan";
    const ERROR_SUCCESS: u32 = 0;

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn exe_path() -> Result<String, String> {
        let exe = std::env::current_exe().map_err(|error| error.to_string())?;
        Ok(format!("\"{}\"", exe.display()))
    }

    fn open_key(sam: u32) -> Option<HKEY> {
        let key = wide(RUN_KEY);
        let mut handle: HKEY = std::ptr::null_mut();
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                0,
                sam,
                &mut handle as *mut HKEY,
            )
        };
        (status == ERROR_SUCCESS).then_some(handle)
    }

    pub fn registration_state() -> RegistrationState {
        let Some(key) = open_key(KEY_QUERY_VALUE) else {
            return RegistrationState::Disabled;
        };
        let name = wide(VALUE_NAME);
        let mut kind: REG_VALUE_TYPE = 0;
        let mut size = 0u32;
        let status = unsafe {
            RegQueryValueExW(
                key,
                name.as_ptr(),
                std::ptr::null(),
                &mut kind as *mut REG_VALUE_TYPE,
                std::ptr::null_mut(),
                &mut size as *mut u32,
            )
        };
        if status != ERROR_SUCCESS {
            unsafe { RegCloseKey(key) };
            return RegistrationState::Disabled;
        }
        let mut buffer = vec![0u16; size as usize / 2 + 1];
        let status = unsafe {
            RegQueryValueExW(
                key,
                name.as_ptr(),
                std::ptr::null(),
                &mut kind as *mut REG_VALUE_TYPE,
                buffer.as_mut_ptr().cast(),
                &mut size as *mut u32,
            )
        };
        unsafe { RegCloseKey(key) };
        if status != ERROR_SUCCESS {
            return RegistrationState::Other;
        }
        let length = buffer
            .iter()
            .position(|value| *value == 0)
            .unwrap_or(buffer.len());
        let registered = String::from_utf16_lossy(&buffer[..length]);
        match exe_path() {
            Ok(current) if registered == current => RegistrationState::Current,
            _ => RegistrationState::Other,
        }
    }

    pub fn set_enabled(enabled: bool) -> Result<(), String> {
        let key = open_key(KEY_SET_VALUE).ok_or_else(|| "无法打开注册表启动项".to_string())?;
        let name = wide(VALUE_NAME);

        let status = if enabled {
            let value = wide(&exe_path()?);
            unsafe {
                RegSetValueExW(
                    key,
                    name.as_ptr(),
                    0,
                    REG_SZ,
                    value.as_ptr() as *const u8,
                    (value.len() * 2) as u32,
                )
            }
        } else {
            unsafe { RegDeleteValueW(key, name.as_ptr()) }
        };
        unsafe { RegCloseKey(key) };
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(format!("无法更新注册表启动项（{status}）"))
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod imp {
    pub fn is_enabled() -> bool {
        false
    }

    pub fn set_enabled(_enabled: bool) -> Result<(), String> {
        Err("当前平台不支持开机自启".to_string())
    }
}
