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

use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::dict_entry::{RawCode, RawDictEntry};
use crate::dict_settings::{parse_dict_settings, DictSettings};

/// An entry from a code-less dictionary (e.g. `tencent.dict.yaml`) that still
/// needs a pinyin code derived from its characters.
#[derive(Debug, Clone)]
struct PendingEntry {
    text: String,
    weight: f64,
}

/// The entry collector holds parsed raw entries and the syllabary.
#[derive(Debug, Clone, Default)]
pub struct EntryCollector {
    /// Unique set of all pinyin syllables across all dicts.
    pub syllabary: BTreeSet<String>,
    /// Raw entries (text, code-as-strings, weight).
    pub entries: Vec<RawDictEntry>,
    /// Number of entries skipped (no code, duplicate, etc.).
    pub skipped: usize,
    /// Entries waiting for automatic pinyin encoding.
    pending: Vec<PendingEntry>,
    /// `(text, code)` pairs already collected. Earlier dictionaries win.
    seen: HashSet<(String, String)>,
    /// Files already visited, to make recursive imports safe.
    visited: HashSet<PathBuf>,
}

impl EntryCollector {
    pub fn new() -> Self {
        EntryCollector {
            syllabary: BTreeSet::new(),
            entries: Vec::new(),
            skipped: 0,
            pending: Vec::new(),
            seen: HashSet::new(),
            visited: HashSet::new(),
        }
    }

