//! `~/.config/yunshu/config.yaml`.
//!
//! Shared by the engine (reads/toggles) and the preferences dialog (edits).
//!
//! This is Yunshu's **own** configuration format. It intentionally does not
//! read rime-ice's `default.yaml` / `*.schema.yaml` / `*.custom.yaml`; the
//! shapes below are inspired by rime's engine concepts but are plain, typed
//! YAML with no `__include` / `__patch` / `import_preset` directives.
//!
//! Rules:
//! * unknown fields are rejected (`deny_unknown_fields`) so typos are visible;
//! * the file is versioned and validated before use;
//! * writes are atomic (write a temporary file, then rename);
//! * every field here is intended to be editable by `yunshu-settings` later.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub mod paths;

/// Current configuration schema version.
pub const CONFIG_VERSION: u32 = 2;

// ── Root ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Schema version, used for future migrations.
    pub version: u32,
    /// Which components the composition pipeline runs, and in what order.
    pub engine: EngineConfig,
    /// Global on/off switches (the equivalents of rime's schema switches).
    pub switches: SwitchesConfig,
    /// Spelling rules: alphabet, delimiters and algebra transforms.
    pub speller: SpellerConfig,
    /// Main pinyin translator settings.
    pub script_translator: ScriptTranslatorConfig,
    /// Extra translator instances, keyed by the name after `@`
    /// (`table_translator@melt_eng` → `melt_eng`).
    pub translators: BTreeMap<String, TranslatorInstanceConfig>,
    /// Punctuation mapping overrides. Empty maps mean "use built-ins".
    pub punctuator: PunctuatorConfig,
    /// Traditionalization filter (`s2t`).
    pub simplifier: ConversionConfig,
    /// Emoji filter (`emoji.json`).
    pub emoji: ConversionConfig,
    /// Candidate window settings.
    pub menu: MenuConfig,
    /// Learned user dictionary.
    pub user_dict: UserDictConfig,
    /// Pin candidates to the top for specific input codes.
    pub pin_candidate: PinCandidateConfig,
    /// Move listed English candidates down.
    pub reduce_english: ReduceEnglishConfig,
    /// Date/time trigger words.
    pub date_translator: DateTranslatorConfig,
    /// Lunar date trigger and template.
    pub lunar: LunarConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            engine: EngineConfig::default(),
            switches: SwitchesConfig::default(),
            speller: SpellerConfig::default(),
            script_translator: ScriptTranslatorConfig::default(),
            translators: default_translator_instances(),
            punctuator: PunctuatorConfig::default(),
            simplifier: ConversionConfig::simplifier_default(),
            emoji: ConversionConfig::emoji_default(),
            menu: MenuConfig::default(),
            user_dict: UserDictConfig::default(),
            pin_candidate: PinCandidateConfig::default(),
            reduce_english: ReduceEnglishConfig::default(),
            date_translator: DateTranslatorConfig::default(),
            lunar: LunarConfig::default(),
        }
    }
}

// ── Engine ───────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EngineConfig {
    pub processors: Vec<String>,
    pub segmentors: Vec<String>,
    pub translators: Vec<String>,
    pub filters: Vec<String>,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            processors: vec![
                "ascii_composer",
                "recognizer",
                "key_binder",
                "speller",
                "punctuator",
                "selector",
                "navigator",
                "express_editor",
            ]
            .into_iter()
            .map(str::to_string)
            .collect(),
            segmentors: vec![
                "ascii_segmentor",
                "matcher",
                "abc_segmentor",
                "punct_segmentor",
                "fallback_segmentor",
            ]
            .into_iter()
            .map(str::to_string)
            .collect(),
            translators: vec![
                "punct_translator",
                "script_translator",
                "table_translator@melt_eng",
                "table_translator@custom_phrase",
                "date_translator",
                "lunar_translator",
            ]
                .into_iter()
                .map(str::to_string)
                .collect(),
            filters: vec![
                "corrector",
                "pin_cand_filter",
                "reduce_english_filter",
                "personal_context",
                "emoji",
                "simplifier",
                "uniquifier",
            ]
                .into_iter()
                .map(str::to_string)
                .collect(),
        }
    }
}

// ── Switches ─────────────────────────────────────────────────────────

/// Mode switches. Names follow rime conventions where they exist, so the
/// semantics are familiar, but this file is still Yunshu's own format.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SwitchesConfig {
    /// Chinese (false) or ASCII (true) mode.
    pub ascii_mode: bool,
    /// Use ASCII punctuation instead of Chinese punctuation.
    pub ascii_punct: bool,
    /// Full-width letters and digits.
    pub full_shape: bool,
    /// Output traditional Chinese.
    pub traditionalization: bool,
    /// Offer emoji candidates.
    pub emoji: bool,
}

