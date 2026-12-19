use std::path::{Path, PathBuf};

use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
    System::{
        Environment::ExpandEnvironmentStringsW,
        Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_EXPAND_SZ, REG_SZ,
            REG_VALUE_TYPE, RegCloseKey, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
        },
    },
    UI::WindowsAndMessaging::{
        HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
    },
};

use crate::cli_install::{CliRegistration, CliRegistrationState};

const ENVIRONMENT_KEY: &str = "Environment";
const PATH_VALUE: &str = "Path";

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

struct RegistryKey(HKEY);

impl Drop for RegistryKey {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

fn open_registry(access: u32) -> Result<RegistryKey, String> {
    let key_name = wide(ENVIRONMENT_KEY);
    let mut handle = HKEY::default();
    let status =
        unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, key_name.as_ptr(), 0, access, &mut handle) };
    if status == ERROR_SUCCESS {
        Ok(RegistryKey(handle))
    } else {
        Err(format!("无法打开当前用户环境配置（{status}）"))
    }
}

fn read_path() -> Result<(String, REG_VALUE_TYPE), String> {
    let key = open_registry(KEY_QUERY_VALUE)?;
    let name = wide(PATH_VALUE);
    let mut kind = REG_SZ;
    let mut size = 0u32;
    let status = unsafe {
        RegQueryValueExW(
            key.0,
            name.as_ptr(),
            std::ptr::null_mut(),
            &mut kind,
            std::ptr::null_mut(),
            &mut size,
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok((String::new(), REG_SZ));
    }
    if status != ERROR_SUCCESS {
        return Err(format!("无法读取当前用户 PATH（{status}）"));
    }
    if kind != REG_SZ && kind != REG_EXPAND_SZ {
        return Err("当前用户 PATH 的注册表类型不受支持".into());
    }
    let mut buffer = vec![0u16; size as usize / 2 + 1];
    let status = unsafe {
        RegQueryValueExW(
            key.0,
            name.as_ptr(),
            std::ptr::null_mut(),
            &mut kind,
            buffer.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(format!("无法读取当前用户 PATH（{status}）"));
    }
    let length = buffer
        .iter()
        .position(|value| *value == 0)
        .unwrap_or(buffer.len());
    Ok((String::from_utf16_lossy(&buffer[..length]), kind))
}

fn write_path(value: &str, kind: REG_VALUE_TYPE) -> Result<(), String> {
    let key = open_registry(KEY_SET_VALUE)?;
    let name = wide(PATH_VALUE);
    let value = wide(value);
    let status = unsafe {
        RegSetValueExW(
            key.0,
            name.as_ptr(),
            0,
            kind,
            value.as_ptr().cast(),
            (value.len() * 2) as u32,
        )
    };
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(format!("无法更新当前用户 PATH（{status}）"))
    }
}

fn expand(value: &str) -> Result<String, String> {
    let value = wide(value);
    unsafe {
        let needed = ExpandEnvironmentStringsW(value.as_ptr(), std::ptr::null_mut(), 0);
        if needed == 0 {
            return Err("无法展开 PATH 中的环境变量".into());
        }
        let mut buffer = vec![0u16; needed as usize];
        let written = ExpandEnvironmentStringsW(value.as_ptr(), buffer.as_mut_ptr(), needed);
        if written == 0 {
            return Err("无法展开 PATH 中的环境变量".into());
        }
        buffer.truncate(written.saturating_sub(1) as usize);
        Ok(String::from_utf16_lossy(&buffer))
    }
}

fn same_directory(left: &Path, right: &Path) -> Result<bool, String> {
    let normalize = |value: &Path| {
        value
            .to_string_lossy()
            .trim()
            .trim_matches('"')
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_string()
    };
    Ok(normalize(&PathBuf::from(expand(&left.to_string_lossy())?))
        .eq_ignore_ascii_case(&normalize(right)))
}

fn helper_path() -> Result<PathBuf, String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    executable
        .parent()
        .map(|parent| parent.join("panban.exe"))
        .ok_or_else(|| "无法确定 Desktop 内置 CLI 的位置".into())
}

fn active_cli() -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|path| {
        std::env::split_paths(&path)
            .map(|directory| directory.join("panban.exe"))
            .find(|path| path.is_file())
    })
}

fn registration_from_path(
    raw: &str,
    directory: &Path,
    helper: &Path,
) -> Result<CliRegistration, String> {
    let mut contains_current = false;
    let mut first_cli = None;
    for entry in raw.split(';').filter(|entry| !entry.trim().is_empty()) {
        if same_directory(Path::new(entry), directory)? {
            contains_current = true;
        }
        let candidate = PathBuf::from(expand(entry)?).join("panban.exe");
        if candidate.is_file() && first_cli.is_none() {
            first_cli = Some(candidate);
        }
    }
    let state = match first_cli {
        Some(ref path)
            if contains_current
                && same_directory(path.parent().unwrap_or_else(|| Path::new("")), directory)? =>
        {
            CliRegistrationState::Current
        }
        Some(_) => CliRegistrationState::Other,
        None if contains_current && helper.is_file() => CliRegistrationState::Current,
        None => CliRegistrationState::Disabled,
    };
    Ok(CliRegistration {
        state,
        path: first_cli.unwrap_or_else(|| helper.to_path_buf()),
    })
}

