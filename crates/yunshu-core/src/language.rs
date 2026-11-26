//! Language: language-specific configuration and behaviors.
//!
//! Mirrors librime's rime::Language.
//!
//! Provides metadata and configuration for specific languages / schemas,
//! such as whether the language uses Chinese characters, dictionary names,
//! and display names.

/// Language metadata associated with a schema.
#[derive(Debug, Clone)]
pub struct Language {
    /// Schema ID (e.g. "pinyin", "luna_pinyin", "terra_pinyin").
    pub schema_id: String,
    /// Display name (e.g. "拼音", "朙月拼音").
    pub name: String,
    /// Whether this language uses Chinese characters.
    pub is_chinese: bool,
}

impl Language {
    pub fn new(schema_id: &str, name: &str) -> Self {
        Language {
            schema_id: schema_id.to_string(),
            name: name.to_string(),
            is_chinese: true,
        }
    }

    /// Create a standard pinyin language entry.
    pub fn pinyin() -> Self {
        Language {
            schema_id: "pinyin".to_string(),
            name: "拼音".to_string(),
            is_chinese: true,
        }
    }

    /// Create an ASCII/English language entry.
    pub fn ascii() -> Self {
        Language {
            schema_id: "ascii".to_string(),
            name: "ASCII".to_string(),
            is_chinese: false,
        }
    }
}
