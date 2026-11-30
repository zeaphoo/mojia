//! Dictionary discovery and loading.
//!
//! The engine never compiles dictionaries itself: `mojia-ime-cli deploy` does that
//! offline and writes one `<name>.prism.bin` / `<name>.table.bin` pair per
//! dictionary into the data directory. Keeping compilation out of the engine
//! startup path avoids the "first key is slow" problem that a
//! deploy-on-launch design has.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use mojia_ime_config::Config;
use mojia_ime_core::{Dictionary, DictionarySet};

/// Artifacts written before dictionaries had names.
pub const LEGACY_NAME: &str = "pinyin";

/// `$MOJIA_IME_DATA_DIR`, `$XDG_DATA_HOME/mojia/ime`, or `~/.local/share/mojia/ime`.
pub fn data_dir() -> PathBuf {
    mojia_ime_config::paths::data_dir()
}

pub fn prism_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.prism.bin"))
}

pub fn table_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.table.bin"))
}

/// Dictionary names the configuration asks for, the pinyin one first.
pub fn requested_names(config: &Config) -> Vec<String> {
    let mut names = vec![config.script_translator.dictionary.clone()];
    for instance in config.translators.values() {
        let name = instance.dictionary.trim();
        if !name.is_empty() && !names.iter().any(|existing| existing == name) {
            names.push(name.to_string());
        }
    }
    names
}

/// Names of the dictionaries that are actually deployed in `dir`.
pub fn deployed_names(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
        .filter_map(|name| name.strip_suffix(".prism.bin").map(str::to_string))
        .filter(|name| table_path(dir, name).exists())
        .collect();
    names.sort();
    names
}

/// Load one deployed dictionary by name.
pub fn load_named(dir: &Path, name: &str) -> Option<Arc<Dictionary>> {
    let (prism, table) = (prism_path(dir, name), table_path(dir, name));
    if !prism.exists() || !table.exists() {
        return None;
    }
    match Dictionary::load(&prism, &table) {
        Ok(dict) => {
            tracing::info!(
                dictionary = name,
                syllables = dict.prism().num_syllables(),
                tables = dict.num_tables(),
                "dictionary loaded"
            );
            Some(Arc::new(dict))
        }
        Err(err) => {
            tracing::error!(dictionary = name, error = %err, "failed to load dictionary");
            None
        }
    }
}

/// Load every dictionary the configuration names.
///
/// The pinyin dictionary (`script_translator.dictionary`) becomes the primary
/// one: it backs the fallback query and the user dictionary. Deployment made
/// before dictionaries were named is still picked up (`pinyin.*`, or a single
/// pair in the directory) so an upgrade does not silently lose candidates.
pub fn load_set(dir: &Path, config: &Config) -> Option<Arc<DictionarySet>> {
    let mut set = DictionarySet::new();

    let primary_name = config.script_translator.dictionary.clone();
    for name in requested_names(config) {
        match load_named(dir, &name) {
            Some(dictionary) => set.insert(name, dictionary),
            // Optional dictionaries (English, phrases) are simply absent when
            // the user did not import them; only the pinyin one is reported.
            None if name == primary_name => tracing::warn!(
                dictionary = %name,
                data_dir = %dir.display(),
                "primary dictionary is not deployed"
            ),
            None => tracing::debug!(dictionary = %name, "optional dictionary is not deployed"),
        }
    }

    if set.is_empty() {
        if let Some(dictionary) = load_named(dir, LEGACY_NAME) {
            set.insert(LEGACY_NAME, dictionary);
        }
    }
    if set.is_empty() {
        if let Some(name) = deployed_names(dir).into_iter().next() {
            if let Some(dictionary) = load_named(dir, &name) {
                set.insert(name, dictionary);
            }
        }
    }
    if set.is_empty() {
        tracing::warn!(
            data_dir = %dir.display(),
            "no deployed dictionary; run `mojia-ime-cli deploy` for real candidates"
        );
        return None;
    }

    let wanted_primary = config.script_translator.dictionary.clone();
    if !set.set_primary(&wanted_primary) && !set.set_primary(LEGACY_NAME) {
        // `deploy --mini` or a single-dictionary deployment: whatever loaded
        // is the pinyin one, and the first insert already became the primary.
        if set.len() == 1 {
            tracing::info!(
                dictionary = %wanted_primary,
                "using the only deployed dictionary as the primary"
            );
        } else {
            tracing::warn!(
                dictionary = %wanted_primary,
                "primary dictionary missing, falling back to another deployed one"
            );
        }
    }

    tracing::info!(
        data_dir = %dir.display(),
        dictionaries = ?set.names().collect::<Vec<_>>(),
        "dictionaries loaded"
    );
    Some(Arc::new(set))
}

// ── Learned user dictionary ────────────────────────────────────────────
//
// One in-memory copy is shared by every input context of the process (the
// factory hands it to each engine), and it is written back from a background
// thread: rewriting the whole user database on every commit used to block the
// key-handling thread for milliseconds and made the IME feel stuck.

use std::sync::{Mutex, RwLock};
use std::time::Duration;

use mojia_ime_core::dict::user_dictionary::UserDictionary;
use mojia_ime_core::gear::PersonalGrammar;

/// How often the flusher looks for dirty user dictionaries.
const FLUSH_INTERVAL: Duration = Duration::from_secs(1);

/// Load (or create) the user dictionary used by every input context.
///
/// `dir` is the directory holding the database file (see
/// `mojia_ime_config::paths::userdb_dir()`).
pub fn load_user_dict(
    dictionary: Option<&Dictionary>,
    dir: &Path,
) -> Option<Arc<RwLock<UserDictionary>>> {
    let path = dir.join("pinyin.userdb");
    match mojia_ime_core::load_user_dictionary(dictionary, &path) {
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

/// Load the personal bigram model (`<data>/user_grammar.tsv`).
///
/// It records the word pairs this user actually commits, which is the only
/// context a local engine has: there is no cloud corpus and no surrounding
/// text.
pub fn load_personal_grammar(dir: &Path) -> Arc<Mutex<PersonalGrammar>> {
    let path = dir.join("user_grammar.tsv");
    let model = PersonalGrammar::load(&path);
    tracing::info!(
        path = %path.display(),
        pairs = model.len(),
        "personal grammar loaded"
    );
    Arc::new(Mutex::new(model))
}

/// Start a background flusher for the personal grammar.
pub fn spawn_personal_grammar_flusher(model: Arc<Mutex<PersonalGrammar>>) {
    let spawned = std::thread::Builder::new()
        .name("mojia-personal-grammar".to_string())
        .spawn(move || loop {
            std::thread::sleep(FLUSH_INTERVAL);
            let Ok(mut model) = model.try_lock() else {
                continue;
            };
            if model.is_dirty() && !model.save() {
                tracing::warn!("failed to flush the personal grammar");
            }
        });
    if let Err(err) = spawned {
        tracing::warn!(error = %err, "failed to spawn personal grammar flusher");
    }
}

/// Start the background flusher for `user_dict`.
///
/// The thread lives for the whole process; it only touches the dictionary when
/// it is dirty, and it never blocks a composing engine (`try_write`).
pub fn spawn_user_dict_flusher(user_dict: Arc<RwLock<UserDictionary>>) {
    let spawned = std::thread::Builder::new()
        .name("mojia-userdb".to_string())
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
