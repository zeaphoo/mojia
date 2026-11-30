//! Encoder: phrase encoding for dictionary entries.
//!
//! Mirrors librime's rime::TableEncoder and rime::ScriptEncoder.
//!
//! The encoder takes a phrase (e.g. "你好"), looks up individual character
//! codes (e.g. "ni", "hao"), and combines them into an encoded code string
//! using configurable formula rules or syllable segmentation.

use std::collections::HashMap;

/// A sequence of per-character code strings (e.g. {"ni", "hao"} for 你好).
#[derive(Debug, Clone, Default)]
pub struct RawCode {
    pub codes: Vec<String>,
}

impl RawCode {
    pub fn new() -> Self {
        RawCode { codes: Vec::new() }
    }

    pub fn from_string(s: &str) -> Self {
        RawCode {
            codes: s.split_whitespace().map(|s| s.to_string()).collect(),
        }
    }

    pub fn to_string(&self) -> String {
        self.codes.join(" ")
    }

    pub fn push(&mut self, code: &str) {
        self.codes.push(code.to_string());
    }

    pub fn len(&self) -> usize {
        self.codes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.codes.is_empty()
    }
}

/// Callback interface: the encoder asks the collector to create entries.
pub trait PhraseCollector {
    /// Create a dictionary entry for a phrase with the given code string.
    fn create_entry(&mut self, phrase: &str, code_str: &str, value: &str);
    /// Look up the spelling code(s) for a single character.
    fn translate_word(&self, word: &str) -> Vec<String>;
}

/// Coordinates within a code formula (e.g. Aa refers to first char's first code char).
#[derive(Debug, Clone, Copy)]
pub struct CodeCoords {
    /// Which character in the phrase (A=0..T, U=-1..Z=-26).
    pub char_index: i32,
    /// Which code character within that character's code (a=0..t, u=-1..z=-26).
    pub code_index: i32,
}

/// A table encoding rule with formula constraints.
#[derive(Debug, Clone)]
pub struct TableEncodingRule {
    pub min_word_length: i32,
    pub max_word_length: i32,
    pub coords: Vec<CodeCoords>,
}

/// Parse a formula string like "AaAzBaBbBz" into CodeCoords vec.
fn parse_formula(formula: &str) -> Vec<CodeCoords> {
    let chars: Vec<char> = formula.chars().collect();
    let mut coords = Vec::new();
    let mut i = 0;
    while i + 1 < chars.len() {
        let char_idx = if chars[i].is_ascii_uppercase() {
            let idx = (chars[i] as i32) - ('A' as i32);
            if idx < 20 {
                idx
            } else {
                idx - 26
            } // A-T = 0..19, U-Z = -1..-6
        } else {
            0
        };
        let code_idx = if chars[i + 1].is_ascii_lowercase() {
            let idx = (chars[i + 1] as i32) - ('a' as i32);
            if idx < 20 {
                idx
            } else {
                idx - 26
            } // a-t = 0..19, u-z = -1..-6
        } else {
            0
        };
        coords.push(CodeCoords {
            char_index: char_idx,
            code_index: code_idx,
        });
        i += 2;
    }
    coords
}

/// TableEncoder: rule-based phrase encoding using configurable formulas.
#[derive(Debug)]
pub struct TableEncoder {
    rules: Vec<TableEncodingRule>,
    exclude_patterns: Vec<String>,
    tail_anchor: String,
    max_phrase_length: i32,
    loaded: bool,
}

impl TableEncoder {
    pub fn new() -> Self {
        TableEncoder {
            rules: Vec::new(),
            exclude_patterns: Vec::new(),
            tail_anchor: String::new(),
            max_phrase_length: 5,
            loaded: false,
        }
    }

