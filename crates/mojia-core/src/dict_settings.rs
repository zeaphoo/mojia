//! DictSettings: parsed YAML front matter from .dict.yaml files.
//!
//! Rime .dict.yaml files have a YAML header between `---` markers:
//! ```yaml
//! name: 8105
//! version: "2026-07-01"
//! sort: by_weight
//! import_tables:
//!   - cn_dicts/8105
//!   - cn_dicts/base
//! columns:
//!   - text
//!   - code
//!   - weight
//! ...

use std::fmt;
use std::path::PathBuf;

/// Parsed settings from a .dict.yaml file's YAML front matter.
#[derive(Debug, Clone, Default)]
pub struct DictSettings {
    /// Dictionary name (e.g. "8105", "base", "ext").
    pub name: String,
    /// Version string (e.g. "2026-07-01").
    pub version: String,
    /// Sort order: "by_weight", "by_pinyin", or empty.
    pub sort: String,
    /// Referenced dictionaries to import (for top-level aggregators).
    pub import_tables: Vec<String>,
    /// Column definitions: which columns the entry lines contain.
    /// librime defaults to ["text", "code", "weight"] when absent.
    /// Some dicts override, e.g. ["text", "weight"] for tencent.dict.yaml.
    pub columns: Vec<String>,
    /// Whether this is a top-level aggregator dict (has import_tables).
    pub has_imports: bool,
    /// Whether rule-based encoder is enabled (encoder.rules is configured).
    pub use_rule_based_encoder: bool,
    /// Rule-based encoder formulas (e.g. "AaAbBaBb").
    pub encoder_rules: Vec<String>,
    /// Encoder exclude patterns (regex or literal).
    pub encoder_exclude_patterns: Vec<String>,
    /// Encoder tail anchor string.
    pub encoder_tail_anchor: String,
    /// Maximum phrase length for encoding.
    pub max_phrase_length: i32,
    /// Minimum phrase weight for encoding.
    pub min_phrase_weight: f64,
}

impl DictSettings {
    pub fn new() -> Self {
        DictSettings {
            columns: vec!["text".to_string(), "code".to_string(), "weight".to_string()],
            ..Default::default()
        }
    }

    /// Check if the entry format includes a pinyin code column.
    pub fn has_code_column(&self) -> bool {
        self.columns.contains(&"code".to_string())
    }

    /// Check if the entry format includes a weight column.
    pub fn has_weight_column(&self) -> bool {
        self.columns.contains(&"weight".to_string())
    }

    /// Whether the rule-based encoder is enabled.
    pub fn use_rule_based_encoder(&self) -> bool {
        self.use_rule_based_encoder
    }

    /// Resolve an import table name to an absolute path.
    /// Import names can be relative (e.g. "cn_dicts/8105") or just a name.
    pub fn resolve_import(&self, import_name: &str, dict_dir: &str) -> PathBuf {
        let path = PathBuf::from(import_name);
        if path.is_absolute() {
            path.with_extension("dict.yaml")
        } else {
            // Try relative to dict_dir first
            let candidate = PathBuf::from(dict_dir).join(import_name);
            candidate.with_extension("dict.yaml")
        }
    }
}

