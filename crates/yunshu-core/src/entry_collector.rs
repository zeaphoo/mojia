//! EntryCollector: parse rime-ice .dict.yaml files and build the syllabary
//! and raw dictionary entries.
//!
//! Mirrors librime's `EntryCollector` which collects RawDictEntry items
//! from .dict.yaml source files. The collector handles:
//! - YAML front matter parsing (delegated to dict_settings)
//! - Import table resolution (recursive)
//! - Entry line parsing (text\tcode\t[weight])
//! - Syllabary collection (unique pinyin syllables)
//! - Automatic pinyin lookup for entries without explicit code

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use crate::dict_entry::{RawCode, RawDictEntry};
use crate::dict_settings::{parse_dict_settings, DictSettings};

/// The entry collector holds parsed raw entries and the syllabary.
#[derive(Debug, Clone, Default)]
pub struct EntryCollector {
    /// Unique set of all pinyin syllables across all dicts.
    pub syllabary: BTreeSet<String>,
    /// Raw entries (text, code-as-strings, weight).
    pub entries: Vec<RawDictEntry>,
    /// Number of entries skipped (no code, duplicate, etc.).
    pub skipped: usize,
}

impl EntryCollector {
    pub fn new() -> Self {
        EntryCollector {
            syllabary: BTreeSet::new(),
            entries: Vec::new(),
            skipped: 0,
        }
    }

    /// Collect entries from a .dict.yaml file, resolving its imports.
    ///
    /// `dict_path`: path to the .dict.yaml file (e.g. "rime_ice.dict.yaml")
    /// `dict_root`: base directory for resolving relative imports
    pub fn collect_file(&mut self, dict_path: &Path, dict_root: &Path) -> Result<(), CollectionError> {
        let content = fs::read_to_string(dict_path)
            .map_err(|e| CollectionError::Io(format!("reading {:?}: {}", dict_path, e)))?;

        let lines: Vec<String> = content.lines().map(|l| l.to_string()).collect();

        let (settings, entry_start) = parse_dict_settings(&lines)
            .map_err(|e| CollectionError::Parse(format!("{:?}: {}", dict_path, e)))?;

        // Handle import_tables (for aggregator dicts like rime_ice.dict.yaml)
        if settings.has_imports && !settings.import_tables.is_empty() {
            for import_name in &settings.import_tables {
                let import_path = settings.resolve_import(import_name, dict_root.to_str().unwrap_or(""));
                if import_path.exists() {
                    self.collect_file(&import_path, dict_root)?;
                } else {
                    // Try alternative resolution: relative to the dict file itself
                    let alt_path = dict_path.parent().unwrap_or(dict_root).join(import_name)
                        .with_extension("dict.yaml");
                    if alt_path.exists() {
                        self.collect_file(&alt_path, dict_root)?;
                    } else {
                        eprintln!("Warning: import table not found: {:?} (tried {:?} and {:?})",
                                  import_name, import_path, alt_path);
                    }
                }
            }
            return Ok(());
        }

        // Parse entry lines
        self.collect_entries(&lines[entry_start..], &settings, dict_path)?;

        Ok(())
    }

    /// Parse entry lines from a dict file. The lines should start after the
    /// YAML front matter closing `...` marker.
    fn collect_entries(
        &mut self,
        lines: &[String],
        settings: &DictSettings,
        _source_path: &Path,
    ) -> Result<(), CollectionError> {
        let has_code = settings.has_code_column();
        let has_weight = settings.has_weight_column();

        // Determine column indices
        let text_idx = settings.columns.iter().position(|c| c == "text");
        let code_idx = if has_code {
            settings.columns.iter().position(|c| c == "code")
        } else {
            None
        };
        let weight_idx = if has_weight {
            settings.columns.iter().position(|c| c == "weight")
        } else {
            None
        };

        let text_idx = text_idx.unwrap_or(0);

        for (_line_num, line) in lines.iter().enumerate() {
            let trimmed = line.trim();

            // Skip comments, blank lines, and entry separators
            if trimmed.is_empty()
                || trimmed.starts_with('#')
                || trimmed.starts_with("---")
                || trimmed.starts_with("...")
            {
                continue;
            }

            // Split by tab
            let parts: Vec<&str> = line.split('\t').collect();

            if parts.len() <= text_idx {
                continue;
            }

            let text = parts[text_idx].trim().to_string();
            if text.is_empty() {
                continue;
            }

            // Extract pinyin code
            let raw_code = if has_code {
                if let Some(idx) = code_idx {
                    if idx < parts.len() {
                        Some(RawCode::from_string(parts[idx]))
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            };

            // Extract weight
            let weight: f64 = if let Some(idx) = weight_idx {
                if idx < parts.len() {
                    parts[idx].trim().parse().unwrap_or(100.0)
                } else {
                    100.0
                }
            } else {
                // Default weight when no weight column
                if parts.len() > 1 && has_weight {
                    parts[1].trim().parse().unwrap_or(100.0)
                } else {
                    100.0
                }
            };

            match raw_code {
                Some(code) if !code.is_empty() => {
                    // Add syllables to syllabary
                    for syl in code.iter() {
                        if !syl.is_empty() {
                            self.syllabary.insert(syl.to_string());
                        }
                    }
                    self.entries.push(RawDictEntry {
                        text,
                        raw_code: code,
                        weight,
                    });
                }
                _ => {
                    // No code available — for dicts like tencent.dict.yaml
                    // that only have text+weight. We skip these for now;
                    // full support would require character-level pinyin lookup.
                    self.skipped += 1;
                }
            }
        }

        Ok(())
    }

    /// Collect a specific dict by name from a base path.
    /// Handles both "name" and "name.dict.yaml".
    pub fn collect_named_dict(&mut self, name: &str, dict_dir: &Path) -> Result<(), CollectionError> {
        // Try with .dict.yaml extension first
        let path = if name.ends_with(".dict.yaml") {
            dict_dir.join(name)
        } else {
            dict_dir.join(format!("{}.dict.yaml", name))
        };

        if path.exists() {
            self.collect_file(&path, dict_dir)
        } else {
            // Try relative to dict_dir parent
            let parent = dict_dir.parent().unwrap_or(dict_dir);
            let alt_path = if name.ends_with(".dict.yaml") {
                parent.join(name)
            } else {
                parent.join(format!("{}.dict.yaml", name))
            };

            if alt_path.exists() {
                self.collect_file(&alt_path, parent)
            } else {
                Err(CollectionError::NotFound(name.to_string()))
            }
        }
    }

    /// Merge another collector's data into this one.
    pub fn merge(&mut self, other: EntryCollector) {
        self.syllabary.extend(other.syllabary);
        self.entries.extend(other.entries);
        self.skipped += other.skipped;
    }
}

/// Errors that can occur during dictionary collection.
#[derive(Debug)]
pub enum CollectionError {
    NotFound(String),
    Io(String),
    Parse(String),
}

impl std::fmt::Display for CollectionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CollectionError::NotFound(name) => write!(f, "dict file not found: {}", name),
            CollectionError::Io(msg) => write!(f, "IO error: {}", msg),
            CollectionError::Parse(msg) => write!(f, "parse error: {}", msg),
        }
    }
}

