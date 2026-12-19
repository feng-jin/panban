//! Detached daemon launch without inheriting a caller's captured pipe handles.

use std::{ffi::OsStr, io, os::windows::ffi::OsStrExt, path::Path, ptr};
use windows_sys::Win32::{
    Foundation::CloseHandle,
    System::Threading::{
        CREATE_NEW_PROCESS_GROUP, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DETACHED_PROCESS,
        PROCESS_INFORMATION, STARTUPINFOW,
    },
};

pub fn spawn_daemon(executable: &Path, profile: &Path) -> io::Result<()> {
    if has_nul(executable.as_os_str()) || has_nul(profile.as_os_str()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "daemon path contains a NUL character",
        ));
    }
    let mut command_line = quoted(executable.as_os_str());
    for argument in [
        OsStr::new("daemon"),
        OsStr::new("run"),
        OsStr::new("--profile"),
        profile.as_os_str(),
    ] {
        command_line.push(b' ' as u16);
        command_line.extend(quoted(argument));
    }
    command_line.push(0);
    let executable = wide(executable.as_os_str());
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut process = PROCESS_INFORMATION::default();
    let created = unsafe {
        CreateProcessW(
            executable.as_ptr(),
            command_line.as_mut_ptr(),
            ptr::null_mut(),
            ptr::null_mut(),
            0,
            DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_UNICODE_ENVIRONMENT,
            ptr::null(),
            ptr::null(),
            &startup,
            &mut process,
        )
    };
    if created == 0 {
        return Err(io::Error::last_os_error());
    }
    unsafe {
        CloseHandle(process.hThread);
        CloseHandle(process.hProcess);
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
                output.extend(std::iter::repeat_n(92, backslashes * 2 + 1));
                output.push(34);
                backslashes = 0;
            }
            _ => {
                output.extend(std::iter::repeat_n(92, backslashes));
                backslashes = 0;
                output.push(unit);
            }
        }
    }
    output.extend(std::iter::repeat_n(92, backslashes * 2));
    output.push(b'"' as u16);
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_spaces_and_a_trailing_path_separator() {
        let value = OsStr::new("C:\\Pan Ban\\");
        let rendered = String::from_utf16(&quoted(value)).unwrap();
        assert_eq!(rendered, "\"C:\\Pan Ban\\\\\"");
    }
}