impl Default for SwitchesConfig {
    fn default() -> Self {
        Self {
            ascii_mode: false,
            // Historical Yunshu default: Chinese punctuation is on.
            ascii_punct: false,
            full_shape: false,
            traditionalization: false,
            emoji: false,
        }
    }
}

// ── Speller ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SpellerConfig {
    /// Characters accepted as input codes.
    pub alphabet: String,
    /// Characters that may start a syllable.
    pub initials: String,
    /// Delimiters between syllables; the first is also the display delimiter.
    pub delimiter: String,
    /// Spelling transforms, e.g. `abbrev/^([a-z]).+$/$1/`.
    pub algebra: Vec<String>,
}

impl Default for SpellerConfig {
    fn default() -> Self {
        let alphabet = "zyxwvutsrqponmlkjihgfedcba".to_string();
        Self {
            initials: alphabet.clone(),
            alphabet,
            delimiter: " '".to_string(),
            algebra: vec![
                "abbrev/^([a-z]).+$/$1/".to_string(),
                "abbrev/^([zcs]h).+$/$1/".to_string(),
                "derive/^([jqxy])u/$1v/".to_string(),
                "derive/^([nl])ve$/$1ue/".to_string(),
            ],
        }
    }
}

// ── Translator ───────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScriptTranslatorConfig {
    /// Compiled dictionary this translator queries, i.e. the file stem of a
    /// `<name>.prism.bin` / `<name>.table.bin` pair in the data directory.
    ///
    /// rime-ice's `8105` / `base` / `ext` are *not* separate dictionaries: its
    /// `rime_ice.dict.yaml` imports them into one dictionary (one prism, one
    /// ranking space), exactly like rime. Write `rime_ice` here.
    pub dictionary: String,
    /// Complete partial spellings, e.g. `nih` → `你好`.
    pub enable_completion: bool,
    /// Build whole-sentence candidates for long input.
    pub enable_sentence: bool,
    /// Score sentences with the bigram model (`grammar.bin`), when one was
    /// built with `yunshu-cli grammar build`. Without it the composer falls
    /// back to dictionary weights and the word penalty.
    pub grammar: bool,
    /// Learn from committed candidates.
    pub enable_user_dict: bool,
    /// Base score added to every system phrase.
    pub initial_quality: f64,
    /// Cost of one more word when composing a sentence out of the dictionary.
    ///
    /// The score is `Σ ln(weight) − word_penalty × words`. Since `ln(weight)`
    /// is not a probability, more words would otherwise score higher; the
    /// penalty also stands in for the `ln(total weight)` a normalised unigram
    /// model subtracts. `50` keeps rime-ice's sentences (lower values make the
    /// composer split into single characters).
    pub word_penalty: f64,
    /// Number of spelling hints shown in candidate comments.
    pub spelling_hints: i32,
    /// Maximum sentence candidates.
    pub max_sentences: usize,
}

impl Default for ScriptTranslatorConfig {
    fn default() -> Self {
        Self {
            dictionary: "rime_ice".to_string(),
            enable_completion: true,
            enable_sentence: true,
            grammar: true,
            enable_user_dict: true,
            initial_quality: 1.2,
            word_penalty: 50.0,
            spelling_hints: 8,
            max_sentences: 1,
        }
    }
}

/// One `table_translator` / `script_translator` instance from
/// `engine.translators`, bound to its own dictionary and quality.
///
/// rime-ice configures three of these: pinyin (`1.2`), English (`1.1`) and
/// custom phrases (`99`). Sharing one dictionary would force one quality and
/// one syllabary on all of them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TranslatorInstanceConfig {
    /// Compiled dictionary name (file stem in the data directory).
    pub dictionary: String,
    /// Complete partial spellings (`melt` → `melts`).
    pub enable_completion: bool,
    /// Build whole-sentence candidates from this dictionary.
    pub enable_sentence: bool,
    /// Learn from committed candidates.
    pub enable_user_dict: bool,
    /// Base score added to every candidate of this translator.
    pub initial_quality: f64,
}

impl Default for TranslatorInstanceConfig {
    fn default() -> Self {
        // librime's `table_translator` defaults.
        Self {
            dictionary: String::new(),
            enable_completion: true,
            enable_sentence: true,
            enable_user_dict: true,
            initial_quality: 0.0,
        }
    }
}

