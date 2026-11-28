//! DictLoader: runtime loading and query interface for compiled
//! dictionary files (.prism.bin + .table.bin).
//!
//! Mirrors librime's `Dictionary` which combines a Prism and one or more
//! Tables to provide lookup services. The Dictionary is the primary
//! runtime query interface used by translators.

use std::path::Path;
use std::sync::Arc;

use crate::dict_compiler::{load_compiled_dict, CompileError, CompiledDict};
use crate::dict_entry::{DictEntry, DictEntryList};
use crate::prism::Prism;
use crate::syllable_graph::SyllableGraph;
use crate::syllable_id::{Code, SyllableId};
use crate::table::{Table, TableAccessor};
use crate::vocabulary::{DictChunk, DictEntryCollector, DictEntryIterator};

/// The Dictionary combines a Prism and one or more Tables to provide
/// full query services. Mirrors librime's `Dictionary`.
#[derive(Debug, Clone)]
pub struct Dictionary {
    prism: Prism,
    tables: Vec<Table>,
    /// Name of this dictionary (from the source .dict.yaml name field).
    name: String,
}

/// Work budget of one candidate lookup, per graph vertex.
///
/// These are not user-facing knobs: they bound how many dictionary entries a
/// single keystroke may materialise. The values were chosen by benchmarking
/// against rime-ice (librime 1.10): `2 / 8` produced 8 candidates where rime
/// shows 28 (`ni`) and 34 where rime shows 57 (`shurufa`); `4 / 64` reproduces
/// rime's candidate counts while staying under ~0.6 ms per keystroke for short
/// input and ~3 ms for twenty-syllable stress input (see
/// `crates/yunshu-engine/tests/deployed.rs`).
///
/// The sentence builder deliberately uses stricter limits, see
/// [`Dictionary::lookup_with_limits`].
pub const DEFAULT_MAX_ACCESSORS_PER_END: usize = 4;
pub const DEFAULT_MAX_ENTRIES_PER_CHUNK: usize = 64;

impl Dictionary {
    /// Create a new dictionary from a prism and one table.
    pub fn new(prism: Prism, table: Table) -> Self {
        Dictionary {
            prism,
            tables: vec![table],
            name: String::new(),
        }
    }

    /// Create an empty dictionary (for session creation without a specific dict).
    pub fn empty() -> Self {
        Dictionary {
            prism: Prism::new(),
            tables: Vec::new(),
            name: String::new(),
        }
    }

    /// Create a dictionary with multiple tables (for merged dicts).
    pub fn with_tables(prism: Prism, tables: Vec<Table>) -> Self {
        Dictionary {
            prism,
            tables,
            name: String::new(),
        }
    }

    /// Set the dictionary name.
    pub fn named(mut self, name: &str) -> Self {
        self.name = name.to_string();
        self
    }

    /// Load a dictionary from compiled binary files.
    pub fn load(prism_path: &Path, table_path: &Path) -> Result<Self, CompileError> {
        let compiled = load_compiled_dict(prism_path, table_path)?;
        Ok(Dictionary {
            prism: compiled.prism,
            tables: vec![compiled.table],
            name: String::new(),
        })
    }

    /// Build a dictionary from a compiled dict (in-memory).
    pub fn from_compiled(compiled: &CompiledDict) -> Self {
        Dictionary {
            prism: compiled.prism.clone(),
            tables: vec![compiled.table.clone()],
            name: String::new(),
        }
    }

    /// Access the underlying prism.
    pub fn prism(&self) -> &Prism {
        &self.prism
    }

    /// Access the tables.
    pub fn tables(&self) -> &[Table] {
        &self.tables
    }

    /// Number of tables.
    pub fn num_tables(&self) -> usize {
        self.tables.len()
    }

    /// Look up candidates using a syllable graph, starting from `start_pos`.
    ///
    /// Mirrors librime's `Dictionary::Lookup()` which returns a
    /// DictEntryCollector (BTreeMap<end_pos, DictEntryIterator>).
    ///
    /// Each entry in the result maps an end position to an iterator of
    /// candidate DictEntry items that span from start_pos to end_pos.
    pub fn lookup(&self, graph: &SyllableGraph, start_pos: usize) -> DictEntryCollector {
        self.lookup_with_limits(
            graph,
            start_pos,
            DEFAULT_MAX_ACCESSORS_PER_END,
            DEFAULT_MAX_ENTRIES_PER_CHUNK,
        )
    }

