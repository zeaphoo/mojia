//! Filesystem locations owned by the Mojia input method.
//!
//! Layout (XDG):
//!
//! ```text
//! $XDG_CONFIG_HOME/mojia/ime/config.yaml
//! $XDG_DATA_HOME/mojia/ime/{dicts,build,userdb,opencc}
//! ```
//!
//! The extra `ime/` level exists because `~/.config/mojia` is shared by the
//! whole desktop: the Shell already keeps `dock.conf` there, and the terminal,
//! file manager and settings app will each get their own subdirectory. An
//! input method that squatted on the top-level directory would collide with
//! every one of them.
//!
//! Mojia deliberately never falls back to `~/.config/ibus/rime` or
//! `/usr/share/rime-data`; users import rime-ice *data* into [`data_dir`].
//!
//! Overrides (tests and packagers). The `MOJIA_IME_*` names win; the historic
//! `MOJIA_*` names are still honoured so existing scripts keep working:
//!
//! * `MOJIA_IME_CONFIG` / `MOJIA_CONFIG`           – full path to `config.yaml`
//! * `MOJIA_IME_CONFIG_DIR` / `MOJIA_CONFIG_DIR`   – directory of `config.yaml`
//! * `MOJIA_IME_DATA_DIR` / `MOJIA_DATA_DIR`       – data directory
//! * `XDG_CONFIG_HOME` / `XDG_DATA_HOME`           – standard fallbacks

use std::path::{Path, PathBuf};

/// First of `names` that is set and non-empty.
fn env_path(names: &[&str]) -> Option<PathBuf> {
    names.iter().find_map(|name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| !path.as_os_str().is_empty())
    })
}

fn xdg_dir(env: &str, home_suffix: &str) -> PathBuf {
    if let Some(dir) = env_path(&[env]) {
        return dir;
    }
    if let Some(home) = env_path(&["HOME"]) {
        return home.join(home_suffix);
    }
    PathBuf::from(".")
}

fn legacy_home(suffix: &str) -> Option<PathBuf> {
    env_path(&["HOME"]).map(|home| home.join(suffix))
}

/// Directory holding Mojia IME's configuration.
pub fn config_dir() -> PathBuf {
    if let Some(dir) = env_path(&["MOJIA_IME_CONFIG_DIR", "MOJIA_CONFIG_DIR"]) {
        return dir;
    }
    if let Some(file) = env_path(&["MOJIA_IME_CONFIG", "MOJIA_CONFIG"]) {
        if let Some(parent) = file.parent() {
            return parent.to_path_buf();
        }
    }
    xdg_dir("XDG_CONFIG_HOME", ".config").join("mojia/ime")
}

/// Path to `config.yaml`.
pub fn config_path() -> PathBuf {
    if let Some(file) = env_path(&["MOJIA_IME_CONFIG", "MOJIA_CONFIG"]) {
        return file;
    }
    config_dir().join("config.yaml")
}

/// Directory holding dictionaries, compiled tables and the user database.
pub fn data_dir() -> PathBuf {
    if let Some(dir) = env_path(&["MOJIA_IME_DATA_DIR", "MOJIA_DATA_DIR"]) {
        return dir;
    }
    xdg_dir("XDG_DATA_HOME", ".local/share").join("mojia/ime")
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

/// Subdirectories that belong to the input method inside the data directory.
const IME_DATA_SUBDIRS: [&str; 4] = ["dicts", "build", "userdb", "opencc"];

/// Move a pre-`mojia/ime` layout into the namespaced one. Idempotent, cheap
/// when there is nothing to do, and never fatal: on failure the old location
/// simply stays in use and the user is told where the data lives.
///
/// This exists because Mojia IME shipped first and therefore squatted on
/// `~/.config/mojia` and `~/.local/share/mojia`; the desktop needs those
/// directories for itself (`dock.conf`, future component state).
pub fn migrate_legacy_layout() {
    // Explicit overrides are the caller's business, not ours.
    if env_path(&["MOJIA_IME_CONFIG", "MOJIA_CONFIG"]).is_some()
        || env_path(&["MOJIA_IME_CONFIG_DIR", "MOJIA_CONFIG_DIR"]).is_some()
        || env_path(&["MOJIA_IME_DATA_DIR", "MOJIA_DATA_DIR"]).is_some()
    {
        return;
    }

    // config.yaml: move the single file, leave every other component's file in
    // `~/.config/mojia` untouched.
    let new_config = config_path();
    if !new_config.exists() {
        if let Some(old_config) = legacy_home(".config/mojia/config.yaml") {
            if old_config.exists() && ensure_dir(&new_config_parent(&new_config)).is_ok() {
                if let Err(err) = std::fs::rename(&old_config, &new_config) {
                    tracing::warn!(error = %err, to = %new_config.display(), "config migration failed");
                } else {
                    tracing::info!(from = %old_config.display(), to = %new_config.display(), "migrated config");
                }
            }
        }
    }

    // Data: move only the subdirectories we own, then drop the old directory
    // if it is empty (someone else's files keep it alive).
    let new_data = data_dir();
    if let Some(old_data) = legacy_home(".local/share/mojia") {
        if old_data.is_dir() && new_data != old_data {
            for sub in IME_DATA_SUBDIRS {
                let from = old_data.join(sub);
                let to = new_data.join(sub);
                if !from.exists() || to.exists() {
                    continue;
                }
                if ensure_dir(&new_data).is_err() {
                    break;
                }
                match std::fs::rename(&from, &to) {
                    Ok(()) => tracing::info!(from = %from.display(), to = %to.display(), "migrated data"),
                    Err(err) => {
                        tracing::warn!(error = %err, from = %from.display(), "data migration failed")
                    }
                }
            }
            let _ = std::fs::remove_dir(&old_data);
        }
    }
}

fn new_config_parent(path: &Path) -> PathBuf {
    path.parent().map(Path::to_path_buf).unwrap_or_default()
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

    #[test]
    fn paths_are_namespaced_under_mojia_ime() {
        if env_path(&["MOJIA_IME_DATA_DIR", "MOJIA_DATA_DIR"]).is_none() {
            assert!(data_dir().ends_with("mojia/ime"));
        }
        if env_path(&["MOJIA_IME_CONFIG", "MOJIA_CONFIG"]).is_none()
            && env_path(&["MOJIA_IME_CONFIG_DIR", "MOJIA_CONFIG_DIR"]).is_none()
        {
            assert!(config_dir().ends_with("mojia/ime"));
        }
    }
}