pub fn registration() -> Result<CliRegistration, String> {
    let helper = helper_path()?;
    if !helper.is_file() {
        return Err(format!("未找到 Desktop 内置 CLI：{}", helper.display()));
    }
    let directory = helper
        .parent()
        .ok_or_else(|| "无法确定 CLI 的安装目录".to_string())?;
    let (raw, _) = read_path()?;
    let mut registration = registration_from_path(&raw, directory, &helper)?;
    if registration.state != CliRegistrationState::Current
        && let Some(active) = active_cli()
        && !same_directory(active.parent().unwrap_or_else(|| Path::new("")), directory)?
    {
        registration.state = CliRegistrationState::Other;
        registration.path = active;
    }
    Ok(registration)
}

fn prepend_directory(raw: &str, directory: &Path) -> Result<String, String> {
    let mut entries = vec![directory.to_string_lossy().into_owned()];
    if !raw.is_empty() {
        for entry in raw.split(';') {
            if !same_directory(Path::new(entry), directory)? {
                entries.push(entry.to_string());
            }
        }
    }
    Ok(entries.join(";"))
}

fn without_directory(raw: &str, directory: &Path) -> Result<String, String> {
    let entries = raw
        .split(';')
        .map(|entry| same_directory(Path::new(entry), directory).map(|same| (entry, same)))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(entries
        .into_iter()
        .filter_map(|(entry, same)| (!same).then_some(entry))
        .collect::<Vec<_>>()
        .join(";"))
}

fn notify_environment_change(message: &mut String) {
    let target = wide(ENVIRONMENT_KEY);
    let result = unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            target.as_ptr() as isize,
            SMTO_ABORTIFHUNG,
            5_000,
            std::ptr::null_mut(),
        )
    };
    if result == 0 {
        tracing::warn!("failed to broadcast the user PATH change");
        message.push_str(" 系统通知失败，请重新登录后使用。");
    }
}

pub fn install(replace_existing: bool) -> Result<String, String> {
    let helper = helper_path()?;
    if !helper.is_file() {
        return Err(format!("未找到 Desktop 内置 CLI：{}", helper.display()));
    }
    let directory = helper
        .parent()
        .ok_or_else(|| "无法确定 CLI 的安装目录".to_string())?;
    let registration = registration()?;
    match registration.state {
        CliRegistrationState::Current => {
            return Ok(format!("命令行工具已启用：{}", helper.display()));
        }
        CliRegistrationState::Other if !replace_existing => {
            return Err(format!(
                "当前优先使用其他 CLI：{}。如需使用 Desktop 内置版本，请明确选择替换。",
                registration.path.display()
            ));
        }
        _ => {}
    }
    let (raw, kind) = read_path()?;
    write_path(&prepend_directory(&raw, directory)?, kind)?;
    let mut message = format!(
        "已将 {} 加入当前用户 PATH；重新打开终端后生效。",
        directory.display()
    );
    notify_environment_change(&mut message);
    Ok(message)
}

pub fn remove() -> Result<String, String> {
    let directory = helper_path()?
        .parent()
        .ok_or_else(|| "无法确定 CLI 的安装目录".to_string())?
        .to_path_buf();
    let (raw, kind) = read_path()?;
    let updated = without_directory(&raw, &directory)?;
    if updated == raw {
        return Ok("当前用户 PATH 未包含此 Desktop 目录".into());
    }
    write_path(&updated, kind)?;
    let mut message = format!(
        "已从当前用户 PATH 移除 {}；重新打开终端后生效。",
        directory.display()
    );
    notify_environment_change(&mut message);
    Ok(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_path_order_conflict_and_idempotent_removal() {
        let root = std::env::temp_dir().join(format!("panban-cli-win-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let other = root.join("other");
        let current = root.join("Current");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::create_dir_all(&current).unwrap();
        std::fs::write(other.join("panban.exe"), b"other").unwrap();
        let helper = current.join("panban.exe");
        std::fs::write(&helper, b"current").unwrap();

        let raw = format!("{};{}", other.display(), current.display());
        let registration = registration_from_path(&raw, &current, &helper).unwrap();
        assert_eq!(registration.state, CliRegistrationState::Other);
        assert_eq!(registration.path, other.join("panban.exe"));

        let raw = format!("{};{}", current.display(), other.display());
        assert_eq!(
            registration_from_path(&raw, &current, &helper)
                .unwrap()
                .state,
            CliRegistrationState::Current
        );
        let updated = prepend_directory(&raw, &current).unwrap();
        assert!(updated.starts_with(&current.to_string_lossy().to_string()));
        assert_eq!(updated.matches("Current").count(), 1);
        assert_eq!(
            without_directory(&updated, &current).unwrap(),
            other.to_string_lossy()
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn path_comparison_expands_environment_and_ignores_case() {
        let local = std::env::var("LOCALAPPDATA").unwrap();
        assert!(
            same_directory(
                Path::new("%LOCALAPPDATA%\\Programs\\PanBan\\"),
                Path::new(&format!("{}\\Programs\\PanBan", local.to_lowercase()))
            )
            .unwrap()
        );
    }
}
