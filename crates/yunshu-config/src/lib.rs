//! `~/.config/yunshu/config.yaml`.
//!
//! Shared by the engine (reads/toggles) and the settings dialog (edits).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Convert committed ASCII letters/digits/symbols to full-width forms.
    pub full_width: bool,
    /// Convert punctuation typed in Chinese mode (，。 etc).
    pub full_punct: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            full_width: false,
            full_punct: true,
        }
    }
}

/// Override path for tests/packagers: `$YUNSHU_CONFIG`.
pub fn path() -> PathBuf {
    if let Ok(path) = std::env::var("YUNSHU_CONFIG") {
        if !path.trim().is_empty() {
            return PathBuf::from(path);
        }
    }
    let base = std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|_| std::env::var("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|_| PathBuf::from("."));
    base.join("yunshu").join("config.yaml")
}

impl Config {
    /// Load from disk, falling back to defaults.
    pub fn load() -> Self {
        let path = path();
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Self::default();
        };
        match serde_yaml::from_str(&text) {
            Ok(config) => config,
            Err(err) => {
                tracing::warn!(%err, path = %path.display(), "invalid config, using defaults");
                Self::default()
            }
        }
    }

    /// Persist to disk (creating the directory if needed).
    pub fn save(&self) -> std::io::Result<()> {
        let path = path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_yaml::to_string(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
        std::fs::write(path, text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults() {
        let config = Config::default();
        assert!(!config.full_width);
        assert!(config.full_punct);
    }

    #[test]
    fn roundtrip() {
        let dir = std::env::temp_dir().join(format!("yunshu-config-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.yaml");
        unsafe { std::env::set_var("YUNSHU_CONFIG", &path) };
        let config = Config { full_width: true, full_punct: false };
        config.save().unwrap();
        let loaded = Config::load();
        unsafe { std::env::remove_var("YUNSHU_CONFIG") };
        assert!(loaded.full_width);
        assert!(!loaded.full_punct);
    }
}