    /// Look up with explicit work limits. Sentence building uses stricter
    /// limits because it queries every graph vertex on every keystroke.
    pub fn lookup_with_limits(
        &self,
        graph: &SyllableGraph,
        start_pos: usize,
        max_accessors_per_end: usize,
        max_entries_per_chunk: usize,
    ) -> DictEntryCollector {
        let mut collector = DictEntryCollector::new();
        let max_chunks = (max_accessors_per_end * 16).max(1);
        let mut chunks = 0usize;

        'tables: for table in &self.tables {
            let table_results = table.query(graph, start_pos);

            for (&end_pos, accessors) in &table_results {
                // Long inputs can produce dozens of code paths ending at the
                // same position. The candidate window and poet only need the
                // highest-weight few; materialising all of them dominates
                // keystroke latency.
                let mut chosen: Vec<&TableAccessor> = accessors.iter().collect();
                chosen.sort_by(|a, b| {
                    let wa = a.entry().map(|entry| entry.weight).unwrap_or(0.0);
                    let wb = b.entry().map(|entry| entry.weight).unwrap_or(0.0);
                    wb.partial_cmp(&wa).unwrap_or(std::cmp::Ordering::Equal)
                });
                for accessor in chosen.into_iter().take(max_accessors_per_end) {
                    if chunks >= max_chunks {
                        break 'tables;
                    }
                    let Some(chunk) =
                        Self::accessor_to_chunk(accessor, table, max_entries_per_chunk)
                    else {
                        continue;
                    };
                    let it = collector.entry(end_pos).or_insert_with(DictEntryIterator::new);
                    it.add_chunk(chunk);
                    chunks += 1;
                }
            }
        }

