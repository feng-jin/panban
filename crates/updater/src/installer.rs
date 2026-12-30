//! Applies a downloaded update. Only this step differs between platforms.

use crate::UpdateError;

/// Stages a verified archive, then applies it during the restart handoff.
pub trait Installer {
    fn stage(&self, archive: &[u8], version: &str) -> Result<(), UpdateError>;
    fn apply_and_relaunch(&self) -> Result<(), UpdateError>;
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
    compile_error!("PanBan updates support macOS and Windows only");
}

/// Called once a freshly updated app has reached its normal startup path.
/// The previous bundle is kept until then: if the new build never starts, the
/// user still has the old `.app.old` next to the bundle to recover.
pub fn cleanup_after_startup() {
    #[cfg(target_os = "macos")]
    macos::MacInstaller::cleanup_after_startup();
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

    /// Written only by our replacement transaction. Its presence is what
    /// authorises deleting `<bundle>.old` at the next successful startup; a
    /// user-provided backup with the same name is never touched without it.
    const APPLIED_MARKER: &str = "update-applied";

    impl MacInstaller {
        fn current_bundle() -> Result<PathBuf, UpdateError> {
            let exe =
                std::env::current_exe().map_err(|error| UpdateError::Install(error.to_string()))?;
            exe.ancestors()
                .find(|path| path.extension().is_some_and(|ext| ext == "app"))
                .map(Path::to_path_buf)
                .ok_or_else(|| UpdateError::Install("当前不是从 .app 内运行".into()))
        }

        fn staging() -> PathBuf {
            std::env::temp_dir().join("panban-update")
        }

        fn applied_marker() -> PathBuf {
            Self::staging().join(APPLIED_MARKER)
        }

        fn staged_bundle(bundle: &Path) -> Result<PathBuf, UpdateError> {
            let name = bundle
                .file_name()
                .ok_or_else(|| UpdateError::Install("无法确定 bundle 名称".into()))?;
            Ok(Self::staging().join(name))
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

        fn validate_executable(executable: &Path, architecture: &str) -> Result<(), UpdateError> {
            if !executable.is_file() {
                return Err(UpdateError::Install(format!(
                    "更新包缺少 {}",
                    executable.display()
                )));
            }
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(executable)
                .map_err(|error| UpdateError::Install(error.to_string()))?
                .permissions()
                .mode();
            if mode & 0o111 == 0 {
                return Err(UpdateError::Install(format!(
                    "更新包内的程序不可执行：{}",
                    executable.display()
                )));
            }
            let info = run_output("lipo", &["-info", executable.to_str().unwrap_or_default()])?;
            if !info.contains(architecture) {
                return Err(UpdateError::Install(format!(
                    "{} 不包含当前架构 {architecture}",
                    executable.display()
                )));
            }
            Ok(())
        }

        fn validate_bundle(bundle: &Path, version: &str) -> Result<(), UpdateError> {
            let architecture = if cfg!(target_arch = "aarch64") {
                "arm64"
            } else {
                "x86_64"
            };
            Self::validate_executable(&bundle.join("Contents/MacOS/panban-desktop"), architecture)?;
            Self::validate_executable(&bundle.join("Contents/MacOS/panban"), architecture)?;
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

        fn stage_archive(bundle: &Path, archive: &[u8], version: &str) -> Result<(), UpdateError> {
            let staging = Self::staging();
            remove_directory(&staging).map_err(|error| UpdateError::Install(error.to_string()))?;
            std::fs::create_dir_all(&staging).map_err(|e| UpdateError::Install(e.to_string()))?;
            let zip_path = staging.join("update.zip");
            let mut file = std::fs::File::create(&zip_path)
                .map_err(|e| UpdateError::Install(e.to_string()))?;
            file.write_all(archive)
                .and_then(|()| file.sync_all())
                .map_err(|e| UpdateError::Install(e.to_string()))?;
            run(
                "ditto",
                &[
                    "-x",
                    "-k",
                    zip_path.to_str().unwrap_or_default(),
                    staging.to_str().unwrap_or_default(),
                ],
            )?;
            let staged = Self::staged_bundle(bundle)?;
            if !staged.is_dir() {
                return Err(UpdateError::Install("更新包内没有 .app".into()));
            }
            Self::validate_bundle(&staged, version)?;
            match Command::new("xattr")
                .args(["-dr", "com.apple.quarantine"])
                .arg(&staged)
                .status()
            {
                Ok(status) if status.success() => {}
                Ok(status) => warn!(%status, "failed to clear the updated bundle's quarantine"),
                Err(error) => warn!(%error, "failed to run xattr for the updated bundle"),
            }
            Ok(())
        }

        fn replace_bundle(bundle: &Path, staged: &Path) -> Result<PathBuf, UpdateError> {
            let backup = bundle.with_extension("app.old");
            remove_directory(&backup).map_err(|error| UpdateError::Install(error.to_string()))?;
            std::fs::rename(bundle, &backup).map_err(|e| UpdateError::Install(e.to_string()))?;
            if let Err(error) = std::fs::rename(staged, bundle) {
                if let Err(rollback_error) = std::fs::rename(&backup, bundle) {
                    return Err(UpdateError::Install(format!(
                        "更新替换失败：{error}；恢复原应用也失败：{rollback_error}"
                    )));
                }
                return Err(UpdateError::Install(error.to_string()));
            }
            Ok(backup)
        }

        fn rollback_bundle(bundle: &Path, staged: &Path, backup: &Path) -> Result<(), UpdateError> {
            std::fs::rename(bundle, staged).map_err(|e| UpdateError::Install(e.to_string()))?;
            std::fs::rename(backup, bundle).map_err(|e| UpdateError::Install(e.to_string()))
        }

        fn spawn_relaunch(bundle: &Path) -> Result<(), UpdateError> {
            let command = Self::relaunch_command(
                bundle,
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

        /// Remove the previous bundle and staging directory after a successful
        /// startup. Both are only leftovers from this updater.
        pub(super) fn cleanup_after_startup() {
            if !Self::applied_marker().is_file() {
                return;
            }
            let Ok(bundle) = Self::current_bundle() else {
                return;
            };
            let backup = bundle.with_extension("app.old");
            if let Err(error) = remove_directory(&backup) {
                warn!(%error, path = %backup.display(), "failed to remove the previous app bundle");
                // Keep the marker so the next launch tries again rather than
                // stranding the backup.
                return;
            }
            if let Err(error) = remove_directory(&Self::staging()) {
                warn!(%error, "failed to remove the macOS update staging directory");
            }
        }
    }

    impl Installer for MacInstaller {
        fn stage(&self, archive: &[u8], version: &str) -> Result<(), UpdateError> {
            Self::stage_archive(&Self::current_bundle()?, archive, version)
        }

        fn apply_and_relaunch(&self) -> Result<(), UpdateError> {
            let bundle = Self::current_bundle()?;
            let staged = Self::staged_bundle(&bundle)?;
            if !staged.is_dir() {
                return Err(UpdateError::Install("更新包不存在，请重新下载".into()));
            }
            let backup = Self::replace_bundle(&bundle, &staged)?;
            if let Err(error) = std::fs::write(Self::applied_marker(), b"applied\n") {
                return match Self::rollback_bundle(&bundle, &staged, &backup) {
                    Ok(()) => Err(UpdateError::Install(format!("无法记录更新状态：{error}"))),
                    Err(rollback) => Err(UpdateError::Install(format!(
                        "无法记录更新状态：{error}；恢复原应用也失败：{rollback}"
                    ))),
                };
            }
            if let Err(error) = Self::spawn_relaunch(&bundle) {
                let _ = std::fs::remove_file(Self::applied_marker());
                return match Self::rollback_bundle(&bundle, &staged, &backup) {
                    Ok(()) => Err(error),
                    Err(rollback) => Err(UpdateError::Install(format!(
                        "{error}；恢复原应用失败：{rollback}"
                    ))),
                };
            }
            // Keep the old bundle until this new version reaches startup; see
            // cleanup_after_startup. A failed new launch no longer destroys
            // the only copy of the previous app before it has run once.
            Ok(())
        }
    }

    fn remove_directory(path: &Path) -> std::io::Result<()> {
        match std::fs::remove_dir_all(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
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

        fn test_root(name: &str) -> PathBuf {
            std::env::temp_dir().join(format!("panban-mac-{name}-{}", std::process::id()))
        }

        fn test_bundle(root: &Path, version: &str) -> PathBuf {
            let bundle = root.join("PanBan.app");
            let executable = bundle.join("Contents/MacOS/panban-desktop");
            std::fs::create_dir_all(executable.parent().unwrap()).unwrap();
            let current_exe = std::env::current_exe().unwrap();
            std::fs::copy(&current_exe, &executable).unwrap();
            std::fs::copy(current_exe, bundle.join("Contents/MacOS/panban")).unwrap();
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
                    &format!("Add :CFBundleShortVersionString string {version}"),
                    plist.to_str().unwrap(),
                ],
            )
            .unwrap();
            run(
                "codesign",
                &["--force", "--deep", "--sign", "-", bundle.to_str().unwrap()],
            )
            .unwrap();
            bundle
        }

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
            let root = test_root("validate");
            let _ = std::fs::remove_dir_all(&root);
            let bundle = test_bundle(&root, "9.9.9");
            MacInstaller::validate_bundle(&bundle, "9.9.9").unwrap();
            assert!(MacInstaller::validate_bundle(&bundle, "9.9.8").is_err());
            std::fs::remove_file(bundle.join("Contents/MacOS/panban")).unwrap();
            assert!(MacInstaller::validate_bundle(&bundle, "9.9.9").is_err());
            std::fs::remove_dir_all(root).unwrap();
        }

        #[test]
        fn staging_leaves_the_running_bundle_untouched() {
            let root = test_root("stage");
            let _ = std::fs::remove_dir_all(&root);
            let source = test_bundle(&root.join("source"), "9.9.9");
            let archive = root.join("update.zip");
            run(
                "ditto",
                &[
                    "-c",
                    "-k",
                    "--keepParent",
                    source.to_str().unwrap(),
                    archive.to_str().unwrap(),
                ],
            )
            .unwrap();
            let current = root.join("current/PanBan.app");
            std::fs::create_dir_all(&current).unwrap();
            std::fs::write(current.join("running"), b"old").unwrap();
            MacInstaller::stage_archive(&current, &std::fs::read(archive).unwrap(), "9.9.9")
                .unwrap();
            assert_eq!(std::fs::read(current.join("running")).unwrap(), b"old");
            assert!(MacInstaller::staged_bundle(&current).unwrap().is_dir());
            std::fs::remove_dir_all(MacInstaller::staging()).unwrap();
            std::fs::remove_dir_all(root).unwrap();
        }

        #[test]
        fn replacement_rolls_back_and_commits_cleanly() {
            let root = test_root("swap");
            let bundle = root.join("current/PanBan.app");
            let staged = root.join("staged/PanBan.app");
            std::fs::create_dir_all(&bundle).unwrap();
            std::fs::create_dir_all(&staged).unwrap();
            std::fs::write(bundle.join("version"), b"old").unwrap();
            std::fs::write(staged.join("version"), b"new").unwrap();
            let backup = MacInstaller::replace_bundle(&bundle, &staged).unwrap();
            assert_eq!(std::fs::read(bundle.join("version")).unwrap(), b"new");
            MacInstaller::rollback_bundle(&bundle, &staged, &backup).unwrap();
            assert_eq!(std::fs::read(bundle.join("version")).unwrap(), b"old");
            let backup = MacInstaller::replace_bundle(&bundle, &staged).unwrap();
            remove_directory(&backup).unwrap();
            assert!(!backup.exists());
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

    const VALIDATE_SETUP_SCRIPT: &str = r#"param([string]$Setup, [string]$Version)
$info = (Get-Item -LiteralPath $Setup).VersionInfo
if ($info.ProductName.Trim() -ne 'PanBan') { throw "unexpected setup product: $($info.ProductName)" }
if ([version]$info.ProductVersion.Trim() -ne [version]$Version) { throw "setup version $($info.ProductVersion) does not match manifest $Version" }
"#;

    pub struct WindowsInstaller;

    impl WindowsInstaller {
        fn staging() -> Result<PathBuf, UpdateError> {
            Ok(std::env::temp_dir().join("panban-update"))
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
            current_exe: &Path,
            custom_profile: bool,
        ) -> String {
            let arguments = arguments
                .iter()
                .map(|argument| Self::quote_command_part(argument))
                .collect::<Vec<_>>()
                .join(" ");
            let setup = Self::quote_command_part(setup.as_os_str());
            let current_exe_quoted = Self::quote_command_part(current_exe.as_os_str());
            let helper = current_exe
                .parent()
                .map(|directory| directory.join("panban.exe"))
                .map(|path| Self::quote_command_part(path.as_os_str()))
                .unwrap_or_else(|| "\"panban.exe\"".into());
            let success_relaunch = if custom_profile {
                format!("start \"\" {current_exe_quoted}\n")
            } else {
                String::new()
            };
            format!(
                r#"@echo off
setlocal
chcp 65001 >nul
set "backup=%~dp0previous"
for /L %%i in (1,1,100) do @(
tasklist /FI "PID eq {pid}" /FO CSV /NH | findstr /C:"\"{pid}\"" >nul
if errorlevel 1 goto install
timeout /t 1 /nobreak >nul
)
start "" {current_exe_quoted}
exit /b 1
:install
if not exist "%backup%" mkdir "%backup%"
copy /Y {current_exe_quoted} "%backup%\PanBanDesktop.exe" >nul
if errorlevel 1 goto backup_failed
if exist {helper} copy /Y {helper} "%backup%\panban.exe" >nul
if errorlevel 1 goto backup_failed
start "" /wait {setup} {arguments}
if errorlevel 1 goto install_failed
{success_relaunch}del /q {setup}
exit /b 0
:backup_failed
start "" {current_exe_quoted}
del /q {setup}
exit /b 1
:install_failed
set "update_error=%errorlevel%"
if exist "%backup%\PanBanDesktop.exe" copy /Y "%backup%\PanBanDesktop.exe" {current_exe_quoted} >nul
if exist "%backup%\panban.exe" copy /Y "%backup%\panban.exe" {helper} >nul
start "" {current_exe_quoted}
del /q {setup}
exit /b %update_error%"#
            )
        }

        fn stage_setup(archive: &[u8]) -> Result<PathBuf, UpdateError> {
            let staging = Self::staging()?;
            match std::fs::remove_dir_all(&staging) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(UpdateError::Install(error.to_string())),
            }
            std::fs::create_dir_all(&staging)
                .map_err(|error| UpdateError::Install(error.to_string()))?;
            let setup = Self::staged_setup()?;
            let mut file = std::fs::File::create(&setup)
                .map_err(|error| UpdateError::Install(error.to_string()))?;
            file.write_all(archive)
                .and_then(|()| file.sync_all())
                .map_err(|error| UpdateError::Install(error.to_string()))?;
            Ok(setup)
        }

        fn validate_setup(setup: &Path, version: &str) -> Result<(), UpdateError> {
            let script = Self::staging()?.join("validate.ps1");
            std::fs::write(&script, VALIDATE_SETUP_SCRIPT)
                .map_err(|error| UpdateError::Install(error.to_string()))?;
            let result = Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-File",
                ])
                .arg(&script)
                .arg(setup)
                .arg(version)
                .output()
                .map_err(|error| UpdateError::Install(error.to_string()))?;
            let cleanup = std::fs::remove_file(&script);
            if !result.status.success() {
                return Err(UpdateError::Install(format!(
                    "安装包版本校验失败：{}",
                    String::from_utf8_lossy(&result.stderr).trim()
                )));
            }
            cleanup.map_err(|error| {
                UpdateError::Install(format!("清理安装包校验脚本失败：{error}"))
            })?;
            Ok(())
        }
    }

    impl Installer for WindowsInstaller {
        fn stage(&self, archive: &[u8], version: &str) -> Result<(), UpdateError> {
            let setup = Self::stage_setup(archive)?;
            Self::validate_setup(&setup, version)
        }

        fn apply_and_relaunch(&self) -> Result<(), UpdateError> {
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
                    &current_exe,
                    custom_profile,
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
                Path::new(r"C:\Program Files\PanBan\PanBanDesktop.exe"),
                false,
            );
            assert!(command.contains("PID eq 1234"));
            assert!(command.contains("tasklist"));
            assert!(command.contains("start \"\" /wait"));
            assert!(command.contains(r#""C:\Temp\PanBan setup.exe""#));
            assert!(command.contains(r#""/DIR=C:\Program Files\PanBan""#));
            assert!(command.contains(":install_failed"));
            assert!(command.contains("del /q"));
            // Keep the previous executables so an installer or first-launch
            // failure has a recovery path, and restore them on install error.
            assert!(command.contains(r#"copy /Y "C:\Program Files\PanBan\PanBanDesktop.exe" "%backup%\PanBanDesktop.exe""#));
            assert!(
                command.contains(
                    r#"copy /Y "C:\Program Files\PanBan\panban.exe" "%backup%\panban.exe""#
                )
            );
            assert!(command.contains(r#"copy /Y "%backup%\PanBanDesktop.exe" "C:\Program Files\PanBan\PanBanDesktop.exe""#));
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
                Path::new(r"C:\Temp\PanBanDesktop.exe"),
                true,
            );
            assert!(command.contains("\"/AUTORUN=0\""));
            assert_eq!(
                command
                    .matches(r#"start "" "C:\Temp\PanBanDesktop.exe""#)
                    .count(),
                4
            );
            assert!(command.contains("if errorlevel 1 goto install_failed"));
        }

        #[test]
        fn stages_the_verified_installer_before_relaunch() {
            let setup = WindowsInstaller::stage_setup(b"verified installer").unwrap();
            assert_eq!(std::fs::read(&setup).unwrap(), b"verified installer");
            std::fs::remove_dir_all(setup.parent().unwrap()).unwrap();
        }

        #[test]
        fn setup_validation_checks_product_and_manifest_version() {
            assert!(VALIDATE_SETUP_SCRIPT.contains("ProductName.Trim() -ne 'PanBan'"));
            assert!(VALIDATE_SETUP_SCRIPT.contains("ProductVersion.Trim()"));
            assert!(VALIDATE_SETUP_SCRIPT.contains("$Version"));
        }
    }
}
