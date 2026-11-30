//! Resource management: file path resolution for data files.
//!
//! Mirrors librime's `rime/resource.h` and `rime/resource.cc`

use std::path::{Path, PathBuf};

/// Describes a resource type (name, prefix, suffix).
#[derive(Debug, Clone)]
pub struct ResourceType {
    pub name: String,
    pub prefix: String,
    pub suffix: String,
}

impl ResourceType {
    pub fn new(name: &str, prefix: &str, suffix: &str) -> Self {
        ResourceType {
            name: name.to_string(),
            prefix: prefix.to_string(),
            suffix: suffix.to_string(),
        }
    }
}

impl Default for ResourceType {
    fn default() -> Self {
        ResourceType {
            name: String::new(),
            prefix: String::new(),
            suffix: String::new(),
        }
    }
}

/// Resolves resource IDs to file paths.
pub trait ResourceResolver: Send + Sync {
    /// Resolve a resource ID to an absolute file path.
    fn resolve_path(&self, resource_id: &str) -> PathBuf;

    /// Convert a file path to a resource ID (strip prefix/suffix).
    fn to_resource_id(&self, file_path: &str) -> String {
        let path_str = Path::new(file_path).to_string_lossy().to_string();
        let has_prefix = path_str.starts_with(&self.type_prefix());
        let has_suffix = path_str.ends_with(&self.type_suffix());

        let start = if has_prefix {
            self.type_prefix().len()
        } else {
            0
        };
        let end = if has_suffix {
            path_str.len() - self.type_suffix().len()
        } else {
            path_str.len()
        };

        path_str[start..end].to_string()
    }

    /// Convert a resource ID to a file path string.
    fn to_file_path(&self, resource_id: &str) -> String {
        let path = Path::new(resource_id);
        let missing_prefix =
            !path.has_root() && !path.to_string_lossy().starts_with(&self.type_prefix());
        let missing_suffix = !resource_id.ends_with(&self.type_suffix());

        let mut result = String::new();
        if missing_prefix {
            result.push_str(&self.type_prefix());
        }
        result.push_str(resource_id);
        if missing_suffix {
            result.push_str(&self.type_suffix());
        }
        result
    }

    /// Get the root path.
    fn root_path(&self) -> PathBuf;

    /// Get the type prefix.
    fn type_prefix(&self) -> &str;

    /// Get the type suffix.
    fn type_suffix(&self) -> &str;
}

/// Basic resource resolver with a single root path.
pub struct BasicResourceResolver {
    r#type: ResourceType,
    root_path: PathBuf,
}

impl BasicResourceResolver {
    pub fn new(r#type: ResourceType, root_path: PathBuf) -> Self {
        BasicResourceResolver { r#type, root_path }
    }
}

impl ResourceResolver for BasicResourceResolver {
    fn resolve_path(&self, resource_id: &str) -> PathBuf {
        let path_str = format!(
            "{}{}{}",
            self.r#type.prefix, resource_id, self.r#type.suffix
        );
        let p = Path::new(&path_str);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            self.root_path.join(&path_str)
        }
    }

    fn root_path(&self) -> PathBuf {
        self.root_path.clone()
    }

    fn type_prefix(&self) -> &str {
        &self.r#type.prefix
    }

    fn type_suffix(&self) -> &str {
        &self.r#type.suffix
    }
}

/// Resource resolver with a fallback path.
pub struct FallbackResourceResolver {
    r#type: ResourceType,
    root_path: PathBuf,
    fallback_root_path: PathBuf,
}

impl FallbackResourceResolver {
    pub fn new(r#type: ResourceType, root_path: PathBuf, fallback_root_path: PathBuf) -> Self {
        FallbackResourceResolver {
            r#type,
            root_path,
            fallback_root_path,
        }
    }
}

impl ResourceResolver for FallbackResourceResolver {
    fn resolve_path(&self, resource_id: &str) -> PathBuf {
        let default_path = {
            let path_str = format!(
                "{}{}{}",
                self.r#type.prefix, resource_id, self.r#type.suffix
            );
            let p = Path::new(&path_str);
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                self.root_path.join(&path_str)
            }
        };

        if !default_path.exists() {
            let fallback_path_str = format!(
                "{}{}{}",
                self.r#type.prefix, resource_id, self.r#type.suffix
            );
            let fallback_path = Path::new(&fallback_path_str);
            let fallback = if fallback_path.is_absolute() {
                fallback_path.to_path_buf()
            } else {
                self.fallback_root_path.join(&fallback_path_str)
            };
            if fallback.exists() {
                return fallback;
            }
        }

