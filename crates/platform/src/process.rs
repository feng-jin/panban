//! Detached daemon launch without inheriting a caller's captured pipe handles.

use std::{ffi::OsStr, io, os::windows::ffi::OsStrExt, path::Path, ptr};
use windows_sys::Win32::UI::{
    Shell::{
        SEE_MASK_FLAG_NO_UI, SEE_MASK_NO_CONSOLE, SEE_MASK_NOASYNC, SEE_MASK_UNICODE,
        SHELLEXECUTEINFOW, ShellExecuteExW,
    },
    WindowsAndMessaging::SW_HIDE,
};

pub fn spawn_daemon(executable: &Path, profile: &Path) -> io::Result<()> {
    if has_nul(executable.as_os_str()) || has_nul(profile.as_os_str()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "daemon path contains a NUL character",
        ));
    }
    let operation = wide(OsStr::new("open"));
    let executable = wide(executable.as_os_str());
    let mut parameters = Vec::new();
    for argument in [
        OsStr::new("daemon"),
        OsStr::new("run"),
        OsStr::new("--profile"),
        profile.as_os_str(),
    ] {
        if !parameters.is_empty() {
            parameters.push(b' ' as u16);
        }
        parameters.extend(quoted(argument));
    }
    parameters.push(0);

    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NO_CONSOLE | SEE_MASK_NOASYNC | SEE_MASK_UNICODE,
        hwnd: ptr::null_mut(),
        lpVerb: operation.as_ptr(),
        lpFile: executable.as_ptr(),
        lpParameters: parameters.as_ptr(),
        nShow: SW_HIDE,
        ..Default::default()
    };
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        let status = info.hInstApp as isize;
        let error = io::Error::last_os_error();
        return Err(io::Error::new(
            error.kind(),
            format!("ShellExecuteExW failed with status {status}: {error}"),
        ));
    }
    Ok(())
}

fn has_nul(value: &OsStr) -> bool {
    value.encode_wide().any(|unit| unit == 0)
}

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(std::iter::once(0)).collect()
}

fn quoted(value: &OsStr) -> Vec<u16> {
    let mut output = vec![b'"' as u16];
    let mut backslashes = 0;
    for unit in value.encode_wide() {
        match unit {
            92 => backslashes += 1,
            34 => {
                output.extend(std::iter::repeat(92).take(backslashes * 2 + 1));
                output.push(34);
                backslashes = 0;
            }
            _ => {
                output.extend(std::iter::repeat(92).take(backslashes));
                backslashes = 0;
                output.push(unit);
            }
        }
    }
    output.extend(std::iter::repeat(92).take(backslashes * 2));
    output.push(b'"' as u16);
    output
}
