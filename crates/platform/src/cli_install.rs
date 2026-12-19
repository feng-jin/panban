//! Optional user-level CLI registration owned by the running Desktop install.

use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CliRegistrationState {
    Disabled,
    Current,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliRegistration {
    pub state: CliRegistrationState,
    pub path: PathBuf,
}

#[cfg(target_os = "macos")]
use crate::macos::cli as imp;
#[cfg(target_os = "windows")]
use crate::windows::cli as imp;

pub fn registration() -> Result<CliRegistration, String> {
    imp::registration()
}

pub fn install(replace_existing: bool) -> Result<String, String> {
    imp::install(replace_existing)
}

pub fn remove() -> Result<String, String> {
    imp::remove()
}
