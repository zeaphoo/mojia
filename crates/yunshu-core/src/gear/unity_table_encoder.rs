//! UnityTableEncoder: code derivation and encoding for table-based input.
//!
//! Mirrors librime's `rime/gear/unity_table_encoder.h` and `.cc`
//!
//! The encoder learns new phrases by:
//! 1. Looking up individual character codes via ReverseLookupDictionary
//! 2. Applying encoding rules (formulas) to derive phrase codes
//! 3. Storing encoded phrases in UserDictionary with a special prefix
//!
//! Stored phrases can then be retrieved by TableTranslator during input.

use crate::algo::encoder::{PhraseCollector, RawCode, TableEncoder};
use crate::dict::reverse_lookup_dictionary::ReverseLookupDictionary;
use crate::dict::user_dictionary::UserDictionary;
use crate::dict::user_db::UserDb;
use crate::dict_entry::DictEntry;
use crate::ticket::Ticket;

/// Prefix used in UserDictionary keys to distinguish encoded entries.
/// Mirrors librime's `kEncodedPrefix = "\x7fenc\x1f"`.
pub const ENCODED_PREFIX: &str = "\x7fenc\x1f";

/// Prefix length for fast checks.
const PREFIX_LEN: usize = 5;

/// UnityTableEncoder: learns phrase encodings into UserDictionary.
///
/// Implements PhraseCollector so it can be passed to TableEncoder::encode_phrase.
/// When a phrase is encoded, CreateEntry stores it in the user dictionary
/// with the ENCODED_PREFIX so it can be found by TableTranslator.
#[derive(Debug)]
pub struct UnityTableEncoder {
    encoder: TableEncoder,
    user_dict: Option<UserDictionary>,
    rev_dict: Option<ReverseLookupDictionary>,
    loaded: bool,
}

impl UnityTableEncoder {
    /// Create a new encoder tied to a user dictionary.
    pub fn new(user_dict: Option<UserDictionary>) -> Self {
        UnityTableEncoder {
            encoder: TableEncoder::new(),
            user_dict,
            rev_dict: None,
            loaded: false,
        }
    }

    /// Create with a reverse lookup dictionary (e.g. from ticket).
    pub fn with_rev_dict(mut self, rev_dict: ReverseLookupDictionary) -> Self {
        self.rev_dict = Some(rev_dict);
        self
    }

    /// Load encoder rules from the reverse lookup dictionary's settings.
    pub fn load(&mut self, _ticket: &Ticket) -> bool {
        let rev = match &self.rev_dict {
            Some(r) => r,
            None => return false,
        };

        // Try to get settings from the reverse dict
        let settings = match rev.get_dict_settings() {
            Some(s) => s,
            None => return false,
        };

        if !settings.use_rule_based_encoder() {
            return false;
        }

        self.load_settings(&settings);
        self.loaded = true;
        true
    }

    /// Load encoder settings directly from DictSettings (for testing).
    pub fn load_settings(&mut self, settings: &crate::dict_settings::DictSettings) {
        self.encoder.load(
            &settings.encoder_rules,
            &settings.encoder_exclude_patterns,
            &settings.encoder_tail_anchor,
        );
        if settings.max_phrase_length > 0 {
            self.encoder.set_max_phrase_length(settings.max_phrase_length);
        }
        self.loaded = true;
    }

    /// Check if the encoder has been loaded.
    pub fn loaded(&self) -> bool {
        self.loaded
    }

    /// Encode a phrase and store it in the user dictionary.
    pub fn encode_phrase<C: PhraseCollector>(
        &self,
        phrase: &str,
        value: &str,
        collector: &mut C,
    ) {
        self.encoder.encode_phrase(phrase, value, collector);
    }

    /// Get the underlying table encoder.
    pub fn encoder(&self) -> &TableEncoder {
        &self.encoder
    }

    /// Get mutable access to the underlying table encoder.
    pub fn encoder_mut(&mut self) -> &mut TableEncoder {
        &mut self.encoder
    }

    /// Get the user dictionary reference.
    pub fn user_dict(&self) -> Option<&UserDictionary> {
        self.user_dict.as_ref()
    }

    /// Look up encoded phrases from the user dictionary by code prefix.
    /// Returns entries stored with the ENCODED_PREFIX.
    pub fn lookup_phrases(
        &self,
        input: &str,
        predictive: bool,
        limit: usize,
    ) -> Vec<DictEntry> {
        let user_dict = match &self.user_dict {
            Some(ud) => ud,
            None => return Vec::new(),
        };

        let key = format!("{}{}", ENCODED_PREFIX, input);
        let limit = if limit > 0 { limit } else { usize::MAX };

        if predictive {
            user_dict.lookup_prefix(&key, limit)
        } else {
            user_dict.lookup(&key)
        }
        .into_iter()
        .take(limit)
        .map(|e| DictEntry {
            text: e.text,
            comment: String::new(),
            preedit: String::new(),
            code: crate::syllable_id::Code::default(),
            custom_code: String::new(),
            weight: e.weight,
            commit_count: e.commit_count as i32,
            remaining_code_length: 0,
            matching_code_size: 0,
            quality_len: 0.0,
        })
        .collect()
    }

