//! PresetVocabulary: built-in word frequency data.
//!
//! Mirrors librime's rime::PresetVocabulary.
//!
//! Provides preset word frequency data used for initial ranking
//! before user dictionary learning has accumulated enough data.

use std::collections::HashMap;

/// Preset vocabulary entry.
#[derive(Debug, Clone)]
pub struct VocabEntry {
    pub text: String,
    pub weight: f64,
}

/// Preset vocabulary: built-in word frequency data.
#[derive(Debug)]
pub struct PresetVocabulary {
    entries: HashMap<String, VocabEntry>,
    loaded: bool,
}

impl PresetVocabulary {
    pub fn new() -> Self {
        PresetVocabulary {
            entries: HashMap::new(),
            loaded: false,
        }
    }

    /// Load preset vocabulary from a list of entries.
    pub fn load(&mut self, entries: Vec<VocabEntry>) {
        for entry in entries {
            self.entries.insert(entry.text.clone(), entry);
        }
        self.loaded = true;
    }

    /// Get the weight for a word from the preset vocabulary.
    pub fn get_weight(&self, word: &str) -> Option<f64> {
        self.entries.get(word).map(|e| e.weight)
    }

    /// Get a list of all preset vocabulary entries.
    pub fn all_entries(&self) -> Vec<&VocabEntry> {
        self.entries.values().collect()
    }

    pub fn is_loaded(&self) -> bool {
        self.loaded
    }
    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }
}

impl Default for PresetVocabulary {
    fn default() -> Self {
        Self::new()
    }
}
