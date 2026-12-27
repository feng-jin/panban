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

/// Registers or removes the login item. `Err` is a message meant for the UI.
pub fn set_enabled(enabled: bool) -> Result<(), String> {
    imp::set_enabled(enabled)
}

#[cfg(target_os = "macos")]
mod imp {
    use super::{PathBuf, RegistrationState};
    use std::fs;
    use std::path::Path;
    use std::process::Command;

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

    fn launch_arguments(target: &Path) -> Vec<String> {
        if target.extension().is_some_and(|ext| ext == "app") {
            vec![
                "/usr/bin/open".to_string(),
                "-a".to_string(),
                target.display().to_string(),
            ]
        } else {
            vec![target.display().to_string()]
        }
    }

    fn registered_arguments(path: &Path) -> Option<Vec<String>> {
        let output = Command::new("/usr/libexec/PlistBuddy")
            .args(["-c", "Print :ProgramArguments"])
            .arg(path)
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let text = String::from_utf8(output.stdout).ok()?;
        Some(
            text.lines()
                .map(str::trim)
                .filter(|line| !line.is_empty() && *line != "Array {" && *line != "}")
                .map(str::to_owned)
                .collect(),
        )
    }

    fn registration_state_at(path: &Path, target: &Path) -> RegistrationState {
        if !path.exists() {
            return RegistrationState::Disabled;
        }
        match registered_arguments(path) {
            Some(arguments) if arguments == launch_arguments(target) => RegistrationState::Current,
            _ => RegistrationState::Other,
        }
    }

    pub fn registration_state() -> RegistrationState {
        let Ok(path) = plist_path() else {
            return RegistrationState::Disabled;
        };
        if !path.exists() {
            return RegistrationState::Disabled;
        }
        let Ok(target) = launch_target() else {
            return RegistrationState::Other;
        };
        registration_state_at(&path, &target)
    }

    fn render_plist(target: &Path) -> String {
        // Opening the bundle through LaunchServices keeps the app's identity
        // (icon, bundle id) instead of launching the inner binary.
        let program = launch_arguments(target)
            .iter()
            .map(|argument| format!("        <string>{}</string>", escape(argument)))
            .collect::<Vec<_>>()
            .join("\n");
        format!(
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
        )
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

        let plist = render_plist(&launch_target()?);
        if let Some(parent) = Path::new(&path).parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("无法创建 LaunchAgents：{error}"))?;
        }
        let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
        let result = fs::write(&temporary, plist)
            .and_then(|()| fs::rename(&temporary, &path))
            .map_err(|error| format!("无法写入登录项：{error}"));
        if result.is_err() {
            let _ = fs::remove_file(temporary);
        }
        result
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn registration_checks_the_complete_launch_arguments() {
            let root =
                std::env::temp_dir().join(format!("panban-autostart-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).unwrap();
            let path = root.join("agent.plist");
            let current = Path::new("/Applications/Pan Ban.app");
            fs::write(&path, render_plist(current)).unwrap();
            assert_eq!(
                registration_state_at(&path, current),
                RegistrationState::Current
            );

            fs::write(&path, render_plist(Path::new("/old/PanBan.app"))).unwrap();
            assert_eq!(
                registration_state_at(&path, current),
                RegistrationState::Other
            );

            fs::remove_file(&path).unwrap();
            assert_eq!(
                registration_state_at(&path, current),
                RegistrationState::Disabled
            );
            fs::remove_dir_all(root).unwrap();
        }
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
    use super::RegistrationState;

    pub fn registration_state() -> RegistrationState {
        RegistrationState::Disabled
    }

    pub fn set_enabled(_enabled: bool) -> Result<(), String> {
        Err("当前平台不支持开机自启".to_string())
    }
}