    /// Create an entry in the user dictionary.
    pub fn create_entry(&mut self, word: &str, code_str: &str, weight_str: &str) {
        let user_dict = match &mut self.user_dict {
            Some(ud) => ud,
            None => return,
        };

        let custom_code = format!("{} ", code_str);
        let key = format!("{}{}{}", ENCODED_PREFIX, custom_code, word);
        let commits: i32 = if weight_str == "0" { 0 } else { 1 };
        user_dict.update_entry(word, &key, commits);
    }

    /// Translate a word (character) into its code(s) using the reverse dict.
    pub fn translate_word(&self, word: &str) -> Option<Vec<String>> {
        let rev = self.rev_dict.as_ref()?;
        let codes = rev.lookup(word);
        if codes.is_empty() {
            None
        } else {
            Some(codes)
        }
    }

    // ── Prefix utilities (static) ───────────────────────────────────

    /// Check if a key has the encoded prefix.
    pub fn has_prefix(key: &str) -> bool {
        key.starts_with(ENCODED_PREFIX)
    }

    /// Add the encoded prefix to a key in-place.
    pub fn add_prefix(key: &mut String) {
        key.insert_str(0, ENCODED_PREFIX);
    }

    /// Remove the encoded prefix from a key in-place.
    /// Returns true if the prefix was removed.
    pub fn remove_prefix(key: &mut String) -> bool {
        if key.starts_with(ENCODED_PREFIX) {
            key.drain(..PREFIX_LEN);
            true
        } else {
            false
        }
    }
}

// ── PhraseCollector implementation ──────────────────────────────────
// UnityTableEncoder is also a PhraseCollector so it can be passed
// directly to TableEncoder::encode_phrase.

impl PhraseCollector for UnityTableEncoder {
    fn create_entry(&mut self, phrase: &str, code_str: &str, value: &str) {
        self.create_entry(phrase, code_str, value);
    }

    fn translate_word(&self, word: &str) -> Vec<String> {
        self.translate_word(word).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dict::user_db::UserDb;

    fn make_settings() -> crate::dict_settings::DictSettings {
        crate::dict_settings::DictSettings {
            use_rule_based_encoder: true,
            encoder_rules: vec!["AaAbBaBb".to_string()],
            encoder_exclude_patterns: vec![],
            encoder_tail_anchor: String::new(),
            max_phrase_length: 5,
            min_phrase_weight: 0.0,
            ..Default::default()
        }
    }

    #[test]
    fn test_prefix_utilities() {
        let mut key = "test_word".to_string();
        assert!(!UnityTableEncoder::has_prefix(&key));

        UnityTableEncoder::add_prefix(&mut key);
        assert!(UnityTableEncoder::has_prefix(&key));
        assert!(key.starts_with(ENCODED_PREFIX));

        assert!(UnityTableEncoder::remove_prefix(&mut key));
        assert_eq!(key, "test_word");
        assert!(!UnityTableEncoder::has_prefix(&key));

        // Removing prefix from a key without it returns false
        assert!(!UnityTableEncoder::remove_prefix(&mut key));
    }

    #[test]
    fn test_encode_basic() {
        let user_db = UserDb::new_in_memory();
        let user_dict = UserDictionary::new("test", user_db);
        let mut encoder = UnityTableEncoder::new(Some(user_dict));
        encoder.load_settings(&make_settings());

        assert!(encoder.loaded());
        assert_eq!(encoder.encoder().rules().len(), 1);

        // Test encoding a phrase
        let code = RawCode::from_string("abc def");
        let result = encoder.encoder().encode(&code);
        assert!(result.is_some());
    }

    #[test]
    fn test_translate_word_no_rev_dict() {
        let encoder = UnityTableEncoder::new(None);
        assert!(encoder.translate_word("你").is_none());
    }

    #[test]
    fn test_translate_word_with_rev_dict() {
        let user_db = UserDb::new_in_memory();
        let user_dict = UserDictionary::new("test", user_db);
        let rev_dict = {
            let mut rd = ReverseLookupDictionary::new();
            rd.load(&[
                ("你".to_string(), vec!["ni".to_string()]),
                ("好".to_string(), vec!["hao".to_string()]),
            ]);
            rd
        };
        let encoder = UnityTableEncoder::new(Some(user_dict))
            .with_rev_dict(rev_dict);

        let codes = encoder.translate_word("你").unwrap();
        assert_eq!(codes, vec!["ni".to_string()]);

        let codes = encoder.translate_word("好").unwrap();
        assert_eq!(codes, vec!["hao".to_string()]);
    }

    #[test]
    fn test_create_entry_and_lookup() {
        let user_db = UserDb::new_in_memory();
        let user_dict = UserDictionary::new("test", user_db);
        let mut encoder = UnityTableEncoder::new(Some(user_dict));
        encoder.load_settings(&make_settings());

        encoder.create_entry("测试", "ceshi", "1");

        // Lookup with the encoded prefix + code prefix
        let key_search = format!("{}{}", ENCODED_PREFIX, "ceshi");
        let results = encoder.lookup_phrases("ceshi", true, 10);
        assert!(!results.is_empty(), "Should find encoded phrase");
    }

    #[test]
    fn test_phrases_collector_trait() {
        let user_db = UserDb::new_in_memory();
        let user_dict = UserDictionary::new("test", user_db);
        let mut encoder = UnityTableEncoder::new(Some(user_dict));
        encoder.load_settings(&make_settings());

        // Use through the PhraseCollector trait
        encoder.create_entry("你好", "nihao", "1");
        let result = encoder.lookup_phrases("nihao", true, 10);
        assert!(!result.is_empty());
    }
}
