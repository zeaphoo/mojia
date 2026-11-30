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
/// `crates/mojia-ime-ibus/tests/deployed.rs`).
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
                    let it = collector
                        .entry(end_pos)
                        .or_insert_with(DictEntryIterator::new);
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
        let parts: Vec<&str> = pinyin.split_whitespace().collect();
        self.lookup_parts(&parts, 0)
    }

    /// Word lookup that also completes the last syllable.
    ///
    /// A table dictionary whose codes are whole words (`melt_eng`) is expected
    /// to answer `melt` with `melts`, `melted`, `melting` as well, which is why
    /// rime's `table_translator` has `enable_completion` on by default. The
    /// expansions come from the dictionary's own prism; entries found that way
    /// carry a non-zero `remaining_code_length` so the translator can mark them
    /// as completions.
    pub fn lookup_words_with_completion(&self, pinyin: &str) -> Vec<Arc<DictEntry>> {
        let parts: Vec<&str> = pinyin.split_whitespace().collect();
        let mut results = self.lookup_parts(&parts, 0);
        if parts.is_empty() {
            return results;
        }

        let (prefix, head) = parts.split_last().unwrap();
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        for syllable in self.prism.trie().keys_with_prefix(prefix) {
            if syllable == *prefix {
                continue;
            }
            let mut expanded: Vec<&str> = head.to_vec();
            expanded.push(&syllable);
            let filled = syllable.chars().count() as i32 - prefix.chars().count() as i32;
            for entry in self.lookup_parts(&expanded, filled) {
                if seen.insert(entry.text.clone()) {
                    results.push(entry);
                }
            }
        }
        results
    }

    /// Look up one explicit code, splitting it into syllable names.
    fn lookup_parts(&self, parts: &[&str], remaining_code_length: i32) -> Vec<Arc<DictEntry>> {
        if parts.is_empty() {
            return Vec::new();
        }

        let mut code = Code::new();
        for part in parts {
            match self.prism.get_syllable_id(part) {
                Some(id) => code.push(id),
                None => return Vec::new(),
            }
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
                        let text = table
                            .get_entry_text(entry.text_id)
                            .unwrap_or("")
                            .to_string();
                        let mut dict_entry =
                            DictEntry::new(&text, code.clone(), entry.weight as f64);
                        dict_entry.remaining_code_length = remaining_code_length;
                        results.push(Arc::new(dict_entry));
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

/// A set of named, already-compiled dictionaries.
///
/// rime binds every translator instance to its own dictionary: the pinyin
/// `script_translator` reads `rime_ice`, `table_translator@melt_eng` reads the
/// English word list, `table_translator@custom_phrase` reads the phrase table.
/// They cannot share a prism - their codes are not drawn from the same
/// alphabet - so they are loaded separately and merged at the menu level, where
/// each candidate carries the quality of the translator that produced it.
#[derive(Debug, Clone, Default)]
pub struct DictionarySet {
    entries: Vec<(String, Arc<Dictionary>)>,
    primary: Option<usize>,
}

impl DictionarySet {
    pub fn new() -> Self {
        Self::default()
    }

    /// A set holding one unnamed dictionary (tests, single-dictionary setups).
    pub fn single(dictionary: Arc<Dictionary>) -> Self {
        let mut set = Self::new();
        set.insert("", dictionary);
        set
    }

    /// Insert (or replace) a dictionary. The first one inserted is the
    /// primary, i.e. the one translators without a binding fall back to.
    pub fn insert(&mut self, name: impl Into<String>, dictionary: Arc<Dictionary>) {
        let name = name.into();
        if let Some((_, existing)) = self
            .entries
            .iter_mut()
            .find(|(existing, _)| *existing == name)
        {
            *existing = dictionary;
            return;
        }
        if self.primary.is_none() {
            self.primary = Some(self.entries.len());
        }
        self.entries.push((name, dictionary));
    }

    /// Choose which dictionary is the primary one.
    pub fn set_primary(&mut self, name: &str) -> bool {
        match self
            .entries
            .iter()
            .position(|(existing, _)| existing == name)
        {
            Some(index) => {
                self.primary = Some(index);
                true
            }
            None => false,
        }
    }

    pub fn get(&self, name: &str) -> Option<Arc<Dictionary>> {
        self.entries
            .iter()
            .find(|(existing, _)| existing == name)
            .map(|(_, dictionary)| Arc::clone(dictionary))
    }

    pub fn primary(&self) -> Option<Arc<Dictionary>> {
        self.primary
            .and_then(|index| self.entries.get(index))
            .map(|(_, dictionary)| Arc::clone(dictionary))
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|(name, _)| name.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prism::Prism;
    use crate::syllabifier::Syllabifier;
    use crate::table::Table;
    use std::collections::BTreeSet;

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
            "你好",
            Code::from_slice(&[ni_id, hao_id]),
            500.0,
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

        let _ni_id = *syllabary
            .iter()
            .position(|s| s == "ni")
            .map(|i| i as i32)
            .as_ref()
            .unwrap_or(&0);
        let _hao_id = *syllabary
            .iter()
            .position(|s| s == "hao")
            .map(|i| i as i32)
            .as_ref()
            .unwrap_or(&1);

        // Use actual IDs from Prism::build
        let prism = Prism::build(&syllabary, None);
        let actual_ni = prism.get_syllable_id("ni").unwrap();
        let actual_hao = prism.get_syllable_id("hao").unwrap();

        let syl_vec = vec!["ni".to_string(), "hao".to_string()];
        let mut vocab: std::collections::BTreeMap<Code, crate::dict_entry::ShortDictEntryList> =
            std::collections::BTreeMap::new();
        let mut entries = crate::dict_entry::ShortDictEntryList::new();
        entries.push(Arc::new(crate::dict_entry::ShortDictEntry::new(
            "你好",
            Code::from_slice(&[actual_ni, actual_hao]),
            500.0,
        )));
        vocab.insert(Code::from_slice(&[actual_ni, actual_hao]), entries);

        // Add single-syllable entries
        let mut ni_entries = crate::dict_entry::ShortDictEntryList::new();
        ni_entries.push(Arc::new(crate::dict_entry::ShortDictEntry::new(
            "你",
            Code::from_slice(&[actual_ni]),
            1000.0,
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

    /// A dictionary whose "syllables" are whole English words, like rime-ice's
    /// `melt_eng`.
    fn make_word_dictionary(words: &[(&str, f64)]) -> Dictionary {
        let syllabary: BTreeSet<String> = words.iter().map(|(word, _)| word.to_string()).collect();
        let prism = Prism::build(&syllabary, None);
        let syl_vec: Vec<String> = syllabary.into_iter().collect();

        let mut vocab: std::collections::BTreeMap<Code, crate::dict_entry::ShortDictEntryList> =
            std::collections::BTreeMap::new();
        for (word, weight) in words {
            let id = prism.get_syllable_id(word).unwrap();
            let code = Code::from_slice(&[id]);
            vocab.entry(code.clone()).or_default().push(Arc::new(
                crate::dict_entry::ShortDictEntry::new(word, code, *weight),
            ));
        }

        let table = Table::build(&syl_vec, &vocab);
        Dictionary::new(prism, table)
    }

    #[test]
    fn completion_expands_the_last_syllable() {
        let dict = make_word_dictionary(&[
            ("melt", 100.0),
            ("melts", 90.0),
            ("melted", 80.0),
            ("melon", 70.0),
        ]);

        // Exact lookups only, no completion.
        let exact = dict.lookup_words("melt");
        assert_eq!(exact.len(), 1);
        assert_eq!(exact[0].text, "melt");
        assert_eq!(exact[0].remaining_code_length, 0);

        // With completion the other words starting with "melt" follow, marked
        // as completions so the translator can rank them lower.
        let completed = dict.lookup_words_with_completion("melt");
        let texts: Vec<&str> = completed.iter().map(|entry| entry.text.as_str()).collect();
        assert!(texts.contains(&"melt"));
        assert!(texts.contains(&"melts"));
        assert!(texts.contains(&"melted"));
        assert!(!texts.contains(&"melon"));

        let expanded = completed
            .iter()
            .find(|entry| entry.text == "melts")
            .unwrap();
        assert_eq!(expanded.remaining_code_length, 1);
    }

    #[test]
    fn dictionary_set_answers_by_name() {
        let pinyin = make_word_dictionary(&[("ni", 100.0)]);
        let english = make_word_dictionary(&[("hello", 100.0)]);

        let mut set = DictionarySet::new();
        assert!(set.is_empty());
        assert!(set.primary().is_none());

        set.insert("rime_ice", Arc::new(pinyin));
        set.insert("melt_eng", Arc::new(english));
        assert_eq!(set.len(), 2);
        assert_eq!(
            set.names().collect::<Vec<_>>(),
            vec!["rime_ice", "melt_eng"]
        );

        // The first insert is the primary, and it can be moved explicitly.
        assert!(set.get("melt_eng").is_some());
        assert!(set.get("missing").is_none());
        assert!(set.primary().is_some());
        assert!(set.set_primary("missing") == false);
        assert!(set.set_primary("melt_eng"));
        assert!(set
            .primary()
            .unwrap()
            .lookup_words("hello")
            .iter()
            .any(|entry| entry.text == "hello"));
    }
}