impl std::error::Error for CollectionError {}

/// Build reversed index from character → list of pinyin readings.
/// This is used to provide automatic pinyin for entries (like tencent.dict.yaml)
/// that have text+weight but no explicit pinyin code.
#[derive(Debug, Clone, Default)]
pub struct CharPinyinTable {
    /// Maps a single Chinese character to its possible pinyin readings.
    readings: std::collections::HashMap<char, Vec<String>>,
}

impl CharPinyinTable {
    pub fn new() -> Self {
        CharPinyinTable {
            readings: std::collections::HashMap::new(),
        }
    }

    /// Build from existing entry data — for each single-character entry,
    /// record its pinyin reading.
    pub fn build_from_entries(&mut self, entries: &[RawDictEntry]) {
        for entry in entries {
            if entry.text.chars().count() == 1 && !entry.raw_code.is_empty() {
                let ch = entry.text.chars().next().unwrap();
                for syl in entry.raw_code.iter() {
                    self.readings
                        .entry(ch)
                        .or_default()
                        .push(syl.to_string());
                }
            }
        }
    }

    /// Look up pinyin readings for a character.
    pub fn get(&self, ch: char) -> Option<&[String]> {
        self.readings.get(&ch).map(|v| v.as_slice())
    }

    /// Attempt to generate pinyin code for arbitrary text.
    /// Returns None if any character lacks a known reading.
    pub fn code_for_text(&self, text: &str) -> Option<RawCode> {
        let mut code = RawCode::new();
        for ch in text.chars() {
            match self.get(ch) {
                Some(readings) => {
                    code.push(&readings[0]); // Use first (most common) reading
                }
                None => return None,
            }
        }
        Some(code)
    }
}

/// A single-character pinyin map entry for the syllabary.
#[derive(Debug, Clone)]
pub struct CharPinyinEntry {
    pub character: char,
    pub pinyin: Vec<String>,
    pub weight: f64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn test_parse_entry_line() {
        // Use the actual base.dict.yaml if it exists
        let dict_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join(".links/rime-ice/cn_dicts");

        if !dict_root.exists() {
            eprintln!("Skipping test — rime-ice dicts not found at {:?}", dict_root);
            return;
        }

        let mut collector = EntryCollector::new();
        let base_path = dict_root.join("base.dict.yaml");
        assert!(base_path.exists(), "base.dict.yaml should exist at {:?}", base_path);

        collector.collect_file(&base_path, &dict_root).unwrap();

        // Should have collected many entries
        assert!(!collector.entries.is_empty(), "should have entries");
        assert!(!collector.syllabary.is_empty(), "should have syllables");

        // Verify some common pinyin syllables exist
        assert!(collector.syllabary.contains("ni"), "ni should be in syllabary");
        assert!(collector.syllabary.contains("hao"), "hao should be in syllabary");
        assert!(collector.syllabary.contains("de"), "de should be in syllabary");
    }

    #[test]
    fn test_raw_code_parsing() {
        let code = RawCode::from_string("ni hao");
        assert_eq!(code.len(), 2);
        assert_eq!(code.iter().collect::<Vec<_>>(), vec!["ni", "hao"]);
        assert_eq!(code.to_string(), "ni hao");
    }

    #[test]
    fn test_parse_with_imports() {
        let rime_ice_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join(".links/rime-ice");

        if !rime_ice_dir.exists() {
            eprintln!("Skipping test — rime-ice not found at {:?}", rime_ice_dir);
            return;
        }

        let rime_ice_path = rime_ice_dir.join("rime_ice.dict.yaml");
        if !rime_ice_path.exists() {
            eprintln!("Skipping test — rime_ice.dict.yaml not found");
            return;
        }

        let mut collector = EntryCollector::new();
        collector.collect_file(&rime_ice_path, &rime_ice_dir).unwrap();

        // Should have collected entries from imported tables too
        assert!(!collector.entries.is_empty());
        assert!(!collector.syllabary.is_empty());
        eprintln!("Collected {} entries, {} syllables, {} skipped",
                  collector.entries.len(), collector.syllabary.len(), collector.skipped);
    }
}