/// The two extra dictionaries rime-ice ships, with its qualities.
fn default_translator_instances() -> BTreeMap<String, TranslatorInstanceConfig> {
    BTreeMap::from([
        (
            "melt_eng".to_string(),
            TranslatorInstanceConfig {
                dictionary: "melt_eng".to_string(),
                // rime-ice's 1.1 assumes librime's table-weight scale. Ours is
                // logarithmic (ln(weight)), where 3.0 puts an exact English
                // word above ordinary phrases and keeps completions behind the
                // common Chinese candidates.
                initial_quality: 3.0,
                enable_sentence: false,
                enable_user_dict: false,
                ..TranslatorInstanceConfig::default()
            },
        ),
        (
            "custom_phrase".to_string(),
            TranslatorInstanceConfig {
                dictionary: "custom_phrase".to_string(),
                initial_quality: 99.0,
                enable_completion: false,
                enable_sentence: false,
                enable_user_dict: false,
            },
        ),
    ])
}

// ── Punctuator ───────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PunctuatorConfig {
    /// Extra half-shape mappings: ASCII key → committed text.
    pub half_shape: BTreeMap<String, String>,
    /// Extra full-shape mappings: ASCII key → committed text.
    pub full_shape: BTreeMap<String, String>,
}

impl Default for PunctuatorConfig {
    fn default() -> Self {
        Self {
            half_shape: BTreeMap::new(),
            full_shape: BTreeMap::new(),
        }
    }
}

/// A conversion filter instance (rime's `simplifier`).
///
/// rime-ice runs the same component twice: once for emoji and once for
/// traditionalization. Yunshu cannot read its schema files, so the two
/// instances are configured here by name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ConversionConfig {
    /// OpenCC preset: a `.json` file in `opencc/` (e.g. `emoji.json`) or a
    /// libopencc conversion name (e.g. `s2t`).
    pub opencc_config: String,
    /// Option switch that enables the filter.
    pub option_name: String,
    /// Whether to show the source text as a comment: `none`, `char`, `all`.
    pub tips: String,
    /// Keep the source text as the candidate and show the conversion instead.
    pub show_in_comment: bool,
    /// Inherit the source candidate's comment.
    pub inherit_comment: bool,
    pub random: bool,
    /// Only convert segments carrying one of these tags (empty = all).
    pub tags: Vec<String>,
    /// Candidate types that are never converted.
    pub excluded_types: Vec<String>,
}

impl ConversionConfig {
    fn simplifier_default() -> Self {
        // The `s2t` table converts to traditional Chinese, so the filter is
        // driven by the `traditionalization` switch (rime-ice's naming).
        Self {
            opencc_config: "s2t".to_string(),
            option_name: "traditionalization".to_string(),
            tips: "none".to_string(),
            show_in_comment: false,
            inherit_comment: true,
            random: false,
            tags: Vec::new(),
            excluded_types: Vec::new(),
        }
    }

    fn emoji_default() -> Self {
        // rime-ice's `emoji:` section: same component, emoji table, no
        // inherited comment.
        Self {
            opencc_config: "emoji".to_string(),
            option_name: "emoji".to_string(),
            inherit_comment: false,
            ..Self::simplifier_default()
        }
    }
}

impl Default for ConversionConfig {
    fn default() -> Self {
        Self::simplifier_default()
    }
}

// ── Menu ─────────────────────────────────────────────────────────────
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MenuConfig {
    /// Candidates per page (rime's `menu/page_size`).
    pub page_size: usize,
    /// Candidate window materialised per keystroke. `0` derives it from
    /// `page_size` (four pages), which covers normal typing; paging past it
    /// asks the menu for more on demand.
    pub max_candidates: usize,
    /// Keys that select candidates on the current page.
    pub select_keys: String,
}

impl Default for MenuConfig {
    fn default() -> Self {
        Self {
            page_size: 7,
            max_candidates: 0,
            select_keys: "1234567890".to_string(),
        }
    }
}

// ── User dictionary ──────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UserDictConfig {
    pub enabled: bool,
    /// Directory name below the data directory.
    pub path: String,
}

impl Default for UserDictConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            path: "userdb".to_string(),
        }
    }
}

// ── Date / lunar ─────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DateTranslatorConfig {
    pub date: String,
    pub time: String,
    pub week: String,
    pub datetime: String,
    pub timestamp: String,
    pub date_zh: String,
    pub date_en: String,
}