    pub fn load(&mut self, rules: &[String], exclude: &[String], tail_anchor: &str) {
        for rule_str in rules {
            let parts: Vec<&str> = rule_str.splitn(2, ' ').collect();
            let formula = parts[0];
            let constraints = if parts.len() > 1 { parts[1] } else { "" };

            let coords = parse_formula(formula);
            let mut min_len = 1i32;
            let mut max_len = 40i32;

            for constraint in constraints.split(',') {
                let c = constraint.trim();
                if c.starts_with("length_equal=") {
                    let v: i32 = c.trim_start_matches("length_equal=").parse().unwrap_or(2);
                    min_len = v;
                    max_len = v;
                } else if c.starts_with("length_in_range=") {
                    let range = c.trim_start_matches("length_in_range=");
                    if let Some((a, b)) = range.split_once(' ') {
                        min_len = a.parse().unwrap_or(2);
                        max_len = b.parse().unwrap_or(5);
                    }
                }
            }

            self.rules.push(TableEncodingRule {
                min_word_length: min_len,
                max_word_length: max_len,
                coords,
            });
        }

        self.exclude_patterns = exclude.to_vec();
        self.tail_anchor = tail_anchor.to_string();
        self.loaded = true;
    }

    /// Encode a RawCode using the matching rule.
    pub fn encode(&self, code: &RawCode) -> Option<String> {
        let phrase_len = code.len() as i32;
        // Find first matching rule by phrase length
        let rule = self
            .rules
            .iter()
            .find(|r| phrase_len >= r.min_word_length && phrase_len <= r.max_word_length)?;

        let mut result = String::new();
        for coord in &rule.coords {
            // Resolve character index
            let char_idx = if coord.char_index >= 0 {
                coord.char_index as usize
            } else {
                (code.len() as i32 + coord.char_index) as usize
            };
            if char_idx >= code.len() {
                return None;
            }

            // Resolve code index within that character's code
            let char_code = &code.codes[char_idx];
            let code_idx = if coord.code_index >= 0 {
                coord.code_index as usize
            } else {
                (char_code.len() as i32 + coord.code_index) as usize
            };
            if code_idx >= char_code.len() {
                return None;
            }

            result.push(char_code.chars().nth(code_idx)?);
        }

        Some(result)
    }

    /// Check if a code string should be excluded.
    pub fn is_code_excluded(&self, code: &str) -> bool {
        for pattern in &self.exclude_patterns {
            if let Ok(re) = regex::Regex::new(pattern) {
                if re.is_match(code) {
                    return true;
                }
            } else if code == pattern {
                return true;
            }
        }
        false
    }

    /// Encode a phrase by splitting into characters and applying rules.
    pub fn encode_phrase<C: PhraseCollector>(&self, phrase: &str, value: &str, collector: &mut C) {
        let chars: Vec<char> = phrase.chars().collect();
        let mut codes: Vec<String> = Vec::new();

        for ch in &chars {
            let word: String = ch.to_string();
            let word_codes = collector.translate_word(&word);
            if word_codes.is_empty() {
                return; // Can't encode this character
            }
            codes.push(word_codes[0].clone()); // Use first code
        }

        let raw = RawCode { codes };
        if let Some(encoded) = self.encode(&raw) {
            if !self.is_code_excluded(&encoded) {
                collector.create_entry(phrase, &encoded, value);
            }
        }
    }

    pub fn loaded(&self) -> bool {
        self.loaded
    }
    pub fn rules(&self) -> &[TableEncodingRule] {
        &self.rules
    }
    pub fn set_max_phrase_length(&mut self, len: i32) {
        self.max_phrase_length = len;
    }
}

impl Default for TableEncoder {
    fn default() -> Self {
        Self::new()
    }
}

/// ScriptEncoder: syllable-based encoding (DFS segmentation of phrase).
#[derive(Debug)]
pub struct ScriptEncoder {
    max_phrase_length: i32,
    dfs_limit: i32,
}

impl ScriptEncoder {
    pub fn new() -> Self {
        ScriptEncoder {
            max_phrase_length: 5,
            dfs_limit: 32,
        }
    }

