//! Dictionary discovery and loading.
//!
//! The engine never compiles dictionaries itself: `yunshu-cli deploy` does that
//! offline and writes `pinyin.prism.bin` / `pinyin.table.bin` into the data
//! directory. Keeping compilation out of the engine startup path avoids the
//! "first key is slow" problem that a deploy-on-launch design has.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use yunshu_core::Dictionary;

/// `$XDG_DATA_HOME/yunshu`, falling back to `~/.local/share/yunshu`.
pub fn data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("YUNSHU_DATA_DIR") {
        if !dir.trim().is_empty() {
            return PathBuf::from(dir);
        }
    }
    let base = std::env::var("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|_| std::env::var("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(|_| PathBuf::from("."));
    base.join("yunshu")
}

pub fn prism_path(dir: &Path) -> PathBuf {
    dir.join("pinyin.prism.bin")
}

pub fn table_path(dir: &Path) -> PathBuf {
    dir.join("pinyin.table.bin")
}

/// Load the deployed dictionary. Returns `None` when it has not been deployed.
pub fn load(dir: &Path) -> Option<Arc<Dictionary>> {
    let (prism, table) = (prism_path(dir), table_path(dir));
    if !prism.exists() || !table.exists() {
        tracing::warn!(
            data_dir = %dir.display(),
            "no deployed dictionary; run `yunshu-cli deploy` for real candidates"
        );
        return None;
    }
    match Dictionary::load(&prism, &table) {
        Ok(dict) => {
            tracing::info!(
                data_dir = %dir.display(),
                syllables = dict.prism().num_syllables(),
                tables = dict.num_tables(),
                "dictionary loaded"
            );
            Some(Arc::new(dict))
        }
        Err(err) => {
            tracing::error!(error = %err, "failed to load dictionary");
            None
        }
    }
}
