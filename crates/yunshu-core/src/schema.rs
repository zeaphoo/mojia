use std::collections::HashMap;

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
}

impl Schema {
    pub fn new(schema_id: &str) -> Self {
        Schema {
            schema_id: schema_id.to_string(),
            schema_name: String::new(),
            page_size: 5,
            page_down_cycle: false,
            select_keys: "1234567890".to_string(),
            engine_processors: Vec::new(),
            engine_segmentors: Vec::new(),
            engine_translators: Vec::new(),
            engine_filters: Vec::new(),
            config: HashMap::new(),
        }
    }

    /// Set a config value.
    pub fn set(&mut self, key: &str, value: &str) {
        self.config.insert(key.to_string(), value.to_string());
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
