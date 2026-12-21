//! Extensions of Cascade IDE.

use std::path::PathBuf;

pub(crate) use cascade_ide_term::process;

pub mod diagnostics;
pub mod extensions;
pub mod jetbrains;
pub mod languages;
pub mod vscode;

pub fn config_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("CASCADE_IDE_CONFIG_DIR") {
        return PathBuf::from(dir);
    }
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
    };
    base.unwrap_or_else(|| PathBuf::from(".")).join("cascade-ide")
}
