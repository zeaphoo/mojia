//! Spelling: the core data type for pronunciation representations.
//!
//! A Spelling represents one way to pronounce a syllable, with
//! associated properties (type, credibility, tips).
//!
//! Mirrors librime's rime::algo::Spelling and SpellingProperties.

use std::cmp::Ordering;

/// Type of spelling, ordered by preference (lower = better).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SpellingType {
    Normal = 0,
    Fuzzy = 1,
    Abbreviation = 2,
    Completion = 3,
    Ambiguous = 4,
    Invalid = 5,
}

impl Default for SpellingType {
    fn default() -> Self {
        SpellingType::Invalid
    }
}

/// Metadata attached to a spelling result.
#[derive(Debug, Clone)]
pub struct SpellingProperties {
    /// The type of spelling match.
    pub spelling_type: SpellingType,
    /// End position in the input string.
    pub end_pos: usize,
    /// Log-probability penalty (0.0 = no penalty, negative = penalty).
    pub credibility: f64,
    /// Annotation text (e.g. correction hint).
    pub tips: String,
    /// Whether this is an error-correction derivation.
    pub is_correction: bool,
}

impl SpellingProperties {
    pub fn new(spelling_type: SpellingType, end_pos: usize) -> Self {
        SpellingProperties {
            spelling_type,
            end_pos,
            credibility: 0.0,
            tips: String::new(),
            is_correction: false,
        }
    }

    /// Compose another properties onto this one.
    /// The delta's attributes override or add to existing values.
    pub fn compose(&mut self, delta: &SpellingProperties) {
        if delta.credibility < 0.0 {
            self.credibility += delta.credibility;
        }
        if delta.spelling_type > self.spelling_type {
            self.spelling_type = delta.spelling_type;
        }
        if delta.is_correction {
            self.is_correction = true;
        }
        if !delta.tips.is_empty() {
            if self.tips.is_empty() {
                self.tips = delta.tips.clone();
            } else {
                self.tips.push(' ');
                self.tips.push_str(&delta.tips);
            }
        }
    }

    /// Update properties from another candidate spelling.
    /// Merges the other's attributes into this one (for dedup).
    pub fn update(&mut self, other: &SpellingProperties) {
        if !other.tips.is_empty() {
            if self.tips.is_empty() || self.tips == other.tips {
                self.tips = other.tips.clone();
            }
        }
    }
}

/// A pronunciation spelling: a string plus its properties.
#[derive(Debug, Clone)]
pub struct Spelling {
    pub str: String,
    pub properties: SpellingProperties,
}

impl Spelling {
    pub fn new(s: &str) -> Self {
        Spelling {
            str: s.to_string(),
            properties: SpellingProperties::new(SpellingType::Normal, s.len()),
        }
    }

    pub fn with_properties(s: &str, properties: SpellingProperties) -> Self {
        Spelling {
            str: s.to_string(),
            properties,
        }
    }
}

impl PartialEq for Spelling {
    fn eq(&self, other: &Self) -> bool {
        self.str == other.str
    }
}

impl Eq for Spelling {}

impl PartialOrd for Spelling {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.str.cmp(&other.str))
    }
}

impl Ord for Spelling {
    fn cmp(&self, other: &Self) -> Ordering {
        self.str.cmp(&other.str)
    }
}
