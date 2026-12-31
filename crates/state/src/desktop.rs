use std::{
    collections::BTreeMap,
    io::Write,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

pub const MIN_OPACITY: f32 = 0.5;
pub const MAX_OPACITY: f32 = 1.0;

#[derive(Debug, thiserror::Error)]
pub enum DesktopError {
    #[error("无法读写 Desktop 配置：{0}")]
    Open(String),
    #[error("Desktop 配置损坏：{0}")]
    Corrupt(String),
    #[error("Desktop 配置已被外部重置，请重启桌面端")]
    Reset,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesktopSettings {
    pub always_on_top: bool,
    pub opacity: f32,
    pub detail_opacity: f32,
    pub passthrough: bool,
    pub compact: bool,
    pub locked: bool,
    pub display_style: crate::DisplayStyle,
    pub compact_width: f32,
    pub standard_width: f32,
    pub launch_at_login: bool,
}

impl Default for DesktopSettings {
    fn default() -> Self {
        Self {
            always_on_top: true,
            opacity: 1.0,
            detail_opacity: 1.0,
            passthrough: false,
            compact: false,
            locked: false,
            display_style: crate::DisplayStyle::Discreet,
            compact_width: 150.0,
            standard_width: 192.0,
            launch_at_login: false,
        }
    }
}

/// Position and size of a window in the global top-left coordinate space.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredWindow {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Serialize, Deserialize)]
struct DesktopFile {
    settings: DesktopSettings,
    windows: BTreeMap<String, StoredWindow>,
}

impl DesktopFile {
    fn validate(&self) -> Result<(), DesktopError> {
        for (name, value, min, max) in [
            ("opacity", self.settings.opacity, MIN_OPACITY, MAX_OPACITY),
            (
                "detail_opacity",
                self.settings.detail_opacity,
                MIN_OPACITY,
                MAX_OPACITY,
            ),
            ("compact_width", self.settings.compact_width, 100.0, 4000.0),
            (
                "standard_width",
                self.settings.standard_width,
                100.0,
                4000.0,
            ),
        ] {
            if !value.is_finite() || value < min || value > max {
                return Err(DesktopError::Corrupt(format!(
                    "{name} is outside {min}..={max}"
                )));
            }
        }
        for (name, window) in &self.windows {
            if window.width == 0 || window.height == 0 {
                return Err(DesktopError::Corrupt(format!(
                    "window {name} has a zero dimension"
                )));
            }
        }
        Ok(())
    }
}

pub struct DesktopStore {
    path: PathBuf,
    file: DesktopFile,
    /// Set once the file has been written. If it later disappears, another
    /// process reset the profile; writing the in-memory copy back would
    /// resurrect data the user explicitly removed.
    initialized: bool,
}

impl DesktopStore {
    pub fn open(profile_root: &Path) -> Result<Self, DesktopError> {
        let path = profile_root.join("desktop.json");
        if path.exists() {
            let text = std::fs::read_to_string(&path)
                .map_err(|error| DesktopError::Open(format!("{}: {error}", path.display())))?;
            let file: DesktopFile = serde_json::from_str(&text)
                .map_err(|error| DesktopError::Corrupt(format!("desktop settings: {error}")))?;
            file.validate()?;
            return Ok(Self {
                path,
                file,
                initialized: true,
            });
        }

        let mut store = Self {
            path,
            file: DesktopFile {
                settings: DesktopSettings::default(),
                windows: BTreeMap::new(),
            },
            initialized: false,
        };
        store.persist()?;
        Ok(store)
    }

    pub fn settings(&self) -> &DesktopSettings {
        &self.file.settings
    }

    pub fn save_settings(&mut self, settings: &DesktopSettings) -> Result<(), DesktopError> {
        let previous = self.file.settings.clone();
        self.file.settings = settings.clone();
        let result = self.file.validate().and_then(|()| self.persist());
        if let Err(error) = result {
            self.file.settings = previous;
            return Err(error);
        }
        Ok(())
    }

    pub fn load_window(&self, name: &str) -> Option<StoredWindow> {
        self.file.windows.get(name).copied()
    }

    pub fn save_window(&mut self, name: &str, window: StoredWindow) -> Result<(), DesktopError> {
        let previous = self.file.windows.insert(name.to_string(), window);
        let result = self.file.validate().and_then(|()| self.persist());
        if let Err(error) = result {
            if let Some(previous) = previous {
                self.file.windows.insert(name.to_string(), previous);
            } else {
                self.file.windows.remove(name);
            }
            return Err(error);
        }
        Ok(())
    }

    fn persist(&mut self) -> Result<(), DesktopError> {
        if self.initialized && !self.path.exists() {
            return Err(DesktopError::Reset);
        }
        let parent = self.path.parent().ok_or_else(|| {
            DesktopError::Open(format!("{} has no parent directory", self.path.display()))
        })?;
        std::fs::create_dir_all(parent)
            .map_err(|error| DesktopError::Open(format!("{}: {error}", parent.display())))?;
        let bytes = serde_json::to_vec_pretty(&self.file)
            .map_err(|error| DesktopError::Corrupt(format!("desktop settings: {error}")))?;
        let mut temporary = tempfile::NamedTempFile::new_in(parent)
            .map_err(|error| DesktopError::Open(error.to_string()))?;
        temporary
            .write_all(&bytes)
            .and_then(|()| temporary.as_file().sync_all())
            .map_err(|error| DesktopError::Open(error.to_string()))?;
        temporary
            .persist(&self.path)
            .map_err(|error| DesktopError::Open(error.to_string()))?;
        self.initialized = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_settings_and_windows_survive_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let mut store = DesktopStore::open(directory.path()).unwrap();
        store
            .save_settings(&DesktopSettings {
                opacity: 0.8,
                ..Default::default()
            })
            .unwrap();
        store
            .save_window(
                "main",
                StoredWindow {
                    x: 10,
                    y: 20,
                    width: 300,
                    height: 400,
                },
            )
            .unwrap();
        let store = DesktopStore::open(directory.path()).unwrap();
        assert_eq!(store.settings().opacity, 0.8);
        assert_eq!(store.load_window("main").unwrap().width, 300);
    }

    #[test]
    fn invalid_files_are_not_rewritten() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("desktop.json");
        std::fs::write(&path, "not json").unwrap();
        assert!(DesktopStore::open(directory.path()).is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "not json");
    }

    #[test]
    fn invalid_values_are_not_rewritten() {
        for (field, value) in [
            ("opacity", serde_json::json!(0.1)),
            ("display_style", serde_json::json!("future-style")),
        ] {
            let directory = tempfile::tempdir().unwrap();
            let store = DesktopStore::open(directory.path()).unwrap();
            drop(store);
            let path = directory.path().join("desktop.json");
            let mut document: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            document["settings"][field] = value;
            std::fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
            let before = std::fs::read_to_string(&path).unwrap();
            assert!(DesktopStore::open(directory.path()).is_err());
            assert_eq!(std::fs::read_to_string(path).unwrap(), before);
        }
    }

    #[test]
    fn an_externally_deleted_file_is_not_recreated() {
        let directory = tempfile::tempdir().unwrap();
        let mut store = DesktopStore::open(directory.path()).unwrap();
        let path = directory.path().join("desktop.json");
        std::fs::remove_file(&path).unwrap();
        let error = store
            .save_settings(&DesktopSettings {
                opacity: 0.8,
                ..Default::default()
            })
            .unwrap_err();
        assert!(matches!(error, DesktopError::Reset));
        assert!(!path.exists());
    }
}