impl Default for DateTranslatorConfig {
    fn default() -> Self {
        Self {
            date: "rq".into(),
            time: "sj".into(),
            week: "xq".into(),
            datetime: "dt".into(),
            timestamp: "ts".into(),
            date_zh: "rqzh".into(),
            date_en: "rqen".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LunarConfig {
    pub trigger: String,
    pub template: String,
}

impl Default for LunarConfig {
    fn default() -> Self {
        Self {
            trigger: "nl".into(),
            template: "{干支年}{生肖}年{俗称农历月}{农历日}".into(),
        }
    }
}

// ── Candidate pinning / English reduction ────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PinCandidateConfig {
    /// input code → ordered candidate texts to place at the top.
    pub pins: BTreeMap<String, Vec<String>>,
}

impl Default for PinCandidateConfig {
    fn default() -> Self {
        // rime-ice pins these three codes so that the custom phrase table does
        // not put 呒/呣 above 吗/嘛 (both are filed under `m` there).
        let pins = BTreeMap::from([
            (
                "d".to_string(),
                vec!["的".to_string()],
            ),
            (
                "m".to_string(),
                vec!["吗".to_string(), "嘛".to_string()],
            ),
            (
                "hm".to_string(),
                vec!["后面".to_string()],
            ),
        ]);
        Self { pins }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReduceEnglishConfig {
    /// Move matching English candidates to this zero-based position.
    pub index: usize,
    /// Candidate texts to demote.
    pub words: Vec<String>,
}

impl Default for ReduceEnglishConfig {
    fn default() -> Self {
        Self {
            index: 2,
            words: Vec::new(),
        }
    }
}

// ── Compatibility accessors ──────────────────────────────────────────

impl Config {
    /// The preferences dialog historically called this `full_width`.
    pub fn full_width(&self) -> bool {
        self.switches.full_shape
    }

    pub fn set_full_width(&mut self, value: bool) {
        self.switches.full_shape = value;
    }

    /// The preferences dialog historically called this `full_punct`.
    /// It is the inverse of rime's `ascii_punct`.
    pub fn full_punct(&self) -> bool {
        !self.switches.ascii_punct
    }

    pub fn set_full_punct(&mut self, value: bool) {
        self.switches.ascii_punct = !value;
    }

    pub fn path() -> PathBuf {
        paths::config_path()
    }
}

// ── Errors ───────────────────────────────────────────────────────────

#[derive(Debug)]
pub enum ConfigError {
    Io(std::io::Error),
    Yaml(serde_yaml::Error),
    UnsupportedVersion { found: u32, supported: u32 },
    Invalid(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::Io(err) => write!(f, "io error: {err}"),
            ConfigError::Yaml(err) => write!(f, "yaml error: {err}"),
            ConfigError::UnsupportedVersion { found, supported } => {
                write!(
                    f,
                    "unsupported config version {found} (supported: {supported})"
                )
            }
            ConfigError::Invalid(message) => write!(f, "invalid config: {message}"),
        }
    }
}

impl std::error::Error for ConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ConfigError::Io(err) => Some(err),
            ConfigError::Yaml(err) => Some(err),
            _ => None,
        }
    }
}

impl From<std::io::Error> for ConfigError {
    fn from(err: std::io::Error) -> Self {
        ConfigError::Io(err)
    }
}

impl From<serde_yaml::Error> for ConfigError {
    fn from(err: serde_yaml::Error) -> Self {
        ConfigError::Yaml(err)
    }
}

// ── Load / save ──────────────────────────────────────────────────────

impl Config {
    /// Parse and validate from a YAML string.
    pub fn from_yaml_str(text: &str) -> Result<Self, ConfigError> {
        let mut value: serde_yaml::Value = serde_yaml::from_str(text)?;
        migrate_legacy_config(&mut value);
        let config: Self = serde_yaml::from_value(value)?;
        config.validate()?;
        Ok(config)
    }

    /// Serialize to YAML (with a short header comment).
    pub fn to_yaml_string(&self) -> Result<String, ConfigError> {
        self.validate()?;
        let body = serde_yaml::to_string(self)?;
        Ok(format!(
            "# Yunshu configuration (version {CONFIG_VERSION})\n{body}"
        ))
    }

    /// Load from disk. A missing file yields defaults; an invalid file yields
    /// defaults plus a warning so the input method still starts.
    pub fn load() -> Self {
        let path = paths::config_path();
        match Self::load_from(&path) {
            Ok(config) => config,
            Err(err) => {
                tracing::warn!(%err, path = %path.display(), "invalid config, using defaults");
                Self::default()
            }
        }
    }

