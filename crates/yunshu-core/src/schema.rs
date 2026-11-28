use std::collections::HashMap;

use crate::gear::TranslatorOptions;

/// A named translator instance: which dictionary it queries and how it scores.
///
/// rime-ice runs several translators over different dictionaries, each with its
/// own `initial_quality` (pinyin 1.2, English 1.1, custom phrases 99). They
/// cannot share one dictionary because their codes do not come from the same
/// alphabet, so the binding lives here instead of in a global option block.
#[derive(Debug, Clone)]
pub struct TranslatorInstance {
    /// Compiled dictionary name; `None` means the primary dictionary.
    pub dictionary: Option<String>,
    pub options: TranslatorOptions,
}

impl TranslatorInstance {
    pub fn new(dictionary: impl Into<String>, options: TranslatorOptions) -> Self {
        TranslatorInstance {
            dictionary: Some(dictionary.into()),
            options,
        }
    }
}

/// Schema wraps a configuration with cached frequently-used settings.
///
/// In librime, Schema is loaded from a .schema.yaml file and provides
/// access to engine configuration (processors, segmentors, translators, filters).
#[derive(Debug, Clone)]
pub struct Schema {
    /// Schema ID (e.g. "luna_pinyin").
    pub schema_id: String,
    /// Display name (e.g. "朙月拼音").
    pub schema_name: String,
    /// Page size for candidate display.
    pub page_size: usize,
    /// Candidates materialised per keystroke (`0` = derive from `page_size`).
    pub max_candidates: usize,
    /// Whether page down cycles.
    pub page_down_cycle: bool,
    /// Keys used for candidate selection (e.g. "123456789").
    pub select_keys: String,
    /// Engine configuration: lists of component names.
    pub engine_processors: Vec<String>,
    pub engine_segmentors: Vec<String>,
    pub engine_translators: Vec<String>,
    pub engine_filters: Vec<String>,
    /// Arbitrary config values.
    pub config: HashMap<String, String>,
    /// Speller alphabet (characters accepted as input).
    pub speller_alphabet: String,
    /// Characters that may start a syllable.
    pub speller_initials: String,
    /// Delimiters between syllables; the first is the display delimiter.
    pub speller_delimiter: String,
    /// Spelling transforms (`derive/...`, `abbrev/...`, ...).
    pub speller_algebra: Vec<String>,
    /// Options passed to the main translator.
    pub translator_options: TranslatorOptions,
    /// Attach the bigram language model to sentence composition.
    pub grammar: bool,
    /// Per-instance translator bindings, keyed by the name after `@`
    /// (`table_translator@melt_eng` → `melt_eng`). Translators without an
    /// entry use `translator_options` and the primary dictionary.
    pub translator_instances: HashMap<String, TranslatorInstance>,
    /// input code → candidate texts pinned to the top.
    pub pin_candidates: std::collections::BTreeMap<String, Vec<String>>,
    /// English candidates moved to this zero-based position.
    pub reduce_english_index: usize,
    /// Candidate texts demoted by the English reduction filter.
    pub reduce_english_words: Vec<String>,
    /// Date/time translator triggers; `None` disables the translator.
    pub date_triggers: Option<crate::gear::DateTriggers>,
    /// Lunar translator trigger.
    pub lunar_trigger: String,
    /// Lunar output template.
    pub lunar_template: String,
}

impl Schema {
    pub fn new(schema_id: &str) -> Self {
        Schema {
            schema_id: schema_id.to_string(),
            schema_name: String::new(),
            page_size: 5,
            max_candidates: 0,
            page_down_cycle: false,
            select_keys: "1234567890".to_string(),
            engine_processors: Vec::new(),
            engine_segmentors: Vec::new(),
            engine_translators: Vec::new(),
            engine_filters: Vec::new(),
            config: HashMap::new(),
            speller_alphabet: "zyxwvutsrqponmlkjihgfedcba".to_string(),
            speller_initials: "zyxwvutsrqponmlkjihgfedcba".to_string(),
            speller_delimiter: " '".to_string(),
            speller_algebra: Vec::new(),
            translator_options: TranslatorOptions::default(),
            grammar: false,
            translator_instances: HashMap::new(),
            pin_candidates: std::collections::BTreeMap::new(),
            reduce_english_index: 2,
            reduce_english_words: Vec::new(),
            date_triggers: Some(crate::gear::DateTriggers::default()),
            lunar_trigger: "nl".to_string(),
            lunar_template: "{干支年}{生肖}年{俗称农历月}{农历日}".to_string(),
        }
    }

    /// Set a config value.
    pub fn set(&mut self, key: &str, value: &str) {
        self.config.insert(key.to_string(), value.to_string());
    }

    /// How many candidates one keystroke may materialise.
    ///
    /// Four pages is enough that the panel never runs past the prepared
    /// window while typing; paging past it re-prepares on demand (see
    /// `PinyinEngine::process_key_inner`).
    pub fn candidate_limit(&self) -> usize {
        if self.max_candidates > 0 {
            self.max_candidates
        } else {
            self.page_size.max(1) * 4
        }
    }

    /// Get a config value.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.config.get(key).map(|s| s.as_str())
    }

    /// Get a config value as integer.
    pub fn get_int(&self, key: &str, default: i32) -> i32 {
        self.config
            .get(key)
            .and_then(|s| s.parse().ok())
            .unwrap_or(default)
    }

    /// Get a config value as bool.
    pub fn get_bool(&self, key: &str, default: bool) -> bool {
        self.config
            .get(key)
            .map(|s| s == "true" || s == "True" || s == "1")
            .unwrap_or(default)
    }

    /// Check if the schema has a specific option set.
    pub fn has_option(&self, name: &str) -> bool {
        self.config.contains_key(name)
    }

    /// Create a default pinyin schema.
    pub fn default_pinyin() -> Self {
        let mut schema = Schema::new("pinyin");
        schema.schema_name = "拼音".to_string();

        // Order matters: ascii_composer must see keys before the speller so
        // that ASCII mode can reject them and let the application type.
        schema.engine_processors = vec![
            "ascii_composer".to_string(),
            "recognizer".to_string(),
            "key_binder".to_string(),
            "speller".to_string(),
            "selector".to_string(),
            "navigator".to_string(),
        ];

        schema.engine_segmentors = vec![
            "abc_segmentor".to_string(),
            "fallback_segmentor".to_string(),
        ];

        schema.engine_translators = vec![
            "echo_translator".to_string(),
            "script_translator".to_string(),
            "date_translator".to_string(),
            "lunar_translator".to_string(),
        ];

        schema.engine_filters = vec![
            "uniquifier".to_string(),
            "single_char_filter".to_string(),
        ];

        schema
    }
}

impl Default for Schema {
    fn default() -> Self {
        Self::new("")
    }
}