/// Parse YAML front matter from a .dict.yaml file.
///
/// Returns the parsed settings and the byte offset where entry lines begin
/// (after the closing `...` marker).
pub fn parse_dict_settings(lines: &[String]) -> Result<(DictSettings, usize), DictSettingsError> {
    let mut settings = DictSettings::new();

    // Find the opening --- marker
    let front_start = lines
        .iter()
        .position(|l| l.trim() == "---")
        .ok_or(DictSettingsError::NoFrontMatter)?;

    // Check for a second --- marker (closing the front matter)
    let front_end = lines[front_start + 1..]
        .iter()
        .position(|l| l.trim() == "---" || l.trim() == "...")
        .map(|pos| front_start + 1 + pos);

    let settings_block_end = match front_end {
        Some(end) => end,
        None => return Err(DictSettingsError::UnclosedFrontMatter),
    };

    // Parse the YAML lines between the markers
    for line in &lines[front_start + 1..settings_block_end] {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        if let Some((key, value)) = parse_yaml_key_value(trimmed) {
            match key {
                "name" => settings.name = value,
                "version" => settings.version = value.trim_matches('"').to_string(),
                "sort" => settings.sort = value,
                "import_tables" => {
                    settings.has_imports = true;
                    // Parse subsequent lines with "- " prefix
                    let rest = &lines[front_start + 1..settings_block_end];
                    let import_start = front_start
                        + 1
                        + rest
                            .iter()
                            .position(|l| {
                                l.trim() == "import_tables:"
                                    || l.trim().starts_with("import_tables:")
                            })
                            .unwrap();
                    for import_line in &lines[import_start + 1..settings_block_end] {
                        let import_trimmed = import_line.trim();
                        if import_trimmed.is_empty() || import_trimmed.starts_with('#') {
                            continue;
                        }
                        if import_trimmed.starts_with("- ") {
                            let name = strip_inline_comment(&import_trimmed[2..]);
                            if !name.is_empty() {
                                settings.import_tables.push(name.to_string());
                            }
                        } else if !import_trimmed.starts_with('-') {
                            break;
                        }
                    }
                }
                "columns" => {
                    // Parse column definitions
                    let rest = &lines[front_start + 1..settings_block_end];
                    let col_start = front_start
                        + 1
                        + rest
                            .iter()
                            .position(|l| {
                                l.trim() == "columns:" || l.trim().starts_with("columns:")
                            })
                            .unwrap();
                    let mut cols = Vec::new();
                    for col_line in &lines[col_start + 1..settings_block_end] {
                        let col_trimmed = col_line.trim();
                        if col_trimmed.is_empty() || col_trimmed.starts_with('#') {
                            continue;
                        }
                        if col_trimmed.starts_with("- ") {
                            cols.push(strip_inline_comment(&col_trimmed[2..]).to_string());
                        } else if !col_trimmed.starts_with('-') {
                            break;
                        }
                    }
                    if !cols.is_empty() {
                        settings.columns = cols;
                    }
                }
                "max_phrase_length" => {
                    if let Ok(v) = value.parse::<i32>() {
                        settings.max_phrase_length = v;
                    }
                }
                "min_phrase_weight" => {
                    if let Ok(v) = value.parse::<f64>() {
                        settings.min_phrase_weight = v;
                    }
                }
                "encoder" => {
                    // Parse encoder sub-section with rules, exclude_patterns, tail_anchor
                    settings.use_rule_based_encoder = true;
                    let rest = &lines[front_start + 1..settings_block_end];
                    let encoder_start = front_start
                        + 1
                        + rest
                            .iter()
                            .position(|l| {
                                l.trim() == "encoder:" || l.trim().starts_with("encoder:")
                            })
                            .unwrap();
                    let mut in_encoder = false;
                    let mut in_rules = false;
                    let mut in_exclude = false;
                    for enc_line in &lines[encoder_start + 1..settings_block_end] {
                        let t = enc_line.trim();
                        if t.starts_with("rules:") {
                            in_rules = true;
                            in_exclude = false;
                            in_encoder = true;
                        } else if t.starts_with("exclude_patterns:") {
                            in_exclude = true;
                            in_rules = false;
                            in_encoder = true;
                        } else if t == "tail_anchor:" || t.starts_with("tail_anchor:") {
                            if let Some((_, v)) = parse_yaml_key_value(t) {
                                settings.encoder_tail_anchor = v;
                            }
                            in_rules = false;
                            in_exclude = false;
                        } else if t.starts_with("- ") && in_encoder {
                            if in_rules {
                                settings
                                    .encoder_rules
                                    .push(strip_inline_comment(&t[2..]).to_string());
                            } else if in_exclude {
                                settings
                                    .encoder_exclude_patterns
                                    .push(strip_inline_comment(&t[2..]).to_string());
                            }
                        } else if !t.starts_with('-') && !t.starts_with('#') {
                            in_encoder = false;
                            in_rules = false;
                            in_exclude = false;
                        }
                    }
                }
                _ => {}
            }
        }
    }

    // Find the entry start (after `...` marker)
    let entry_start = lines[settings_block_end..]
        .iter()
        .position(|l| l.trim() == "...")
        .map(|pos| settings_block_end + 1 + pos)
        .unwrap_or(settings_block_end);

    Ok((settings, entry_start))
}