    /// Strict load from a specific path. Missing file → defaults.
    pub fn load_from(path: &Path) -> Result<Self, ConfigError> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::from_yaml_str(&text),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => Err(ConfigError::Io(err)),
        }
    }

    /// Persist to the configured path.
    pub fn save(&self) -> Result<(), ConfigError> {
        self.save_to(&paths::config_path())
    }

    /// Atomically write to a specific path.
    pub fn save_to(&self, path: &Path) -> Result<(), ConfigError> {
        self.validate()?;
        let text = self.to_yaml_string()?;

        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let tmp = path.with_extension(format!("yaml.tmp-{}", std::process::id()));
        std::fs::write(&tmp, text.as_bytes())?;
        if let Err(err) = std::fs::rename(&tmp, path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(ConfigError::Io(err));
        }
        Ok(())
    }

    /// Check invariants that serde cannot express.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.version != CONFIG_VERSION {
            return Err(ConfigError::UnsupportedVersion {
                found: self.version,
                supported: CONFIG_VERSION,
            });
        }
        validate_name_list("engine.processors", &self.engine.processors)?;
        validate_name_list("engine.segmentors", &self.engine.segmentors)?;
        validate_name_list("engine.translators", &self.engine.translators)?;
        validate_name_list("engine.filters", &self.engine.filters)?;

        if self.speller.alphabet.is_empty() {
            return Err(ConfigError::Invalid(
                "speller.alphabet must not be empty".into(),
            ));
        }
        for (index, rule) in self.speller.algebra.iter().enumerate() {
            if rule.trim().is_empty() {
                return Err(ConfigError::Invalid(format!(
                    "speller.algebra[{index}] must not be empty"
                )));
            }
        }

        if self.script_translator.dictionary.trim().is_empty() {
            return Err(ConfigError::Invalid(
                "script_translator.dictionary must not be empty".into(),
            ));
        }
        for (name, instance) in &self.translators {
            if name.trim().is_empty() {
                return Err(ConfigError::Invalid(
                    "translators must have a non-empty instance name".into(),
                ));
            }
            if instance.dictionary.trim().is_empty() {
                return Err(ConfigError::Invalid(format!(
                    "translators.{name}.dictionary must not be empty"
                )));
            }
            if !instance.initial_quality.is_finite() {
                return Err(ConfigError::Invalid(format!(
                    "translators.{name}.initial_quality must be finite"
                )));
            }
        }
        if !self.script_translator.initial_quality.is_finite() {
            return Err(ConfigError::Invalid(
                "script_translator.initial_quality must be finite".into(),
            ));
        }
        if !self.script_translator.word_penalty.is_finite()
            || self.script_translator.word_penalty < 0.0
        {
            return Err(ConfigError::Invalid(format!(
                "script_translator.word_penalty must be a finite number >= 0, got {}",
                self.script_translator.word_penalty
            )));
        }

        if !(1..=20).contains(&self.menu.page_size) {
            return Err(ConfigError::Invalid(format!(
                "menu.page_size must be between 1 and 20, got {}",
                self.menu.page_size
            )));
        }
        if self.menu.max_candidates > 0 && self.menu.max_candidates < self.menu.page_size {
            return Err(ConfigError::Invalid(format!(
                "menu.max_candidates must be 0 (auto) or at least menu.page_size, got {}",
                self.menu.max_candidates
            )));
        }
        if self.menu.max_candidates > 1000 {
            return Err(ConfigError::Invalid(format!(
                "menu.max_candidates must be at most 1000, got {}",
                self.menu.max_candidates
            )));
        }
        if self.menu.select_keys.is_empty() {
            return Err(ConfigError::Invalid(
                "menu.select_keys must not be empty".into(),
            ));
        }

        if self.user_dict.enabled {
            if self.user_dict.path.is_empty() {
                return Err(ConfigError::Invalid(
                    "user_dict.path must not be empty when enabled".into(),
                ));
            }
            let path = Path::new(&self.user_dict.path);
            if path.is_absolute()
                || path
                    .components()
                    .any(|c| c == std::path::Component::ParentDir)
            {
                return Err(ConfigError::Invalid(
                    "user_dict.path must be a relative path inside the data directory".into(),
                ));
            }
        }

        for (section, conversion) in [("simplifier", &self.simplifier), ("emoji", &self.emoji)] {
            if conversion.opencc_config.trim().is_empty() {
                return Err(ConfigError::Invalid(format!(
                    "{section}.opencc_config must not be empty"
                )));
            }
            if conversion.option_name.trim().is_empty() {
                return Err(ConfigError::Invalid(format!(
                    "{section}.option_name must not be empty"
                )));
            }
            if !matches!(conversion.tips.as_str(), "none" | "char" | "all") {
                return Err(ConfigError::Invalid(format!(
                    "{section}.tips must be one of none, char, all (got {:?})",
                    conversion.tips
                )));
            }
        }

        Ok(())
    }
}

/// Older Yunshu versions stored `full_width` / `full_punct` at the top level.
/// Translate them into the new `switches` section before deserialization.
fn migrate_legacy_config(value: &mut serde_yaml::Value) {
    let Some(map) = value.as_mapping_mut() else {
        return;
    };

    migrate_legacy_switches(map);
    migrate_v1_config(map);
}

