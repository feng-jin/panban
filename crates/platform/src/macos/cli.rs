use std::{
    fs,
    io::ErrorKind,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
};

use crate::cli_install::{CliRegistration, CliRegistrationState};

fn helper_path() -> Result<PathBuf, String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    executable
        .parent()
        .map(|parent| parent.join("panban"))
        .ok_or_else(|| "无法确定 Desktop 内置 CLI 的位置".into())
}

fn link_path() -> Result<PathBuf, String> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|home| home.join(".local/bin/panban"))
        .ok_or_else(|| "HOME 未设置，无法安装命令行工具".into())
}

pub fn registration() -> Result<CliRegistration, String> {
    let helper = helper_path()?;
    if !helper.is_file() {
        return Err(format!("未找到 Desktop 内置 CLI：{}", helper.display()));
    }
    let mut registration = registration_at(&link_path()?, &helper)?;
    if let Some(active) = active_cli() {
        registration.path = active;
        registration.state = if same_target(&registration.path, &helper) {
            CliRegistrationState::Current
        } else {
            CliRegistrationState::Other
        };
    }
    Ok(registration)
}

pub fn install(replace_existing: bool) -> Result<String, String> {
    let helper = helper_path()?;
    let message = install_at(&link_path()?, &helper, replace_existing)?;
    let registration = registration()?;
    if registration.state == CliRegistrationState::Other {
        return Ok(format!(
            "{message} 当前 PATH 仍优先使用 {}；请调整 PATH 顺序。",
            registration.path.display()
        ));
    }
    Ok(message)
}

pub fn remove() -> Result<String, String> {
    remove_at(&link_path()?, &helper_path()?)
}

fn install_at(link: &Path, helper: &Path, replace_existing: bool) -> Result<String, String> {
    if !helper.is_file() {
        return Err(format!("未找到 Desktop 内置 CLI：{}", helper.display()));
    }
    let registration = registration_at(link, helper)?;
    match registration.state {
        CliRegistrationState::Current => {
            return Ok(format!("命令行工具已启用：{}", link.display()));
        }
        CliRegistrationState::Other if !replace_existing => {
            return Err(format!(
                "已存在其他 CLI：{}。如需使用 Desktop 内置版本，请明确选择替换。",
                registration.path.display()
            ));
        }
        _ => {}
    }

    let parent = link
        .parent()
        .ok_or_else(|| "无法确定命令行工具的安装目录".to_string())?;
    fs::create_dir_all(parent).map_err(|error| format!("无法创建 CLI 目录：{error}"))?;
    if registration.state == CliRegistrationState::Disabled {
        symlink(helper, link).map_err(|error| {
            if error.kind() == ErrorKind::AlreadyExists {
                "另一个程序刚刚创建了 CLI 入口；未覆盖它".into()
            } else {
                format!("无法创建 CLI 链接：{error}")
            }
        })?;
    } else {
        let temporary = parent.join(format!(".panban-cli-{}.tmp", std::process::id()));
        symlink(helper, &temporary).map_err(|error| format!("无法准备 CLI 链接：{error}"))?;
        if let Err(error) = fs::rename(&temporary, link) {
            let _ = fs::remove_file(&temporary);
            return Err(format!("无法替换 CLI 链接：{error}"));
        }
    }
    Ok(format!(
        "已配置 {}。若终端找不到 panban，请将该目录加入 PATH；重新打开终端后生效。",
        link.display()
    ))
}

fn remove_at(link: &Path, helper: &Path) -> Result<String, String> {
    match registration_at(link, helper)?.state {
        CliRegistrationState::Disabled => return Ok("命令行工具当前未启用".into()),
        CliRegistrationState::Other => {
            return Err("当前 CLI 不属于这个 Desktop 安装，未移除它".into());
        }
        CliRegistrationState::Current => {}
    }
    fs::remove_file(link).map_err(|error| format!("无法移除 CLI 链接：{error}"))?;
    Ok(format!("已移除 {}；重新打开终端后生效。", link.display()))
}

fn registration_at(link: &Path, helper: &Path) -> Result<CliRegistration, String> {
    match fs::symlink_metadata(link) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(CliRegistration {
            state: CliRegistrationState::Disabled,
            path: link.to_path_buf(),
        }),
        Err(error) => Err(format!("无法读取 CLI 注册状态：{error}")),
        Ok(metadata) if !metadata.file_type().is_symlink() => Ok(CliRegistration {
            state: CliRegistrationState::Other,
            path: link.to_path_buf(),
        }),
        Ok(_) => {
            let target = fs::read_link(link).map_err(|error| error.to_string())?;
            let target = if target.is_absolute() {
                target
            } else {
                link.parent().unwrap_or_else(|| Path::new("")).join(target)
            };
            Ok(CliRegistration {
                state: if same_target(&target, helper) {
                    CliRegistrationState::Current
                } else {
                    CliRegistrationState::Other
                },
                path: target,
            })
        }
    }
}

fn same_target(left: &Path, right: &Path) -> bool {
    match (fs::canonicalize(left), fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => left == right,
    }
}

fn active_cli() -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|path| {
        std::env::split_paths(&path)
            .map(|dir| dir.join("panban"))
            .find(|path| {
                fs::metadata(path)
                    .map(|metadata| {
                        use std::os::unix::fs::PermissionsExt as _;
                        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
                    })
                    .unwrap_or(false)
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_cli_supports_lifecycle_and_explicit_replacement() {
        let root = std::env::temp_dir().join(format!("panban-cli-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let helper = root.join("app/panban");
        let link = root.join("bin/panban");
        fs::create_dir_all(helper.parent().unwrap()).unwrap();
        fs::write(&helper, b"test helper").unwrap();

        assert_eq!(
            registration_at(&link, &helper).unwrap().state,
            CliRegistrationState::Disabled
        );
        install_at(&link, &helper, false).unwrap();
        assert_eq!(
            registration_at(&link, &helper).unwrap().state,
            CliRegistrationState::Current
        );
        remove_at(&link, &helper).unwrap();
        assert!(!link.exists());

        fs::write(&link, b"existing cli").unwrap();
        assert!(install_at(&link, &helper, false).is_err());
        assert_eq!(fs::read(&link).unwrap(), b"existing cli");
        install_at(&link, &helper, true).unwrap();
        assert_eq!(
            registration_at(&link, &helper).unwrap().state,
            CliRegistrationState::Current
        );
        remove_at(&link, &helper).unwrap();
        assert!(!link.exists());
        fs::remove_dir_all(root).unwrap();
    }
}
