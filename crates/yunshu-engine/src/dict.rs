//! Dictionary discovery and loading.
//!
//! The engine never compiles dictionaries itself: `yunshu-cli deploy` does that
//! offline and writes `pinyin.prism.bin` / `pinyin.table.bin` into the data
//! directory. Keeping compilation out of the engine startup path avoids the
//! "first key is slow" problem that a deploy-on-launch design has.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use yunshu_core::Dictionary;

/// `$YUNSHU_DATA_DIR`, `$XDG_DATA_HOME/yunshu`, or `~/.local/share/yunshu`.
pub fn data_dir() -> PathBuf {
    yunshu_config::paths::data_dir()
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

// ── Learned user dictionary ────────────────────────────────────────────
//
// One in-memory copy is shared by every input context of the process (the
// factory hands it to each engine), and it is written back from a background
// thread: rewriting the whole user database on every commit used to block the
// key-handling thread for milliseconds and made the IME feel stuck.

use std::sync::RwLock;
use std::time::Duration;

use yunshu_core::dict::user_dictionary::UserDictionary;

/// How often the flusher looks for dirty user dictionaries.
const FLUSH_INTERVAL: Duration = Duration::from_secs(1);

/// Load (or create) the user dictionary used by every input context.
///
/// `dir` is the directory holding the database file (see
/// `yunshu_config::paths::userdb_dir()`).
pub fn load_user_dict(
    dictionary: Option<&Dictionary>,
    dir: &Path,
) -> Option<Arc<RwLock<UserDictionary>>> {
    let path = dir.join("pinyin.userdb");
    match yunshu_core::load_user_dictionary(dictionary, &path) {
        Some(dict) => {
            tracing::info!(path = %path.display(), "user dictionary loaded");
            Some(dict)
        }
        None => {
            tracing::warn!(path = %path.display(), "failed to load user dictionary");
            None
        }
    }
}

/// Start the background flusher for `user_dict`.
///
/// The thread lives for the whole process; it only touches the dictionary when
/// it is dirty, and it never blocks a composing engine (`try_write`).
pub fn spawn_user_dict_flusher(user_dict: Arc<RwLock<UserDictionary>>) {
    let spawned = std::thread::Builder::new()
        .name("yunshu-userdb".to_string())
        .spawn(move || loop {
            std::thread::sleep(FLUSH_INTERVAL);
            let Ok(mut dict) = user_dict.try_write() else {
                continue;
            };
            if !dict.is_dirty() {
                continue;
            }
            if !dict.flush_if_dirty() {
                tracing::warn!("failed to flush user dictionary");
            }
        });
    if let Err(err) = spawned {
        tracing::warn!(error = %err, "failed to spawn user dictionary flusher");
    }
}