/// Bring a version 1 file up to `CONFIG_VERSION`.
///
/// Version 2 split the single pinyin dictionary into named dictionaries and
/// added the translator instances that read them; a v1 file lists neither the
/// instances nor a dictionary name, so it would keep loading only pinyin.
fn migrate_v1_config(map: &mut serde_yaml::Mapping) {
    let version = map
        .get(serde_yaml::Value::String("version".into()))
        .and_then(serde_yaml::Value::as_u64)
        .unwrap_or(1) as u32;
    if version >= CONFIG_VERSION {
        return;
    }

    migrate_dictionary_list(map);
    migrate_translator_list(map);
    // A v1 file always wrote `pins: {}` (the empty default), which would
    // shadow the pins that now ship by default.
    if let Some(serde_yaml::Value::Mapping(section)) =
        map.get_mut(serde_yaml::Value::String("pin_candidate".into()))
    {
        let key = serde_yaml::Value::String("pins".into());
        if let Some(serde_yaml::Value::Mapping(pins)) = section.get(&key) {
            if pins.is_empty() {
                section.remove(&key);
            }
        }
    }

    map.insert(
        serde_yaml::Value::String("version".into()),
        serde_yaml::Value::Number(CONFIG_VERSION.into()),
    );
}

/// Add the dictionary-bound translators a v1 `engine.translators` lacks.
fn migrate_translator_list(map: &mut serde_yaml::Mapping) {
    let Some(serde_yaml::Value::Sequence(translators)) =
        map.get_mut(serde_yaml::Value::String("engine".into()))
            .and_then(|engine| engine.as_mapping_mut())
            .and_then(|engine| engine.get_mut(serde_yaml::Value::String("translators".into())))
    else {
        return;
    };

    for (after, name) in [
        ("script_translator", "table_translator@melt_eng"),
        ("table_translator@melt_eng", "table_translator@custom_phrase"),
    ] {
        let exists = translators
            .iter()
            .any(|value| value.as_str() == Some(name));
        if exists {
            continue;
        }
        let position = translators
            .iter()
            .position(|value| value.as_str() == Some(after))
            .map(|index| index + 1)
            .or_else(|| {
                translators
                    .iter()
                    .position(|value| value.as_str() == Some("script_translator"))
                    .map(|index| index + 1)
            });
        let value = serde_yaml::Value::String(name.to_string());
        match position {
            Some(index) if index <= translators.len() => translators.insert(index, value),
            _ => translators.push(value),
        }
    }
}

fn migrate_legacy_switches(map: &mut serde_yaml::Mapping) {
    let full_width = map
        .remove(serde_yaml::Value::String("full_width".into()))
        .and_then(|value| value.as_bool());
    let full_punct = map
        .remove(serde_yaml::Value::String("full_punct".into()))
        .and_then(|value| value.as_bool());

    if full_width.is_none() && full_punct.is_none() {
        return;
    }

    // If the new section already exists, it wins; only drop the legacy keys.
    if map.contains_key(serde_yaml::Value::String("switches".into())) {
        return;
    }

    let mut switches = serde_yaml::Mapping::new();
    if let Some(full_width) = full_width {
        switches.insert("full_shape".into(), full_width.into());
    }
    if let Some(full_punct) = full_punct {
        switches.insert("ascii_punct".into(), (!full_punct).into());
    }
    map.insert("switches".into(), switches.into());
}

/// `script_translator.dictionaries: [8105, base, ext]` was a list, but the
/// engine has always loaded exactly one compiled dictionary: rime merges
/// imported tables at compile time. Keep old configs loadable.
fn migrate_dictionary_list(map: &mut serde_yaml::Mapping) {
    let Some(serde_yaml::Value::Mapping(section)) =
        map.get_mut(serde_yaml::Value::String("script_translator".into()))
    else {
        return;
    };
    let key = serde_yaml::Value::String("dictionaries".into());
    let Some(serde_yaml::Value::Sequence(list)) = section.remove(&key) else {
        return;
    };
    // A list of several entries described the parts of one dictionary (they
    // were merged at compile time by `import_tables`), so the merged name is
    // the only faithful translation. A single entry was a literal name.
    let chosen = match (list.len(), list.first().and_then(serde_yaml::Value::as_str)) {
        (1, Some(name)) => name.to_string(),
        _ => "rime_ice".to_string(),
    };
    section.insert(
        serde_yaml::Value::String("dictionary".into()),
        serde_yaml::Value::String(chosen),
    );
}

