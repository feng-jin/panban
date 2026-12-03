//! Applies a downloaded update. Only this step differs between platforms.

use crate::UpdateError;

/// Installs the archive that was downloaded and verified, then relaunches.
pub trait Installer {
    /// Unpacks `archive` and replaces the running app with it.
    fn install(&self, archive: &[u8]) -> Result<(), UpdateError>;
    /// Starts the freshly installed build; the caller should exit afterwards.
    fn relaunch(&self) -> Result<(), UpdateError>;
    /// Whether this platform can replace the running app in place. The UI asks
    /// before offering an install button it cannot honour.
    fn supports_in_place_install(&self) -> bool {
        true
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

    use super::Installer;
    use crate::UpdateError;

    pub struct MacInstaller;

    impl MacInstaller {
        fn current_bundle() -> Result<PathBuf, UpdateError> {
            let exe =
                std::env::current_exe().map_err(|error| UpdateError::Install(error.to_string()))?;
            // .../PanBan.app/Contents/MacOS/panban -> .../PanBan.app
            exe.ancestors()
                .find(|path| path.extension().is_some_and(|ext| ext == "app"))
                .map(Path::to_path_buf)
                .ok_or_else(|| UpdateError::Install("当前不是从 .app 内运行".into()))
        }
    }

    impl Installer for MacInstaller {
        fn install(&self, archive: &[u8]) -> Result<(), UpdateError> {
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
            // Clear quarantine before the new bundle is launched.
            let _ = Command::new("xattr")
                .args(["-dr", "com.apple.quarantine"])
                .arg(&new_bundle)
                .status();

            let backup = bundle.with_extension("app.old");
            let _ = std::fs::remove_dir_all(&backup);
            std::fs::rename(&bundle, &backup).map_err(|e| UpdateError::Install(e.to_string()))?;
            if let Err(error) = std::fs::rename(&new_bundle, &bundle) {
                let _ = std::fs::rename(&backup, &bundle);
                return Err(UpdateError::Install(error.to_string()));
            }
            let _ = std::fs::remove_dir_all(&staging);
            Ok(())
        }

        fn relaunch(&self) -> Result<(), UpdateError> {
            let bundle = Self::current_bundle()?;
            // `open` on a bundle that is still running only activates the old
            // process, and the caller quits right after this returns. Hand the
            // launch to a detached shell that waits for the exit and forces a
            // new instance with `-n`.
            let quoted = bundle.display().to_string().replace('\'', "'\\''");
            Command::new("/bin/sh")
                .arg("-c")
                .arg(format!("sleep 0.8; open -n '{quoted}'"))
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .map_err(|error| UpdateError::Install(error.to_string()))?;
            Ok(())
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
}

#[cfg(target_os = "windows")]
mod windows {
    use super::Installer;
    use crate::UpdateError;

    pub struct WindowsInstaller;

    impl Installer for WindowsInstaller {
        fn supports_in_place_install(&self) -> bool {
            false
        }

        fn install(&self, _archive: &[u8]) -> Result<(), UpdateError> {
            // Rename the running exe, drop the new one in place and relaunch.
            Err(UpdateError::Install("Windows 安装器待实机接入".into()))
        }

        fn relaunch(&self) -> Result<(), UpdateError> {
            Ok(())
        }
    }
}
