//! Applies a downloaded update. Only this step differs between platforms.

use crate::UpdateError;

/// Installs the archive that was downloaded and verified, then relaunches.
pub trait Installer {
    /// Stages or installs `archive`, a verified payload for `version`.
    fn install(&self, archive: &[u8], version: &str) -> Result<(), UpdateError>;
    /// Starts the platform installer or the freshly installed build; the caller
    /// should exit only after this handoff succeeds.
    fn relaunch(&self) -> Result<(), UpdateError>;
    /// Whether this platform can replace the running app in place. The UI asks
    /// before offering an install button it cannot honour.
    fn supports_in_place_install(&self) -> bool {
        true
    }
    fn requires_daemon_stop(&self) -> bool {
        false
    }
}

pub fn current() -> Box<dyn Installer> {
    #[cfg(target_os = "macos")]
    {
        Box::new(macos::MacInstaller)
    }
    #[cfg(target_os = "windows")]
    {
        Box::new(windows::WindowsInstaller)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        Box::new(unsupported::Unsupported)
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use tracing::warn;

    use super::Installer;
    use crate::UpdateError;

    pub struct MacInstaller;

    impl MacInstaller {
        fn current_bundle() -> Result<PathBuf, UpdateError> {
            let exe =
                std::env::current_exe().map_err(|error| UpdateError::Install(error.to_string()))?;
            // .../PanBan.app/Contents/MacOS/panban-desktop -> .../PanBan.app
            exe.ancestors()
                .find(|path| path.extension().is_some_and(|ext| ext == "app"))
                .map(Path::to_path_buf)
                .ok_or_else(|| UpdateError::Install("当前不是从 .app 内运行".into()))
        }

        fn relaunch_command(bundle: &Path, pid: u32, custom_profile: bool) -> String {
            let target = if custom_profile {
                bundle.join("Contents/MacOS/panban-desktop")
            } else {
                bundle.to_path_buf()
            };
            let quoted = target.display().to_string().replace('\'', "'\\''");
            let opener = if custom_profile { "" } else { "open -n " };
            format!(
                "for _ in $(seq 1 100); do if ! kill -0 {pid} 2>/dev/null; then exec {opener}'{quoted}'; fi; sleep 0.1; done; exit 1"
            )
        }

        fn validate_bundle(bundle: &Path, version: &str) -> Result<(), UpdateError> {
            let executable = bundle.join("Contents/MacOS/panban-desktop");
            if !executable.is_file() {
                return Err(UpdateError::Install(
                    "更新包缺少 Contents/MacOS/panban-desktop".into(),
                ));
            }
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&executable)
                .map_err(|error| UpdateError::Install(error.to_string()))?
                .permissions()
                .mode();
            if mode & 0o111 == 0 {
                return Err(UpdateError::Install("更新包内的程序不可执行".into()));
            }
            let plist = bundle.join("Contents/Info.plist");
            let actual = run_output(
                "/usr/libexec/PlistBuddy",
                &[
                    "-c",
                    "Print :CFBundleShortVersionString",
                    plist.to_str().unwrap_or_default(),
                ],
            )?;
            if actual != version {
                return Err(UpdateError::Install(format!(
                    "更新包版本为 {actual}，预期为 {version}"
                )));
            }
            let architecture = if cfg!(target_arch = "aarch64") {
                "arm64"
            } else {
                "x86_64"
            };
            let info = run_output("lipo", &["-info", executable.to_str().unwrap_or_default()])?;
            if !info.contains(architecture) {
                return Err(UpdateError::Install(format!(
                    "更新包不包含当前架构 {architecture}"
                )));
            }
            run(
                "codesign",
                &[
                    "--verify",
                    "--deep",
                    "--strict",
                    bundle.to_str().unwrap_or_default(),
                ],
            )
        }
    }

    impl Installer for MacInstaller {
        fn install(&self, archive: &[u8], version: &str) -> Result<(), UpdateError> {
            let bundle = Self::current_bundle()?;
            let staging =
                std::env::temp_dir().join(format!("panban-update-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&staging);
            std::fs::create_dir_all(&staging).map_err(|e| UpdateError::Install(e.to_string()))?;

            let zip_path = staging.join("update.zip");
            let mut file = std::fs::File::create(&zip_path)
                .map_err(|e| UpdateError::Install(e.to_string()))?;
            file.write_all(archive)
                .map_err(|e| UpdateError::Install(e.to_string()))?;
            drop(file);

            run(
                "ditto",
                &[
                    "-x",
                    "-k",
                    zip_path.to_str().unwrap_or_default(),
                    staging.to_str().unwrap_or_default(),
                ],
            )?;
            let new_bundle = staging.join(
                bundle
                    .file_name()
                    .ok_or_else(|| UpdateError::Install("无法确定 bundle 名称".into()))?,
            );
            if !new_bundle.exists() {
                return Err(UpdateError::Install("更新包内没有 .app".into()));
            }
            Self::validate_bundle(&new_bundle, version)?;
            // Clear quarantine before the new bundle is launched.
            match Command::new("xattr")
                .args(["-dr", "com.apple.quarantine"])
                .arg(&new_bundle)
                .status()
            {
                Ok(status) if status.success() => {}
                Ok(status) => {
                    warn!(%status, "failed to clear the updated bundle's quarantine")
                }
                Err(error) => {
                    warn!(%error, "failed to run xattr for the updated bundle")
                }
            }

            let backup = bundle.with_extension("app.old");
            let _ = std::fs::remove_dir_all(&backup);
            std::fs::rename(&bundle, &backup).map_err(|e| UpdateError::Install(e.to_string()))?;
            if let Err(error) = std::fs::rename(&new_bundle, &bundle) {
                if let Err(rollback_error) = std::fs::rename(&backup, &bundle) {
                    return Err(UpdateError::Install(format!(
                        "更新替换失败：{error}；恢复原应用也失败：{rollback_error}"
                    )));
                }
                return Err(UpdateError::Install(error.to_string()));
            }
            let _ = std::fs::remove_dir_all(&staging);
            Ok(())
        }

        fn relaunch(&self) -> Result<(), UpdateError> {
            let bundle = Self::current_bundle()?;
            // A custom profile stays on the executable path so LaunchServices
            // cannot discard its environment. Normal launches still use `open -n`.
            let command = Self::relaunch_command(
                &bundle,
                std::process::id(),
                std::env::var_os("PANBAN_PROFILE").is_some(),
            );
            Command::new("/bin/sh")
                .arg("-c")
                .arg(command)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .map_err(|error| UpdateError::Install(error.to_string()))?;
            Ok(())
        }
    }

    fn run_output(program: &str, args: &[&str]) -> Result<String, UpdateError> {
        let output = Command::new(program)
            .args(args)
            .output()
            .map_err(|error| UpdateError::Install(format!("{program}: {error}")))?;
        if output.status.success() {
            Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
        } else {
            Err(UpdateError::Install(format!(
                "{program} 退出码 {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            )))
        }
    }

    fn run(program: &str, args: &[&str]) -> Result<(), UpdateError> {
        let status = Command::new(program)
            .args(args)
            .status()
            .map_err(|error| UpdateError::Install(format!("{program}: {error}")))?;
        if status.success() {
            Ok(())
        } else {
            Err(UpdateError::Install(format!("{program} 退出码 {status}")))
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn custom_profile_relaunch_uses_the_executable_path() {
            let command = MacInstaller::relaunch_command(Path::new("/tmp/PanBan.app"), 42, true);
            assert!(command.contains("exec '/tmp/PanBan.app/Contents/MacOS/panban-desktop'"));
            assert!(!command.contains("open -n"));
            let normal = MacInstaller::relaunch_command(Path::new("/tmp/PanBan.app"), 42, false);
            assert!(normal.contains("exec open -n '/tmp/PanBan.app'"));
        }

        #[test]
        fn validates_a_real_bundle_before_replacing_the_current_one() {
            let root = std::env::temp_dir()
                .join(format!("panban-mac-installer-test-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let bundle = root.join("PanBan.app");
            let executable = bundle.join("Contents/MacOS/panban-desktop");
            std::fs::create_dir_all(executable.parent().unwrap()).unwrap();
            std::fs::copy(std::env::current_exe().unwrap(), &executable).unwrap();
            let plist = bundle.join("Contents/Info.plist");
            std::fs::write(
                &plist,
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>panban-desktop</string>
<key>CFBundleIdentifier</key><string>app.panban.desktop.tests</string>
<key>CFBundlePackageType</key><string>APPL</string>
</dict></plist>"#,
            )
            .unwrap();
            run(
                "/usr/libexec/PlistBuddy",
                &[
                    "-c",
                    "Add :CFBundleShortVersionString string 9.9.9",
                    plist.to_str().unwrap(),
                ],
            )
            .unwrap();
            run(
                "codesign",
                &["--force", "--deep", "--sign", "-", bundle.to_str().unwrap()],
            )
            .unwrap();

            MacInstaller::validate_bundle(&bundle, "9.9.9").unwrap();
            assert!(MacInstaller::validate_bundle(&bundle, "9.9.8").is_err());
            std::fs::remove_dir_all(root).unwrap();
        }
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use std::ffi::OsString;
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use super::Installer;
    use crate::UpdateError;

    pub struct WindowsInstaller;

    impl WindowsInstaller {
        fn staging() -> Result<PathBuf, UpdateError> {
            let directory =
                std::env::temp_dir().join(format!("panban-update-{}", std::process::id()));
            Ok(directory)
        }

        fn staged_setup() -> Result<PathBuf, UpdateError> {
            Ok(Self::staging()?.join("PanBan-setup.exe"))
        }

        fn path_argument(prefix: &str, path: &Path) -> OsString {
            let mut argument = OsString::from(prefix);
            argument.push(path.as_os_str());
            argument
        }

        fn setup_arguments(current_exe: &Path, log: &Path) -> Result<Vec<OsString>, UpdateError> {
            let install_dir = current_exe
                .parent()
                .ok_or_else(|| UpdateError::Install("无法确定当前应用的安装目录".into()))?;
            Ok(vec![
                OsString::from("/SILENT"),
                OsString::from("/SP-"),
                OsString::from("/NORESTART"),
                OsString::from("/CLOSEAPPLICATIONS"),
                OsString::from("/NORESTARTAPPLICATIONS"),
                Self::path_argument("/DIR=", install_dir),
                Self::path_argument("/LOG=", log),
            ])
        }

        fn quote_command_part(value: &std::ffi::OsStr) -> String {
            format!("\"{}\"", value.to_string_lossy())
        }

        fn wait_and_start(
            setup: &Path,
            arguments: Vec<OsString>,
            pid: u32,
            relaunch: Option<&Path>,
        ) -> String {
            let arguments = arguments
                .iter()
                .map(|argument| Self::quote_command_part(argument))
                .collect::<Vec<_>>()
                .join(" ");
            let setup = Self::quote_command_part(setup.as_os_str());
            let relaunch = relaunch
                .map(|path| format!("start \"\" {}", Self::quote_command_part(path.as_os_str())))
                .unwrap_or_default();
            format!(
                r#"@echo off
setlocal
chcp 65001 >nul
for /L %%i in (1,1,100) do @(
tasklist /FI "PID eq {pid}" /FO CSV /NH | findstr /C:"\"{pid}\"" >nul
if errorlevel 1 goto install
timeout /t 1 /nobreak >nul
)
exit /b 1
:install
start "" /wait {setup} {arguments}
	if errorlevel 1 exit /b 1
	{relaunch}"#
            )
        }
    }

    impl Installer for WindowsInstaller {
        fn supports_in_place_install(&self) -> bool {
            true
        }

        fn requires_daemon_stop(&self) -> bool {
            true
        }

        fn install(&self, archive: &[u8], _version: &str) -> Result<(), UpdateError> {
            let staging = Self::staging()?;
            let _ = std::fs::remove_dir_all(&staging);
            std::fs::create_dir_all(&staging)
                .map_err(|error| UpdateError::Install(error.to_string()))?;
            let setup = Self::staged_setup()?;
            let mut file = std::fs::File::create(&setup)
                .map_err(|error| UpdateError::Install(error.to_string()))?;
            file.write_all(archive)
                .and_then(|()| file.sync_all())
                .map_err(|error| UpdateError::Install(error.to_string()))?;
            Ok(())
        }

        fn relaunch(&self) -> Result<(), UpdateError> {
            let setup = Self::staged_setup()?;
            if !setup.is_file() {
                return Err(UpdateError::Install("更新安装包不存在，请重新下载".into()));
            }
            let current_exe =
                std::env::current_exe().map_err(|error| UpdateError::Install(error.to_string()))?;
            let custom_profile = std::env::var_os("PANBAN_PROFILE").is_some();
            let mut arguments =
                Self::setup_arguments(&current_exe, &Self::staging()?.join("setup.log"))?;
            if custom_profile {
                arguments.push(OsString::from("/AUTORUN=0"));
            }
            let script = Self::staging()?.join("update.cmd");
            std::fs::write(
                &script,
                Self::wait_and_start(
                    &setup,
                    arguments,
                    std::process::id(),
                    custom_profile.then_some(current_exe.as_path()),
                ),
            )
            .map_err(|error| UpdateError::Install(error.to_string()))?;
            use std::os::windows::process::CommandExt as _;
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            Command::new("cmd.exe")
                .args(["/D", "/Q", "/C", "call"])
                .arg(script)
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .map_err(|error| UpdateError::Install(error.to_string()))?;
            Ok(())
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn setup_is_silent_logged_and_targets_the_running_installation() {
            let arguments = WindowsInstaller::setup_arguments(
                Path::new(r"C:\Users\test\AppData\Local\Programs\PanBan\PanBanDesktop.exe"),
                Path::new(r"C:\Users\test\AppData\Local\Temp\setup.log"),
            )
            .unwrap();
            assert!(arguments.contains(&OsString::from("/SILENT")));
            assert!(arguments.contains(&OsString::from("/NORESTART")));
            assert!(arguments.contains(&OsString::from("/NORESTARTAPPLICATIONS")));
            assert!(!arguments.contains(&OsString::from("/SUPPRESSMSGBOXES")));
            assert!(arguments.contains(&OsString::from(
                r"/DIR=C:\Users\test\AppData\Local\Programs\PanBan"
            )));
            assert!(arguments.contains(&OsString::from(
                r"/LOG=C:\Users\test\AppData\Local\Temp\setup.log"
            )));
        }

        #[test]
        fn waits_for_the_old_pid_without_a_console_window() {
            let arguments = WindowsInstaller::setup_arguments(
                Path::new(r"C:\Program Files\PanBan\PanBanDesktop.exe"),
                Path::new(r"C:\Temp\setup log.txt"),
            )
            .unwrap();
            let command = WindowsInstaller::wait_and_start(
                Path::new(r"C:\Temp\PanBan setup.exe"),
                arguments,
                1234,
                None,
            );
            assert!(command.contains("PID eq 1234"));
            assert!(command.contains("tasklist"));
            assert!(command.contains("start \"\" /wait"));
            assert!(command.contains(r#""C:\Temp\PanBan setup.exe""#));
            assert!(command.contains(r#""/DIR=C:\Program Files\PanBan""#));
        }

        #[test]
        fn custom_profile_relaunch_skips_installer_autorun() {
            let mut arguments = WindowsInstaller::setup_arguments(
                Path::new(r"C:\Temp\PanBanDesktop.exe"),
                Path::new(r"C:\Temp\setup.log"),
            )
            .unwrap();
            arguments.push(OsString::from("/AUTORUN=0"));
            let command = WindowsInstaller::wait_and_start(
                Path::new(r"C:\Temp\PanBan setup.exe"),
                arguments,
                1234,
                Some(Path::new(r"C:\Temp\PanBanDesktop.exe")),
            );
            assert!(command.contains("\"/AUTORUN=0\""));
            assert!(command.contains(r#"start "" "C:\Temp\PanBanDesktop.exe""#));
            assert!(command.contains("if errorlevel 1 exit /b 1"));
        }

        #[test]
        fn stages_the_verified_installer_before_relaunch() {
            let installer = WindowsInstaller;
            installer.install(b"verified installer", "9.9.9").unwrap();
            let setup = WindowsInstaller::staged_setup().unwrap();
            assert_eq!(std::fs::read(&setup).unwrap(), b"verified installer");
            std::fs::remove_dir_all(setup.parent().unwrap()).unwrap();
        }
    }
}