        default_path
    }

    fn root_path(&self) -> PathBuf {
        self.root_path.clone()
    }

    fn type_prefix(&self) -> &str {
        &self.r#type.prefix
    }

    fn type_suffix(&self) -> &str {
        &self.r#type.suffix
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn resolve_path() {
        let rt = ResourceType::new("minerals", "not_", ".minerals");
        let rr = BasicResourceResolver::new(rt, PathBuf::from("/starcraft"));
        let actual = rr.resolve_path("enough");
        assert!(actual.is_absolute());
        assert!(actual.to_string_lossy().contains("not_enough"));
        assert!(actual.to_string_lossy().contains(".minerals"));
    }

    #[test]
    fn fallback_root_path() {
        let rt = ResourceType::new("minerals", "not_", ".minerals");
        let rr =
            FallbackResourceResolver::new(rt, PathBuf::from("/tmp/a"), PathBuf::from("/tmp/b"));
        let actual = rr.resolve_path("present");
        assert!(actual.to_string_lossy().contains("present"));
        assert!(actual.to_string_lossy().contains("not_"));
    }

    #[test]
    fn to_resource_id() {
        let rt = ResourceType::new("config", "", ".yaml");
        let rr = BasicResourceResolver::new(rt, PathBuf::from("."));
        assert_eq!("my_config", rr.to_resource_id("my_config.yaml"));
    }
}

/// Best-effort OpenCC data directory used by the engine.
///
/// The frontend sets `MOJIA_IME_DATA_DIR` (`MOJIA_DATA_DIR` before the crate
/// was namespaced); when absent we fall back to the standard XDG location.
/// Kept here so core components do not need to depend on the config crate.
pub fn data_opencc_dir() -> std::path::PathBuf {
    for var in ["MOJIA_IME_DATA_DIR", "MOJIA_DATA_DIR"] {
        if let Ok(dir) = std::env::var(var) {
            if !dir.trim().is_empty() {
                return std::path::PathBuf::from(dir).join("opencc");
            }
        }
    }
    let base = std::env::var("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|_| {
            std::env::var("HOME").map(|h| std::path::PathBuf::from(h).join(".local/share"))
        })
        .unwrap_or_else(|_| std::path::PathBuf::from("."));
    base.join("mojia").join("ime").join("opencc")
}

/// Process-wide OpenCC backend shared by every engine/context.
///
/// Building the OpenCC dictionaries is expensive; doing it for each input
/// context caused a noticeable first-key delay when opening a new app.
///
/// Each preset (rime's `opencc_config`: `s2t.json`, `emoji.json`, ...) is one
/// table set and is loaded once. Sharing a single merged table between
/// emoji and traditionalization would leak emoji into simplified candidates.
pub fn shared_opencc_preset(preset: &str) -> Option<std::sync::Arc<crate::gear::Opencc>> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    static OPENCC: OnceLock<Mutex<HashMap<String, Option<std::sync::Arc<crate::gear::Opencc>>>>> =
        OnceLock::new();
    let cache = OPENCC.get_or_init(|| Mutex::new(HashMap::new()));
    let mut cache = cache.lock().unwrap_or_else(|error| error.into_inner());
    cache
        .entry(preset.to_string())
        .or_insert_with(|| {
            let opencc = crate::gear::Opencc::for_preset(&data_opencc_dir(), preset);
            if opencc.is_empty() {
                None
            } else {
                Some(std::sync::Arc::new(opencc))
            }
        })
        .clone()
}

/// Traditional ↔ simplified conversion (`s2t`), the default preset.
pub fn shared_opencc() -> Option<std::sync::Arc<crate::gear::Opencc>> {
    shared_opencc_preset("s2t")
}

/// Bigram language model (`grammar.bin`), if one has been built.
///
/// Built offline by `mojia-ime-cli grammar build`; without it the sentence
/// composer falls back to dictionary weights.
pub fn shared_bigram_grammar() -> Option<std::sync::Arc<crate::gear::BigramModel>> {
    use std::sync::OnceLock;
    static MODEL: OnceLock<Option<std::sync::Arc<crate::gear::BigramModel>>> = OnceLock::new();
    MODEL
        .get_or_init(|| {
            let path = data_opencc_dir()
                .parent()
                .map(|dir| dir.join("grammar.bin"))
                .unwrap_or_default();
            match crate::gear::BigramModel::load(&path) {
                Ok(model) => {
                    log::info!(
                        "language model loaded: {} unigrams, {} bigrams",
                        model.unigrams(),
                        model.bigrams()
                    );
                    Some(model)
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
                Err(err) => {
                    log::warn!("cannot load {}: {err}", path.display());
                    None
                }
            }
        })
        .clone()
}

/// Punctuation and symbol tables, loaded once per process.
///
/// Reads `punctuation.yaml` and `symbols_v.yaml` from the data directory on
/// top of the mappings rime-ice ships in `default.yaml`; an absent file simply
/// leaves the built-in table in place.
pub fn shared_punct_table() -> std::sync::Arc<crate::gear::PunctTable> {
    use std::sync::OnceLock;
    static TABLE: OnceLock<std::sync::Arc<crate::gear::PunctTable>> = OnceLock::new();
    TABLE
        .get_or_init(|| {
            let dir = data_opencc_dir()
                .parent()
                .map(std::path::Path::to_path_buf)
                .unwrap_or_default();
            std::sync::Arc::new(crate::gear::PunctTable::load(&dir))
        })
        .clone()
}