    /// Collect entries from a .dict.yaml file, resolving its imports.
    ///
    /// `dict_path`: path to the .dict.yaml file (e.g. "rime_ice.dict.yaml")
    /// `dict_root`: base directory for resolving relative imports
    pub fn collect_file(
        &mut self,
        dict_path: &Path,
        dict_root: &Path,
    ) -> Result<(), CollectionError> {
        // Recursive imports must not loop back to the same file.
        let identity = fs::canonicalize(dict_path).unwrap_or_else(|_| dict_path.to_path_buf());
        if !self.visited.insert(identity) {
            return Ok(());
        }

        let content = fs::read_to_string(dict_path)
            .map_err(|e| CollectionError::Io(format!("reading {:?}: {}", dict_path, e)))?;

        let lines: Vec<String> = content.lines().map(|l| l.to_string()).collect();

        let (settings, entry_start) = parse_dict_settings(&lines)
            .map_err(|e| CollectionError::Parse(format!("{:?}: {}", dict_path, e)))?;

        // Resolve import_tables first, so earlier dictionaries win on
        // duplicates. An aggregator may also have entries of its own after
        // the import list (rime_ice.dict.yaml has A–Z and digits), so keep
        // parsing this file instead of returning early.
        if settings.has_imports && !settings.import_tables.is_empty() {
            for import_name in &settings.import_tables {
                let import_path =
                    settings.resolve_import(import_name, dict_root.to_str().unwrap_or(""));
                if import_path.exists() {
                    self.collect_file(&import_path, dict_root)?;
                } else {
                    // Try alternative resolution: relative to the dict file itself
                    let alt_path = dict_path
                        .parent()
                        .unwrap_or(dict_root)
                        .join(import_name)
                        .with_extension("dict.yaml");
                    if alt_path.exists() {
                        self.collect_file(&alt_path, dict_root)?;
                    } else {
                        eprintln!(
                            "Warning: import table not found: {:?} (tried {:?} and {:?})",
                            import_name, import_path, alt_path
                        );
                    }
                }
            }
        }

        // Parse this file's own entry lines.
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
                    self.add_entry(text, code, weight);
                }
                _ => {
                    // No code column: derive it later from the character table
                    // (tencent.dict.yaml is text+weight only).
                    self.pending.push(PendingEntry { text, weight });
                }
            }
        }

        Ok(())
    }

    /// Add an entry unless an earlier dictionary already provided the same
    /// text with the same code. rime-ice's import order is significant:
    /// the first dictionary wins.
    fn add_entry(&mut self, text: String, code: RawCode, weight: f64) {
        let key = (text.clone(), code.to_string());
        if !self.seen.insert(key) {
            self.skipped += 1;
            return;
        }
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

    /// Collect a plain `tabledb` text file (rime's `custom_phrase.txt`).
    ///
    /// Format: `text<TAB>code[<TAB>weight]`, one entry per line, `#` lines are
    /// comments (including rime's `#@/db_name` directives). Codes are free-form
    /// and may span several space-separated tokens, which is why this file
    /// cannot be merged into the pinyin dictionary's prism.
    pub fn collect_table_text(&mut self, path: &Path) -> Result<(), CollectionError> {
        let content = fs::read_to_string(path)
            .map_err(|e| CollectionError::Io(format!("reading {:?}: {}", path, e)))?;

        for (index, line) in content.lines().enumerate() {
            let line = line.trim_end_matches(['\r', '\n']);
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }

            let mut fields = trimmed.split('\t');
            let Some(text) = fields.next().map(str::trim).filter(|t| !t.is_empty()) else {
                self.skipped += 1;
                continue;
            };
            let Some(code) = fields.next().map(str::trim).filter(|c| !c.is_empty()) else {
                return Err(CollectionError::Parse(format!(
                    "{:?}:{}: missing code column",
                    path,
                    index + 1
                )));
            };
            let weight = fields
                .next()
                .and_then(|w| w.trim().parse::<f64>().ok())
                .unwrap_or(0.0);

            let mut raw_code = RawCode::new();
            for syllable in code.split_whitespace() {
                raw_code.push(syllable);
            }
            if raw_code.is_empty() {
                self.skipped += 1;
                continue;
            }
            self.add_entry(text.to_string(), raw_code, weight);
        }

        Ok(())
    }

    /// Resolve code-less entries after all dictionaries have been collected.
    ///
    /// rime-ice's `tencent.dict.yaml` has only `text` and `weight`; its codes
    /// come from the single-character table (`8105.dict.yaml`). This mirrors
    /// librime's encoder: the highest-weight reading is used for each char.
    pub fn finalize(&mut self) {
        if self.pending.is_empty() {
            return;
        }

        let mut table = CharPinyinTable::new();
        table.build_from_entries(&self.entries);

        let pending = std::mem::take(&mut self.pending);
        for PendingEntry { text, weight } in pending {
            match table.code_for_text(&text) {
                Some(code) if !code.is_empty() => self.add_entry(text, code, weight),
                _ => self.skipped += 1,
            }
        }
    }

    /// Number of entries still waiting for automatic pinyin.
    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }

    /// Collect a specific dict by name from a base path.
    /// Handles both "name" and "name.dict.yaml".
    pub fn collect_named_dict(
        &mut self,
        name: &str,
        dict_dir: &Path,
    ) -> Result<(), CollectionError> {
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
        self.pending.extend(other.pending);
        self.seen.extend(other.seen);
        self.visited.extend(other.visited);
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
    /// record its pinyin reading. Higher-weight readings are tried first.
    pub fn build_from_entries(&mut self, entries: &[RawDictEntry]) {
        let mut singles: Vec<&RawDictEntry> = entries
            .iter()
            .filter(|entry| entry.text.chars().count() == 1 && !entry.raw_code.is_empty())
            .collect();
        singles.sort_by(|a, b| {
            b.weight
                .partial_cmp(&a.weight)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        for entry in singles {
            self.add_entry(entry);
        }
    }

    /// Record the readings of one single-character entry.
    pub fn add_entry(&mut self, entry: &RawDictEntry) {
        if entry.text.chars().count() != 1 || entry.raw_code.is_empty() {
            return;
        }
        let ch = entry.text.chars().next().unwrap();
        let readings = self.readings.entry(ch).or_default();
        for syl in entry.raw_code.iter() {
            if !syl.is_empty() && !readings.iter().any(|existing| existing == syl) {
                readings.push(syl.to_string());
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
            eprintln!(
                "Skipping test — rime-ice dicts not found at {:?}",
                dict_root
            );
            return;
        }

        let mut collector = EntryCollector::new();
        let base_path = dict_root.join("base.dict.yaml");
        assert!(
            base_path.exists(),
            "base.dict.yaml should exist at {:?}",
            base_path
        );

        collector.collect_file(&base_path, &dict_root).unwrap();

        // Should have collected many entries
        assert!(!collector.entries.is_empty(), "should have entries");
        assert!(!collector.syllabary.is_empty(), "should have syllables");

        // Verify some common pinyin syllables exist
        assert!(
            collector.syllabary.contains("ni"),
            "ni should be in syllabary"
        );
        assert!(
            collector.syllabary.contains("hao"),
            "hao should be in syllabary"
        );
        assert!(
            collector.syllabary.contains("de"),
            "de should be in syllabary"
        );
    }

    fn write_dict(dir: &std::path::Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&path, body).unwrap();
        path
    }

    #[test]
    fn test_code_less_entries_are_encoded_from_char_table() {
        let dir =
            std::env::temp_dir().join(format!("mojia-collector-nocode-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        write_dict(
            &dir,
            "cn_dicts/8105.dict.yaml",
            "---\nname: 8105\nsort: by_weight\n...\n你\tni\t100\n好\thao\t90\n",
        );
        write_dict(
            &dir,
            "cn_dicts/tencent.dict.yaml",
            "---\nname: tencent\ncolumns:\n  - text\n  - weight\n...\n你好\t50\n你们\t40\n",
        );
        let agg = write_dict(
            &dir,
            "rime_ice.dict.yaml",
            "---\nname: rime_ice\nimport_tables:\n  - cn_dicts/8105\n  - cn_dicts/tencent\n...\nA\tA\t10\n",
        );

        let mut collector = EntryCollector::new();
        collector.collect_file(&agg, &dir).unwrap();
        assert_eq!(collector.pending_count(), 2);
        collector.finalize();

        let nihao = collector
            .entries
            .iter()
            .find(|entry| entry.text == "你好")
            .expect("你好 should be encoded");
        assert_eq!(nihao.raw_code.to_string(), "ni hao");
        assert!(collector.entries.iter().any(|entry| entry.text == "A"));
        assert!(collector.syllabary.contains("ni"));
        assert!(collector.syllabary.contains("hao"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_earlier_dictionary_wins_on_duplicate() {
        let dir = std::env::temp_dir().join(format!("mojia-collector-dupe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        write_dict(
            &dir,
            "cn_dicts/first.dict.yaml",
            "---\nname: first\n...\n你好\tni hao\t100\n",
        );
        write_dict(
            &dir,
            "cn_dicts/second.dict.yaml",
            "---\nname: second\n...\n你好\tni hao\t50\n",
        );
        let agg = write_dict(
            &dir,
            "rime_ice.dict.yaml",
            "---\nname: rime_ice\nimport_tables:\n  - cn_dicts/first\n  - cn_dicts/second\n...\n",
        );

        let mut collector = EntryCollector::new();
        collector.collect_file(&agg, &dir).unwrap();
        collector.finalize();

        let matches: Vec<_> = collector
            .entries
            .iter()
            .filter(|entry| entry.text == "你好")
            .collect();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].weight, 100.0);

        let _ = std::fs::remove_dir_all(&dir);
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
        collector
            .collect_file(&rime_ice_path, &rime_ice_dir)
            .unwrap();

        // Should have collected entries from imported tables too
        assert!(!collector.entries.is_empty());
        assert!(!collector.syllabary.is_empty());
        eprintln!(
            "Collected {} entries, {} syllables, {} skipped",
            collector.entries.len(),
            collector.syllabary.len(),
            collector.skipped
        );
    }
}