fn validate_name_list(label: &str, names: &[String]) -> Result<(), ConfigError> {
    if names.is_empty() {
        return Err(ConfigError::Invalid(format!("{label} must not be empty")));
    }
    for (index, name) in names.iter().enumerate() {
        if name.trim().is_empty() {
            return Err(ConfigError::Invalid(format!(
                "{label}[{index}] must not be empty"
            )));
        }
    }
    Ok(())
}

// ── Tests ────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("yunshu-config-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("config.yaml")
    }

    #[test]
    fn defaults_are_valid() {
        let config = Config::default();
        config.validate().unwrap();
        assert!(!config.full_width());
        assert!(config.full_punct());
        assert_eq!(config.menu.page_size, 7);
        assert!(config.script_translator.enable_sentence);
    }

    #[test]
    fn full_punct_is_inverse_of_ascii_punct() {
        let mut config = Config::default();
        config.set_full_punct(false);
        assert!(config.switches.ascii_punct);
        assert!(!config.full_punct());
        config.set_full_punct(true);
        assert!(!config.switches.ascii_punct);
    }

    #[test]
    fn roundtrip_through_yaml() {
        let mut config = Config::default();
        config.set_full_width(true);
        config.set_full_punct(false);
        config.menu.page_size = 5;
        config.speller.algebra.push("derive/^l/n/".into());

        let text = config.to_yaml_string().unwrap();
        let loaded = Config::from_yaml_str(&text).unwrap();
        assert_eq!(config, loaded);
    }

    #[test]
    fn unknown_field_is_rejected() {
        let text = r#"
version: 1
engine:
  processors: [speller]
  segmentors: [abc_segmentor]
  translators: [script_translator]
  filters: [uniquifier]
typo_field: true
"#;
        let err = Config::from_yaml_str(text).unwrap_err();
        assert!(matches!(err, ConfigError::Yaml(_)), "got {err}");
    }

    #[test]
    fn invalid_version_is_rejected() {
        let text = r#"
version: 99
engine:
  processors: [speller]
  segmentors: [abc_segmentor]
  translators: [script_translator]
  filters: [uniquifier]
"#;
        let err = Config::from_yaml_str(text).unwrap_err();
        assert!(matches!(
            err,
            ConfigError::UnsupportedVersion { found: 99, .. }
        ));
    }

    #[test]
    fn missing_file_loads_defaults() {
        let path = temp_path("missing");
        let _ = std::fs::remove_file(&path);
        let config = Config::load_from(&path).unwrap();
        assert_eq!(config, Config::default());
    }

    #[test]
    fn save_and_load_roundtrip() {
        let path = temp_path("roundtrip");
        let mut config = Config::default();
        config.set_full_width(true);
        config.switches.emoji = true;
        config.menu.page_size = 9;
        config.save_to(&path).unwrap();

        let loaded = Config::load_from(&path).unwrap();
        assert_eq!(config, loaded);
        assert!(loaded.full_width());
        assert!(loaded.switches.emoji);

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn legacy_top_level_switches_are_migrated() {
        let text = "full_width: true\nfull_punct: false\n";
        let config = Config::from_yaml_str(text).unwrap();
        assert!(config.full_width());
        assert!(!config.full_punct());
        assert_eq!(config.version, CONFIG_VERSION);
    }

    #[test]
    fn candidate_window_defaults_to_four_pages() {
        let mut config = Config::default();
        assert_eq!(config.menu.max_candidates, 0, "0 means derived");

        config.menu.page_size = 5;
        config.menu.max_candidates = 40;
        config.validate().unwrap();

        config.menu.max_candidates = 3; // smaller than a page
        assert!(config.validate().is_err());

        config.menu.max_candidates = 2000;
        assert!(config.validate().is_err());
    }

    #[test]
    fn translator_instances_get_their_own_dictionaries() {
        let config = Config::default();
        assert_eq!(config.script_translator.dictionary, "rime_ice");

        let melt_eng = &config.translators["melt_eng"];
        assert_eq!(melt_eng.dictionary, "melt_eng");
        assert!(melt_eng.enable_completion, "melt → melts");
        assert!(!melt_eng.enable_sentence);
        assert!(!melt_eng.enable_user_dict);

        let phrases = &config.translators["custom_phrase"];
        assert_eq!(phrases.dictionary, "custom_phrase");
        assert!(!phrases.enable_completion, "phrases match exactly");
        assert!(phrases.initial_quality > melt_eng.initial_quality);

        let translators = &config.engine.translators;
        assert!(translators.contains(&"table_translator@melt_eng".to_string()));
        assert!(translators.contains(&"table_translator@custom_phrase".to_string()));
    }

    #[test]
    fn legacy_dictionary_list_is_migrated() {
        let text = r#"
version: 1
script_translator:
  dictionaries: [8105, base, ext]
  initial_quality: 1.2
"#;
        let config = Config::from_yaml_str(text).unwrap();
        // `8105` is parsed as a number, and the old list named the *parts* of
        // rime-ice's merged dictionary, so the merged name is what to keep.
        assert_eq!(config.script_translator.dictionary, "rime_ice");

        let text = r#"
version: 1
script_translator:
  dictionaries: [8105, rime_ice]
"#;
        let config = Config::from_yaml_str(text).unwrap();
        assert_eq!(config.script_translator.dictionary, "rime_ice");
    }

    #[test]
    fn invalid_translator_instance_is_rejected() {
        let mut config = Config::default();
        config.translators.get_mut("melt_eng").unwrap().dictionary = "  ".into();
        assert!(config.validate().is_err());

        let mut config = Config::default();
        config.translators.get_mut("melt_eng").unwrap().initial_quality = f64::NAN;
        assert!(config.validate().is_err());

        let mut config = Config::default();
        config.script_translator.dictionary = String::new();
        assert!(config.validate().is_err());
    }

    #[test]
    fn version_1_config_gains_the_dictionary_translators() {
        // A file written by the previous release: no `translators:` map, the
        // old translator list, an empty pin list and a `dictionaries:` list.
        let text = r#"
version: 1
engine:
  processors: [speller]
  segmentors: [abc_segmentor]
  translators: [punct_translator, script_translator, date_translator, lunar_translator]
  filters: [uniquifier]
script_translator:
  dictionaries: ['8105', base, ext]
pin_candidate:
  pins: {}
"#;
        let config = Config::from_yaml_str(text).unwrap();
        assert_eq!(config.version, CONFIG_VERSION);
        assert_eq!(config.script_translator.dictionary, "rime_ice");

        let translators = &config.engine.translators;
        let melt = translators
            .iter()
            .position(|name| name == "table_translator@melt_eng")
            .expect("melt_eng is added");
        let phrases = translators
            .iter()
            .position(|name| name == "table_translator@custom_phrase")
            .expect("custom_phrase is added");
        let script = translators
            .iter()
            .position(|name| name == "script_translator")
            .unwrap();
        let date = translators
            .iter()
            .position(|name| name == "date_translator")
            .unwrap();
        assert!(script < melt && melt < phrases && phrases < date);

        // The empty pin list from the old default must not hide the new ones.
        assert_eq!(config.pin_candidate.pins["m"], vec!["吗", "嘛"]);

        // Saving writes version 2.
        let saved = Config::default().to_yaml_string().unwrap();
        assert!(saved.contains(&format!("version: {CONFIG_VERSION}")), "{saved}");
    }

    #[test]
    fn word_penalty_is_validated() {
        let config = Config::default();
        assert_eq!(config.script_translator.word_penalty, 50.0);

        let mut config = Config::default();
        config.script_translator.word_penalty = 0.0;
        config.validate().unwrap();

        config.script_translator.word_penalty = -1.0;
        assert!(config.validate().is_err());

        config.script_translator.word_penalty = f64::NAN;
        assert!(config.validate().is_err());
    }

    #[test]
    fn invalid_page_size_is_rejected() {
        let mut config = Config::default();
        config.menu.page_size = 0;
        assert!(config.validate().is_err());
    }

    #[test]
    fn conversion_filters_have_rime_ice_defaults() {
        let config = Config::default();
        assert_eq!(config.simplifier.opencc_config, "s2t");
        assert_eq!(config.simplifier.option_name, "traditionalization");
        assert!(config.simplifier.inherit_comment);
        assert_eq!(config.emoji.opencc_config, "emoji");
        assert_eq!(config.emoji.option_name, "emoji");
        assert!(!config.emoji.inherit_comment);
        assert!(config.engine.filters.contains(&"emoji".to_string()));
        // Emoji comes before uniquifier so duplicates are removed afterwards.
        let filters = &config.engine.filters;
        let emoji = filters.iter().position(|f| f == "emoji").unwrap();
        let uniquifier = filters.iter().position(|f| f == "uniquifier").unwrap();
        assert!(emoji < uniquifier);
    }

    #[test]
    fn invalid_conversion_settings_are_rejected() {
        let mut config = Config::default();
        config.emoji.tips = "some".into();
        assert!(config.validate().is_err());

        let mut config = Config::default();
        config.simplifier.opencc_config = " ".into();
        assert!(config.validate().is_err());

        let mut config = Config::default();
        config.emoji.option_name = String::new();
        assert!(config.validate().is_err());
    }
}