    /// Encode a phrase by DFS segmenting it into known words.
    pub fn encode_phrase<C: PhraseCollector>(&self, phrase: &str, value: &str, collector: &mut C) {
        let chars: Vec<char> = phrase.chars().collect();
        if chars.len() < 2 || chars.len() > self.max_phrase_length as usize {
            return;
        }
        let mut code = RawCode::new();
        let mut limit = self.dfs_limit;
        self.dfs_encode(&chars, 0, &mut code, &mut limit, collector, phrase, value);
    }

    fn dfs_encode<C: PhraseCollector>(
        &self,
        chars: &[char],
        start: usize,
        code: &mut RawCode,
        limit: &mut i32,
        collector: &mut C,
        phrase: &str,
        value: &str,
    ) {
        if *limit <= 0 {
            return;
        }
        if start >= chars.len() {
            *limit -= 1;
            if *limit >= 0 {
                collector.create_entry(phrase, &code.to_string(), value);
            }
            return;
        }

        // Try longer segments first (greedy from current position)
        let max_end = (start + 4).min(chars.len()); // max 4-char segment
        for end in (start + 1..=max_end).rev() {
            let segment: String = chars[start..end].iter().collect();
            let word_codes = collector.translate_word(&segment);
            for wc in &word_codes {
                code.push(wc);
                self.dfs_encode(chars, end, code, limit, collector, phrase, value);
                code.codes.pop();
            }
        }
    }
}

impl Default for ScriptEncoder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestCollector {
        entries: Vec<(String, String)>,
        lookup: HashMap<String, Vec<String>>,
    }

    impl TestCollector {
        fn new() -> Self {
            TestCollector {
                entries: Vec::new(),
                lookup: HashMap::new(),
            }
        }
    }

    impl PhraseCollector for TestCollector {
        fn create_entry(&mut self, phrase: &str, code_str: &str, _value: &str) {
            self.entries
                .push((phrase.to_string(), code_str.to_string()));
        }
        fn translate_word(&self, word: &str) -> Vec<String> {
            self.lookup.get(word).cloned().unwrap_or_default()
        }
    }

    #[test]
    fn test_raw_code() {
        let rc = RawCode::from_string("ni hao");
        assert_eq!(rc.len(), 2);
        assert_eq!(rc.to_string(), "ni hao");
    }

    #[test]
    fn test_parse_formula() {
        let coords = parse_formula("AaAb");
        assert_eq!(coords.len(), 2);
    }

    #[test]
    fn test_table_encoder_basic() {
        let mut encoder = TableEncoder::new();
        encoder.load(&["Aa".to_string()], &[], "");
        let code = RawCode::from_string("ni");
        let result = encoder.encode(&code);
        assert_eq!(result, Some("n".to_string()));
    }

    // ── 1:1 librime tests ─────────────────────────────────────────

    #[test]
    fn encoder_settings() {
        let mut encoder = TableEncoder::new();
        let rules: Vec<String> = vec![
            "AaAzBaBz".to_string(),
            "AaBaCaBz".to_string(),
            "AaBaCaZz".to_string(),
        ];
        encoder.load(&rules, &[], "");
        assert!(encoder.loaded());
        assert_eq!(encoder.rules().len(), 3);
    }

    #[test]
    fn encoder_exclude_patterns() {
        let mut encoder = TableEncoder::new();
        encoder.load(&[], &["^x.*$".to_string()], "");
        assert!(encoder.is_code_excluded("x"));
        assert!(encoder.is_code_excluded("xyz"));
        assert!(!encoder.is_code_excluded("XYZ"));
    }

    #[test]
    fn encoder_encode_cases() {
        let mut encoder = TableEncoder::new();
        encoder.load(&["AaAbBaBb".to_string()], &[], "");
        let c0 = RawCode::from_string("abc def");
        let result = encoder.encode(&c0);
        assert!(result.is_some());
    }
}
