//! ReverseLookupDictionary: character-to-pinyin reverse lookup.
//!
//! Mirrors librime's rime::ReverseLookupDictionary.
//!
//! Provides the ability to look up pinyin spellings from Chinese characters.
//! Used by ReverseLookupFilter and ReverseLookupTranslator.

use std::collections::HashMap;

/// Reverse lookup dictionary: character → pinyin codes.
#[derive(Debug)]
pub struct ReverseLookupDictionary {
    /// Character → pinyin mapping (e.g., "你" → "ni").
    mapping: HashMap<String, Vec<String>>,
    /// Whether the dictionary has been loaded.
    loaded: bool,
}

impl ReverseLookupDictionary {
    pub fn new() -> Self {
        ReverseLookupDictionary {
            mapping: HashMap::new(),
            loaded: false,
        }
    }

    /// Load mappings from a character-pinyin table.
    pub fn load(&mut self, entries: &[(String, Vec<String>)]) {
        for (ch, pinyins) in entries {
            self.mapping.insert(ch.clone(), pinyins.clone());
        }
        self.loaded = true;
    }

    /// Look up the pinyin for a character.
    pub fn lookup(&self, character: &str) -> Vec<String> {
        self.mapping.get(character).cloned().unwrap_or_default()
    }

    /// Look up text and return space-separated pinyin.
    pub fn lookup_text(&self, text: &str) -> String {
        let mut result = Vec::new();
        for ch in text.chars() {
            let pinyins = self.lookup(&ch.to_string());
            if let Some(p) = pinyins.first() {
                result.push(p.clone());
            }
        }
        result.join(" ")
    }

    /// Look up stem codes for a word (single-character codes for encoding).
    /// Returns space-separated code string.
    pub fn lookup_stems(&self, text: &str) -> Option<String> {
        let mut result = Vec::new();
        for ch in text.chars() {
            let codes = self.lookup(&ch.to_string());
            if let Some(c) = codes.first() {
                result.push(c.clone());
            } else {
                return None;
            }
        }
        if result.is_empty() {
            None
        } else {
            Some(result.join(" "))
        }
    }

    /// Get the dict settings stored in the reverse lookup dictionary.
    pub fn get_dict_settings(&self) -> Option<crate::dict_settings::DictSettings> {
        // Return settings from the dictionary; in practice loaded from the
        // reverse DB metadata. For now, we return None as settings are not
        // stored in the in-memory ReverseLookupDictionary.
        None
    }

    pub fn is_loaded(&self) -> bool {
        self.loaded
    }
    pub fn entry_count(&self) -> usize {
        self.mapping.len()
    }
}

impl Default for ReverseLookupDictionary {
    fn default() -> Self {
        Self::new()
    }
}
