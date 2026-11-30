use crate::syllable_id::Code;

/// A full dictionary entry used during query/candidate generation.
#[derive(Debug, Clone)]
pub struct DictEntry {
    pub text: String,
    pub comment: String,
    pub preedit: String,
    pub code: Code,
    pub custom_code: String,
    pub weight: f64,
    pub quality_len: f64,
    pub commit_count: i32,
    pub remaining_code_length: i32,
    pub matching_code_size: usize,
}

impl DictEntry {
    pub fn new(text: &str, code: Code, weight: f64) -> Self {
        DictEntry {
            text: text.to_string(),
            comment: String::new(),
            preedit: String::new(),
            code,
            custom_code: String::new(),
            weight,
            quality_len: 0.0,
            commit_count: 0,
            remaining_code_length: 0,
            matching_code_size: 0,
        }
    }

    pub fn is_exact_match(&self) -> bool {
        self.matching_code_size == 0 || self.matching_code_size == self.code.len()
    }

    pub fn is_predictive_match(&self) -> bool {
        self.matching_code_size != 0 && self.matching_code_size < self.code.len()
    }

    pub fn to_short(&self) -> ShortDictEntry {
        ShortDictEntry {
            text: self.text.clone(),
            code: self.code.clone(),
            weight: self.weight,
        }
    }
}

/// A compact dictionary entry used in the vocabulary (build-time).
#[derive(Debug, Clone, PartialEq)]
pub struct ShortDictEntry {
    pub text: String,
    pub code: Code,
    pub weight: f64,
}

impl ShortDictEntry {
    pub fn new(text: &str, code: Code, weight: f64) -> Self {
        ShortDictEntry {
            text: text.to_string(),
            code,
            weight,
        }
    }
}

impl PartialOrd for ShortDictEntry {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        self.weight.partial_cmp(&other.weight)
    }
}

/// A raw dictionary entry as parsed directly from a .dict.yaml file.
#[derive(Debug, Clone)]
pub struct RawDictEntry {
    pub text: String,
    pub raw_code: RawCode,
    pub weight: f64,
}

/// A raw code is a sequence of pinyin syllable strings (e.g. ["ni", "hao"]).
#[derive(Debug, Clone, Default)]
pub struct RawCode(pub Vec<String>);

impl RawCode {
    pub fn new() -> Self {
        RawCode(Vec::new())
    }

    pub fn push(&mut self, s: &str) {
        self.0.push(s.to_string());
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|s| s.as_str())
    }

    /// Parse a space-separated code string into RawCode.
    pub fn from_string(s: &str) -> Self {
        let syllables: Vec<String> = s
            .split_whitespace()
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .collect();
        RawCode(syllables)
    }

    /// Format as space-separated string.
    pub fn to_string(&self) -> String {
        self.0.join(" ")
    }
}

/// A list of short dict entries (homophones group).
pub type ShortDictEntryList = Vec<std::sync::Arc<ShortDictEntry>>;

/// A list of full dict entries.
pub type DictEntryList = Vec<std::sync::Arc<DictEntry>>;

/// Filter function for dict entries.
pub type DictEntryFilter = Box<dyn Fn(&DictEntry) -> bool + Send + Sync>;