        collector
    }

    /// Convert a TableAccessor to a DictChunk for the DictEntryIterator.
    ///
    /// Only entries whose code is exactly the accessor's code belong to
    /// `end_pos`. Phrases longer than the three indexed syllables are tail
    /// entries; they are emitted by `Table::query` only after their extra code
    /// was matched against the syllable graph, so including them here would
    /// attach a phrase such as 输入法匠 (shu ru fa jiang) to the span of
    /// "shu ru fa" and let the sentence composer build text the user never
    /// typed.
    fn accessor_to_chunk(
        accessor: &TableAccessor,
        table: &Table,
        max_entries: usize,
    ) -> Option<DictChunk> {
        let mut entries = DictEntryList::new();

        // Build the code for these entries
        let code = accessor.index_code.clone();

        // Iterate through the accessor's entries. The candidate window only
        // needs the highest-weight homophones; materialising thousands of
        // entries for long input made every keystroke O(dictionary matches).
        let mut acc = accessor.clone();
        // A trunk accessor also carries its attached tail (phrases longer than
        // the indexed code); those belong to a later span and are emitted by
        // `Table::query` separately, once their extra code was matched. A
        // pure tail accessor (`entry_count() == 0`) exists only for such a
        // matched phrase, so its tail entries are the ones to emit.
        let available = if accessor.entry_count() > 0 {
            accessor.entry_count()
        } else {
            accessor.remaining()
        };
        let limit = available.min(max_entries.max(1));
        let mut loaded = 0;
        while loaded < limit {
            let Some(entry) = acc.entry() else {
                break;
            };
            let text = table
                .get_entry_text(entry.text_id)
                .unwrap_or("")
                .to_string();

            entries.push(Arc::new(DictEntry {
                text,
                comment: String::new(),
                preedit: String::new(),
                code: code.clone(),
                custom_code: String::new(),
                weight: entry.weight as f64,
                quality_len: accessor.credibility(),
                commit_count: 0,
                remaining_code_length: 0,
                matching_code_size: 0,
            }));
            loaded += 1;

            if !acc.next() {
                break;
            }
        }

        if entries.is_empty() {
            return None;
        }

        Some(DictChunk {
            entries,
            cursor: 0,
            matching_code_size: code.len(),
            credibility: accessor.credibility(),
            quality_len: accessor.credibility(),
            remaining_code: String::new(),
        })
    }

    /// Simple word lookup: get candidates for a single pinyin string.
    ///
    /// This is a convenience method that:
    /// 1. Splits the input into space-separated syllables if it contains spaces
    /// 2. Looks up each syllable via the prism
    /// 3. Queries the table for the resulting code
    pub fn lookup_words(&self, pinyin: &str) -> Vec<Arc<DictEntry>> {
        // Handle space-separated pinyin
        let parts: Vec<&str> = pinyin.split_whitespace().collect();
        let mut code = Code::new();

        for part in parts {
            match self.prism.get_syllable_id(part) {
                Some(id) => code.push(id),
                None => return Vec::new(),
            }
        }

        if code.is_empty() {
            return Vec::new();
        }

        let mut results = Vec::new();

        for table in &self.tables {
            let accessor = if code.len() == 1 {
                table.query_words(code.to_vec()[0])
            } else {
                table.query_phrases(&code)
            };

            let mut acc = accessor;
            loop {
                match acc.entry() {
                    Some(entry) => {
                        let text = table.get_entry_text(entry.text_id)
                            .unwrap_or("")
                            .to_string();
                        let dict_entry = Arc::new(DictEntry::new(
                            &text,
                            code.clone(),
                            entry.weight as f64,
                        ));
                        results.push(dict_entry);
                    }
                    None => break,
                }
                if !acc.next() {
                    break;
                }
            }
        }

        results
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use crate::prism::Prism;
    use crate::table::Table;
    use crate::syllabifier::Syllabifier;

    #[test]
    fn test_dictionary_lookup() {
        // Build a small prism + table
        let mut syllabary = BTreeSet::new();
        syllabary.insert("ni".to_string());
        syllabary.insert("hao".to_string());

        let prism = Prism::build(&syllabary, None);

        // Build a manual vocabulary
        let mut vocab: std::collections::BTreeMap<Code, crate::dict_entry::ShortDictEntryList> =
            std::collections::BTreeMap::new();
        let ni_id = prism.get_syllable_id("ni").unwrap();
        let hao_id = prism.get_syllable_id("hao").unwrap();

        let syl_vec: Vec<String> = syllabary.into_iter().collect();
        let mut entries = crate::dict_entry::ShortDictEntryList::new();
        entries.push(Arc::new(crate::dict_entry::ShortDictEntry::new(
            "你好", Code::from_slice(&[ni_id, hao_id]), 500.0,
        )));
        vocab.insert(Code::from_slice(&[ni_id, hao_id]), entries);

        let table = Table::build(&syl_vec, &vocab);
        let dict = Dictionary::new(prism, table);

        // Test lookup
        let results = dict.lookup_words("ni hao");
        assert!(!results.is_empty(), "should find 你好");
        assert_eq!(results[0].text, "你好");
    }

    #[test]
    fn test_dictionary_with_syllabifier() {
        let mut syllabary = BTreeSet::new();
        syllabary.insert("ni".to_string());
        syllabary.insert("hao".to_string());

        let _ni_id = *syllabary.iter().position(|s| s == "ni").map(|i| i as i32).as_ref().unwrap_or(&0);
        let _hao_id = *syllabary.iter().position(|s| s == "hao").map(|i| i as i32).as_ref().unwrap_or(&1);

        // Use actual IDs from Prism::build
        let prism = Prism::build(&syllabary, None);
        let actual_ni = prism.get_syllable_id("ni").unwrap();
        let actual_hao = prism.get_syllable_id("hao").unwrap();

        let syl_vec = vec!["ni".to_string(), "hao".to_string()];
        let mut vocab: std::collections::BTreeMap<Code, crate::dict_entry::ShortDictEntryList> =
            std::collections::BTreeMap::new();
        let mut entries = crate::dict_entry::ShortDictEntryList::new();
        entries.push(Arc::new(crate::dict_entry::ShortDictEntry::new(
            "你好", Code::from_slice(&[actual_ni, actual_hao]), 500.0,
        )));
        vocab.insert(Code::from_slice(&[actual_ni, actual_hao]), entries);

        // Add single-syllable entries
        let mut ni_entries = crate::dict_entry::ShortDictEntryList::new();
        ni_entries.push(Arc::new(crate::dict_entry::ShortDictEntry::new(
            "你", Code::from_slice(&[actual_ni]), 1000.0,
        )));
        vocab.insert(Code::from_slice(&[actual_ni]), ni_entries);

        let table = Table::build(&syl_vec, &vocab);
        let dict = Dictionary::new(prism.clone(), table);

        let syllabifier = Syllabifier::new();
        let graph = syllabifier.build_syllable_graph("nihao", &prism);

        let collector = dict.lookup(&graph, 0);
        assert!(!collector.is_empty(), "should have lookup results");

        // Try word lookup
        let results = dict.lookup_words("ni");
        assert!(!results.is_empty());
        assert_eq!(results[0].text, "你");
    }
}