/// Strip a trailing `# comment` from a YAML scalar/list item.
fn strip_inline_comment(value: &str) -> &str {
    value.split('#').next().unwrap_or(value).trim()
}

/// Parse a simple "key: value" YAML pair.
fn parse_yaml_key_value(line: &str) -> Option<(&str, String)> {
    let colon_pos = line.find(':')?;
    if colon_pos == 0 {
        return None;
    }
    let key = line[..colon_pos].trim();
    let value = line[colon_pos + 1..].trim().to_string();
    Some((key, value))
}

/// Errors that can occur during dict settings parsing.
#[derive(Debug, Clone)]
pub enum DictSettingsError {
    NoFrontMatter,
    UnclosedFrontMatter,
    IoError(String),
}

impl fmt::Display for DictSettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DictSettingsError::NoFrontMatter => write!(f, "no YAML front matter (---) found"),
            DictSettingsError::UnclosedFrontMatter => write!(f, "unclosed YAML front matter"),
            DictSettingsError::IoError(msg) => write!(f, "IO error: {}", msg),
        }
    }
}

impl std::error::Error for DictSettingsError {}

impl From<std::io::Error> for DictSettingsError {
    fn from(e: std::io::Error) -> Self {
        DictSettingsError::IoError(e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_basic_settings() {
        let content = vec![
            "# comment".to_string(),
            "---".to_string(),
            "name: 8105".to_string(),
            "version: \"2026-07-01\"".to_string(),
            "sort: by_weight".to_string(),
            "...".to_string(),
            "这\tzhei\t17648808".to_string(),
        ];

        let (settings, entry_start) = parse_dict_settings(&content).unwrap();
        assert_eq!(settings.name, "8105");
        assert_eq!(settings.version, "2026-07-01");
        assert_eq!(settings.sort, "by_weight");
        assert_eq!(entry_start, 6);
    }

    #[test]
    fn test_parse_import_tables() {
        let content = vec![
            "---".to_string(),
            "name: rime_ice".to_string(),
            "import_tables:".to_string(),
            "  - cn_dicts/8105".to_string(),
            "  - cn_dicts/base".to_string(),
            "...".to_string(),
        ];

        let (settings, _) = parse_dict_settings(&content).unwrap();
        assert!(settings.has_imports);
        assert_eq!(settings.import_tables.len(), 2);
        assert_eq!(settings.import_tables[0], "cn_dicts/8105");
    }

    #[test]
    fn test_parse_import_tables_with_comments() {
        let content = vec![
            "---".to_string(),
            "name: rime_ice".to_string(),
            "import_tables:".to_string(),
            "  - cn_dicts/8105     # 字表".to_string(),
            "  # - cn_dicts/41448  # 大字表".to_string(),
            "  - cn_dicts/base     # 基础词库".to_string(),
            "...".to_string(),
        ];

        let (settings, _) = parse_dict_settings(&content).unwrap();
        assert_eq!(
            settings.import_tables,
            vec!["cn_dicts/8105".to_string(), "cn_dicts/base".to_string()]
        );
    }

    #[test]
    fn test_parse_custom_columns() {
        let content = vec![
            "---".to_string(),
            "name: tencent".to_string(),
            "columns:".to_string(),
            "  - text".to_string(),
            "  - weight".to_string(),
            "...".to_string(),
        ];

        let (settings, _) = parse_dict_settings(&content).unwrap();
        assert_eq!(settings.columns.len(), 2);
        assert_eq!(settings.columns[0], "text");
        assert_eq!(settings.columns[1], "weight");
        assert!(!settings.has_code_column());
        assert!(settings.has_weight_column());
    }
}
