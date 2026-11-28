//! Filesystem locations owned by Mozi.
//!
//! Mozi deliberately keeps its configuration and data separate from other
//! input methods. Nothing here falls back to `~/.config/ibus/rime` or
//! `/usr/share/rime-data`; users import rime-ice *data* into `data_dir()`.
//!
//! Overrides (used by tests and packagers):
//!
//! * `MOZI_CONFIG`     – full path to `config.yaml` (legacy)
//! * `MOZI_CONFIG_DIR` – directory that contains `config.yaml`
//! * `MOZI_DATA_DIR`   – data directory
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

/// Directory holding Mozi's configuration.
pub fn config_dir() -> PathBuf {
    if let Some(dir) = env_path("MOZI_CONFIG_DIR") {
        return dir;
    }
    if let Some(file) = env_path("MOZI_CONFIG") {
        if let Some(parent) = file.parent() {
            return parent.to_path_buf();
        }
    }
    xdg_dir("XDG_CONFIG_HOME", ".config").join("mozi")
}

/// Path to `config.yaml`.
pub fn config_path() -> PathBuf {
    if let Some(file) = env_path("MOZI_CONFIG") {
        return file;
    }
    config_dir().join("config.yaml")
}

/// Directory holding dictionaries, compiled tables and the user database.
pub fn data_dir() -> PathBuf {
    if let Some(dir) = env_path("MOZI_DATA_DIR") {
        return dir;
    }
    xdg_dir("XDG_DATA_HOME", ".local/share").join("mozi")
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

/// Move directories left behind by the pre-0.2 `yunshu` name out of the way.
///
/// The engine, the CLI and the settings dialog all call this at startup, so an
/// upgrading user keeps their configuration, dictionaries and learned words
/// without touching the filesystem by hand. An existing `mozi` directory always
/// wins: the old one is left untouched instead of being merged.
///
/// Overrides (`MOZI_CONFIG_DIR`, `MOZI_CONFIG`, `MOZI_DATA_DIR`) are honoured
/// because the roots come from the same XDG lookup as the accessors above.
pub fn migrate_legacy_dirs() {
    let config_root = xdg_dir("XDG_CONFIG_HOME", ".config");
    let data_root = xdg_dir("XDG_DATA_HOME", ".local/share");
    migrate_legacy_dirs_in(&config_root, &data_root);
}

fn migrate_legacy_dirs_in(config_root: &Path, data_root: &Path) {
    move_dir(&config_root.join("yunshu"), &config_root.join("mozi"));
    move_dir(&data_root.join("yunshu"), &data_root.join("mozi"));
}

/// `rename(2)` is instant on the same filesystem; the copy fallback covers
/// setups where `XDG_DATA_HOME` lives on another mount.
fn move_dir(from: &Path, to: &Path) {
    if !from.is_dir() || to.exists() {
        return;
    }
    if let Some(parent) = to.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match std::fs::rename(from, to) {
        Ok(()) => tracing::info!(
            from = %from.display(),
            to = %to.display(),
            "migrated legacy directory"
        ),
        Err(err) => match copy_dir(from, to) {
            Ok(()) => {
                if let Err(err) = std::fs::remove_dir_all(from) {
                    tracing::warn!(
                        path = %from.display(),
                        %err,
                        "copied legacy directory but could not remove the original"
                    );
                } else {
                    tracing::info!(
                        from = %from.display(),
                        to = %to.display(),
                        "copied legacy directory"
                    );
                }
            }
            Err(copy_err) => {
                // Never leave a half-copied destination behind: it would make
                // the next startup treat the migration as done.
                let _ = std::fs::remove_dir_all(to);
                tracing::warn!(
                    from = %from.display(),
                    %err,
                    %copy_err,
                    "could not migrate legacy directory; leaving it alone"
                );
            }
        },
    }
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let target = to.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else if file_type.is_file() {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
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

    fn temp_root(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("mozi-paths-{}-{nanos}-{name}", std::process::id()))
    }

    #[test]
    fn migrates_legacy_yunshu_dirs() {
        let root = temp_root("migrate");
        let config_root = root.join("config");
        let data_root = root.join("data");
        std::fs::create_dir_all(config_root.join("yunshu")).unwrap();
        std::fs::write(config_root.join("yunshu/config.yaml"), "version: 2\n").unwrap();
        std::fs::create_dir_all(data_root.join("yunshu/dicts")).unwrap();
        std::fs::write(data_root.join("yunshu/dicts/mini.dict.yaml"), "x\n").unwrap();

        migrate_legacy_dirs_in(&config_root, &data_root);

        assert!(config_root.join("mozi/config.yaml").is_file());
        assert!(data_root.join("mozi/dicts/mini.dict.yaml").is_file());
        assert!(!config_root.join("yunshu").exists());
        assert!(!data_root.join("yunshu").exists());

        // A second legacy directory must not clobber the migrated one.
        std::fs::create_dir_all(config_root.join("yunshu")).unwrap();
        std::fs::write(config_root.join("yunshu/config.yaml"), "stale\n").unwrap();
        migrate_legacy_dirs_in(&config_root, &data_root);
        assert_eq!(
            std::fs::read_to_string(config_root.join("mozi/config.yaml")).unwrap(),
            "version: 2\n"
        );
        assert!(config_root.join("yunshu").exists());

        std::fs::remove_dir_all(&root).unwrap();
    }
}
