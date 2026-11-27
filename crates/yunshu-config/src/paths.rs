//! Filesystem locations owned by Yunshu.
//!
//! Yunshu deliberately keeps its configuration and data separate from other
//! input methods. Nothing here falls back to `~/.config/ibus/rime` or
//! `/usr/share/rime-data`; users import rime-ice *data* into `data_dir()`.
//!
//! Overrides (used by tests and packagers):
//!
//! * `YUNSHU_CONFIG`     – full path to `config.yaml` (legacy)
//! * `YUNSHU_CONFIG_DIR` – directory that contains `config.yaml`
//! * `YUNSHU_DATA_DIR`   – data directory
//! * `XDG_CONFIG_HOME` / `XDG_DATA_HOME` – standard fallbacks

use std::path::{Path, PathBuf};

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
}

fn xdg_dir(env: &str, home_suffix: &str) -> PathBuf {
    if let Some(dir) = env_path(env) {
        return dir;
    }
    if let Some(home) = env_path("HOME") {
        return home.join(home_suffix);
    }
    PathBuf::from(".")
}

/// Directory holding Yunshu's configuration.
pub fn config_dir() -> PathBuf {
    if let Some(dir) = env_path("YUNSHU_CONFIG_DIR") {
        return dir;
    }
    if let Some(file) = env_path("YUNSHU_CONFIG") {
        if let Some(parent) = file.parent() {
            return parent.to_path_buf();
        }
    }
    xdg_dir("XDG_CONFIG_HOME", ".config").join("yunshu")
}

/// Path to `config.yaml`.
pub fn config_path() -> PathBuf {
    if let Some(file) = env_path("YUNSHU_CONFIG") {
        return file;
    }
    config_dir().join("config.yaml")
}

/// Directory holding dictionaries, compiled tables and the user database.
pub fn data_dir() -> PathBuf {
    if let Some(dir) = env_path("YUNSHU_DATA_DIR") {
        return dir;
    }
    xdg_dir("XDG_DATA_HOME", ".local/share").join("yunshu")
}

/// Source dictionaries copied in from rime-ice (`.dict.yaml`, custom phrases).
pub fn dict_dir() -> PathBuf {
    data_dir().join("dicts")
}

/// Compiled artefacts (`*.prism.bin`, `*.table.bin`).
pub fn build_dir() -> PathBuf {
    data_dir().join("build")
}

/// Learned user dictionary.
pub fn userdb_dir() -> PathBuf {
    data_dir().join("userdb")
}

/// OpenCC conversion data copied in from rime-ice.
pub fn opencc_dir() -> PathBuf {
    data_dir().join("opencc")
}

/// Create a directory and return it.
pub fn ensure_dir(path: &Path) -> std::io::Result<&Path> {
    std::fs::create_dir_all(path)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_under_data_dir() {
        let data = data_dir();
        assert!(dict_dir().starts_with(&data));
        assert!(build_dir().starts_with(&data));
        assert!(userdb_dir().starts_with(&data));
        assert!(opencc_dir().starts_with(&data));
    }

    #[test]
    fn config_path_is_file() {
        assert_eq!(config_path().file_name().unwrap(), "config.yaml");
    }
}
