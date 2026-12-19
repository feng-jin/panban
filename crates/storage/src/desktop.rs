use std::{
    collections::BTreeMap,
    io::Write,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{StorageError, Store, StoredSettings, StoredWindow};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesktopSettings {
    pub always_on_top: bool,
    pub opacity: f32,
    pub detail_opacity: f32,
    pub passthrough: bool,
    pub compact: bool,
    pub locked: bool,
    pub display_style: String,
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
            compact: true,
            locked: false,
            display_style: "discreet".into(),
            compact_width: 150.0,
            standard_width: 248.0,
            launch_at_login: false,
        }
    }
}

impl From<StoredSettings> for DesktopSettings {
    fn from(settings: StoredSettings) -> Self {
        Self {
            always_on_top: settings.always_on_top,
            opacity: settings.opacity,
            detail_opacity: settings.detail_opacity,
            passthrough: settings.passthrough,
            compact: settings.compact,
            locked: settings.locked,
            display_style: settings.display_style,
            compact_width: settings.compact_width,
            standard_width: settings.standard_width,
            launch_at_login: settings.launch_at_login,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct DesktopFile {
    settings: DesktopSettings,
    windows: BTreeMap<String, StoredWindow>,
}

pub struct DesktopStore {
    path: PathBuf,
    file: DesktopFile,
}

impl DesktopStore {
    pub fn open(profile_root: &Path) -> Result<Self, StorageError> {
        let path = profile_root.join("desktop.json");
        if path.exists() {
            let text = std::fs::read_to_string(&path)
                .map_err(|error| StorageError::Open(format!("{}: {error}", path.display())))?;
            let file = serde_json::from_str(&text)
                .map_err(|error| StorageError::Corrupt(format!("desktop settings: {error}")))?;
            return Ok(Self { path, file });
        }

        let legacy_path = profile_root.join("panban.sqlite3");
        let file = if legacy_path.exists() {
            let legacy = Store::open_readonly(&legacy_path)?;
            let settings = legacy.load_settings()?.into();
            let mut windows = BTreeMap::new();
            for name in ["main", "detail"] {
                if let Some(window) = legacy.load_window(name)? {
                    windows.insert(name.to_string(), window);
                }
            }
            DesktopFile { settings, windows }
        } else {
            DesktopFile {
                settings: DesktopSettings::default(),
                windows: BTreeMap::new(),
            }
        };
        let mut store = Self { path, file };
        store.persist()?;
        Ok(store)
    }

    pub fn settings(&self) -> &DesktopSettings {
        &self.file.settings
    }

    pub fn save_settings(&mut self, settings: &DesktopSettings) -> Result<(), StorageError> {
        let previous = self.file.settings.clone();
        self.file.settings = settings.clone();
        if let Err(error) = self.persist() {
            self.file.settings = previous;
            return Err(error);
        }
        Ok(())
    }

    pub fn load_window(&self, name: &str) -> Option<StoredWindow> {
        self.file.windows.get(name).copied()
    }

    pub fn save_window(&mut self, name: &str, window: StoredWindow) -> Result<(), StorageError> {
        let previous = self.file.windows.insert(name.to_string(), window);
        if let Err(error) = self.persist() {
            if let Some(previous) = previous {
                self.file.windows.insert(name.to_string(), previous);
            } else {
                self.file.windows.remove(name);
            }
            return Err(error);
        }
        Ok(())
    }

    fn persist(&mut self) -> Result<(), StorageError> {
        let parent = self.path.parent().ok_or_else(|| {
            StorageError::Open(format!("{} has no parent directory", self.path.display()))
        })?;
        std::fs::create_dir_all(parent)
            .map_err(|error| StorageError::Open(format!("{}: {error}", parent.display())))?;
        let bytes = serde_json::to_vec_pretty(&self.file)
            .map_err(|error| StorageError::Corrupt(format!("desktop settings: {error}")))?;
        let mut temporary = tempfile::NamedTempFile::new_in(parent)
            .map_err(|error| StorageError::Open(error.to_string()))?;
        temporary
            .write_all(&bytes)
            .and_then(|()| temporary.as_file().sync_all())
            .map_err(|error| StorageError::Open(error.to_string()))?;
        temporary
            .persist(&self.path)
            .map_err(|error| StorageError::Open(error.to_string()))?;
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
}
