//! UserDictionary: user-specific dictionary with learning.
//!
//! Mirrors librime's `rime/dict/user_dictionary.h` and `rime/dict/user_dictionary.cc`.
//!
//! Provides:
//! - Learning from user input (commit/update entries with tick-based aging)
//! - SyllableGraph-based DFS lookup for phrase segmentation
//! - UserDictEntryIterator with filtering, sorting, and pagination
//! - UserDictEntryCollector (per-position result sets)
//! - Transaction support (new/commit/revert)
//! - Integration with Table and Prism for syllable-to-text conversion

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use crate::dict_entry::DictEntry;
use crate::syllable_graph::{EdgeProperties, SpellingType};
use crate::syllable_id::SyllableId;

use super::db::{Db, Sink, Source};
use super::user_db::{UserDb, UserDbValue};

// ── Types ──────────────────────────────────────────────────────────────────

/// A user dictionary entry stored in memory.
#[derive(Debug, Clone)]
pub struct UserDictEntry {
    pub text: String,
    pub code: String,
    pub weight: f64,
    pub tick: u32,
    pub commit_count: i32,
}

pub type UserDictEntryList = Vec<UserDictEntry>;

/// Tick count for time-based decay.
pub type TickCount = u32;

// ── Weight formulas ────────────────────────────────────────────────────────

/// Weight decay factor per tick (librime uses ~0.99 per tick interval).
const DECAY_FACTOR: f64 = 0.99;
/// Weight gain per commit.
const COMMIT_WEIGHT: f64 = 1.0;
/// Initial weight for a new phrase.
const INITIAL_WEIGHT: f64 = 0.0;

/// Time-based decay formula.
/// Decays the old weight based on how many ticks have passed.
fn formula_d(old_weight: f64, old_tick: TickCount, current_tick: TickCount) -> f64 {
    let elapsed = current_tick.saturating_sub(old_tick) as f64;
    old_weight * DECAY_FACTOR.powf(elapsed)
}

/// Frequency-based weight formula.
/// Converts commit count to a weight contribution.
fn formula_p(commit_count: i32) -> f64 {
    if commit_count <= 0 {
        return 0.0;
    }
    COMMIT_WEIGHT * commit_count as f64
}

// ── UserDictEntryIterator ──────────────────────────────────────────────────

/// Iterator over user dictionary entries with filtering and sorting.
///
/// Mirrors librime's `UserDictEntryIterator`.
pub struct UserDictEntryIterator {
    /// Cached entries sorted by weight (descending).
    cache: Vec<Arc<DictEntry>>,
    /// Current position in the cache.
    index: usize,
    /// Optional filter predicate applied during iteration.
    filter: Option<Arc<dyn Fn(&DictEntry) -> bool + Send + Sync>>,
}

impl UserDictEntryIterator {
    pub fn new() -> Self {
        UserDictEntryIterator {
            cache: Vec::new(),
            index: 0,
            filter: None,
        }
    }

    /// Add a single entry to the cache.
    pub fn add(&mut self, entry: Arc<DictEntry>) {
        self.cache.push(entry);
    }

    /// Set all entries at once, replacing existing cache.
    pub fn set_entries(&mut self, entries: Vec<Arc<DictEntry>>) {
        self.cache = entries;
        self.index = 0;
    }

    /// Sort a range of entries by weight (descending).
    pub fn sort_range(&mut self, start: usize, count: usize) {
        let end = (start + count).min(self.cache.len());
        self.cache[start..end].sort_by(|a, b| {
            b.weight
                .partial_cmp(&a.weight)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    }

    /// Sort all entries by weight (descending).
    pub fn sort(&mut self) {
        self.cache.sort_by(|a, b| {
            b.weight
                .partial_cmp(&a.weight)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    }

    /// Set a filter predicate.
    pub fn add_filter(&mut self, filter: Arc<dyn Fn(&DictEntry) -> bool + Send + Sync>) {
        self.filter = Some(filter);
    }

    /// Peek at the current entry without advancing.
    pub fn peek(&self) -> Option<Arc<DictEntry>> {
        self.find_next().cloned()
    }

    /// Advance to the next entry, returning true if available.
    pub fn next(&mut self) -> bool {
        if let Some(entry) = self.find_next().cloned() {
            // Cache the peeked result
            self.cache[self.index] = entry;
            self.index += 1;
            true
        } else {
            false
        }
    }

    /// Whether the iterator is exhausted.
    pub fn exhausted(&self) -> bool {
        self.find_next().is_none()
    }

    /// Number of entries in the cache.
    pub fn cache_size(&self) -> usize {
        self.cache.len()
    }

    /// Find the next entry that passes the filter, starting from current index.
    fn find_next(&self) -> Option<&Arc<DictEntry>> {
        let mut idx = self.index;
        while idx < self.cache.len() {
            let entry = &self.cache[idx];
            if let Some(ref filter) = self.filter {
                if filter(entry) {
                    return Some(entry);
                }
            } else {
                return Some(entry);
            }
            idx += 1;
        }
        None
    }
}

impl Default for UserDictEntryIterator {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for UserDictEntryIterator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UserDictEntryIterator")
            .field("cache_size", &self.cache.len())
            .field("index", &self.index)
            .finish()
    }
}

impl Clone for UserDictEntryIterator {
    fn clone(&self) -> Self {
        UserDictEntryIterator {
            cache: self.cache.clone(),
            index: self.index,
            filter: None, // can't clone closures
        }
    }
}

// ── DfsState ───────────────────────────────────────────────────────────────

/// Budget for one user-dictionary traversal.
///
/// The syllable graph of an unsegmented pinyin string has exponentially many
/// paths ("jintiantianqih" alone yields thousands). librime never enumerates
/// them: its `DfsLookup()` prunes with a sorted DB cursor (`IsPrefixMatch`) and
/// has a depth limit. We do the same with a prefix index plus a hard budget so
/// one lookup can never stall the key path.
const MAX_DFS_NODES: usize = 1024;
/// Longest phrase (in syllables) we bother matching.
const MAX_CODE_SYLLABLES: usize = 16;

/// State for DFS traversal of the syllable graph.
#[derive(Debug, Clone)]
struct DfsState {
    /// The accumulated syllable IDs for the current path.
    code: Vec<SyllableId>,
    /// The accumulated input text positions.
    positions: Vec<usize>,
    /// Whether the current path contains completions (undefined syllables).
    has_completion: bool,
    /// Graph nodes visited so far (bounded by `MAX_DFS_NODES`).
    nodes: usize,
}

impl DfsState {
    fn new() -> Self {
        DfsState {
            code: Vec::new(),
            positions: Vec::new(),
            has_completion: false,
            nodes: 0,
        }
    }
}

// ── UserDictionary ─────────────────────────────────────────────────────────

/// User dictionary for learning from user input.
///
/// Uses a UserDb backend for persistence. Supports lookup via syllable graph
/// (for normal translation) and string prefix (for completion).
#[derive(Debug)]
pub struct UserDictionary {
    name: String,
    db: UserDb,
    /// In-memory entry cache keyed by "code\ttext".
    entries: HashMap<String, UserDictEntry>,
    /// Sorted code → keys ("code\ttext") index.
    ///
    /// Used to prune the syllable-graph traversal: a branch is only followed
    /// while some learned phrase still has the accumulated code as a prefix.
    by_code: BTreeMap<String, Vec<String>>,
    /// Syllable-to-text mapping (from attached table).
    syllabary: HashMap<String, SyllableId>,
    /// Reverse: syllable_id → text.
    rev_syllabary: HashMap<SyllableId, String>,
    tick: TickCount,
    transaction_pending: Vec<(String, UserDictEntry)>,
    in_transaction: bool,
    /// In-memory state differs from what is on disk.
    dirty: bool,
}

impl UserDictionary {
    pub fn new(name: &str, db: UserDb) -> Self {
        UserDictionary {
            name: name.to_string(),
            db,
            entries: HashMap::new(),
            by_code: BTreeMap::new(),
            syllabary: HashMap::new(),
            rev_syllabary: HashMap::new(),
            tick: 0,
            transaction_pending: Vec::new(),
            in_transaction: false,
            dirty: false,
        }
    }

    /// Create an in-memory only user dictionary (no persistence).
    pub fn in_memory() -> Self {
        Self::new("memory", UserDb::new_in_memory())
    }

    /// Get the dictionary name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Get the current tick counter.
    pub fn tick(&self) -> TickCount {
        self.tick
    }

    /// Whether the dictionary has been loaded.
    pub fn loaded(&self) -> bool {
        self.tick > 0 || !self.entries.is_empty()
    }

    /// Whether the dictionary is read-only.
    pub fn readonly(&self) -> bool {
        false
    }

    /// Whether there are in-memory changes that have not reached the disk.
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Persist pending changes, if any.
    ///
    /// Rewriting the whole user database is far too slow for the key path, so
    /// callers run this on a background thread (see `mojia-ime-ibus`'s flusher).
    pub fn flush_if_dirty(&mut self) -> bool {
        if !self.dirty {
            return true;
        }
        let ok = self.db.flush();
        if ok {
            self.dirty = false;
        }
        ok
    }

    // ── Load / Persist ──────────────────────────────────────────────────

    /// Load entries from the user database.
    pub fn load(&mut self) -> bool {
        if !self.db.open() {
            return false;
        }
        self.fetch_tick_count();
        self.entries.clear();
        for (key, value) in self.db.iter_pairs() {
            if key == "__tick__" {
                continue;
            }
            let Some((code, text)) = key.split_once('\t') else {
                continue;
            };
            let mut parts = value.split('\t');
            let weight = parts
                .next()
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(0.0);
            let tick = parts
                .next()
                .and_then(|v| v.parse::<TickCount>().ok())
                .unwrap_or(0);
            let commit_count = parts
                .next()
                .and_then(|v| v.parse::<i32>().ok())
                .unwrap_or(0);
            self.entries.insert(
                key.clone(),
                UserDictEntry {
                    text: text.to_string(),
                    code: code.to_string(),
                    weight,
                    tick,
                    commit_count,
                },
            );
        }
        self.rebuild_code_index();
        self.dirty = false;
        true
    }

    /// Rebuild `by_code` from `entries`.
    fn rebuild_code_index(&mut self) {
        self.by_code.clear();
        for (key, entry) in &self.entries {
            self.by_code
                .entry(entry.code.clone())
                .or_default()
                .push(key.clone());
        }
    }

    /// Whether any learned phrase has `prefix` as a code prefix.
    ///
    /// This is the pruning predicate of the DFS: without it the traversal
    /// enumerates every possible segmentation of the input.
    fn has_code_prefix(&self, prefix: &str) -> bool {
        use std::ops::Bound;
        self.by_code
            .range::<str, _>((Bound::Included(prefix), Bound::Unbounded))
            .next()
            .is_some_and(|(code, keys)| code.starts_with(prefix) && !keys.is_empty())
    }

    /// Register a syllable from the system dictionary so user entries can be
    /// matched against the syllable graph.
    pub fn add_syllable(&mut self, syllable: &str, id: SyllableId) {
        self.syllabary.insert(syllable.to_string(), id);
        self.rev_syllabary.insert(id, syllable.to_string());
    }

    /// Fetch the tick count from the database.
    fn fetch_tick_count(&mut self) -> bool {
        if let Some(val) = self.db.get("__tick__") {
            if let Ok(t) = val.parse::<TickCount>() {
                self.tick = t;
                return true;
            }
        }
        self.tick = 0;
        true
    }

    /// Update the tick count in the database.
    pub fn update_tick_count(&mut self, increment: TickCount) -> bool {
        self.tick += increment;
        self.db.put("__tick__", &self.tick.to_string());
        self.dirty = true;
        true
    }

    // ── Lookup ──────────────────────────────────────────────────────────

    /// Simple exact-match lookup by code string.
    pub fn lookup(&self, code: &str) -> UserDictEntryList {
        let mut results = Vec::new();
        for entry in self.entries.values() {
            if entry.code == code && entry.commit_count > 0 {
                results.push(entry.clone());
            }
        }
        results.sort_by(|a, b| {
            b.weight
                .partial_cmp(&a.weight)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        results
    }

    /// Look up entries by code prefix (for completion).
    pub fn lookup_prefix(&self, code_prefix: &str, limit: usize) -> UserDictEntryList {
        let mut results = Vec::new();
        for entry in self.entries.values() {
            if entry.code.starts_with(code_prefix) && entry.commit_count > 0 {
                results.push(entry.clone());
                if results.len() >= limit {
                    break;
                }
            }
        }
        results.sort_by(|a, b| {
            b.weight
                .partial_cmp(&a.weight)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        results
    }

    /// Look up words by string prefix (for predictive completion).
    ///
    /// Mirrors librime's `LookupWords()`.
    pub fn lookup_words(
        &self,
        result: &mut UserDictEntryIterator,
        input: &str,
        predictive: bool,
        limit: usize,
        resume_key: Option<&mut String>,
    ) -> usize {
        let mut entries = Vec::new();

        for entry in self.entries.values() {
            if entry.commit_count <= 0 {
                continue;
            }
            if predictive {
                if !entry.code.starts_with(input) {
                    continue;
                }
            } else if entry.code != input {
                continue;
            }
            // Build DictEntry from UserDictEntry
            entries.push(Arc::new(DictEntry {
                text: entry.text.clone(),
                comment: String::new(),
                preedit: String::new(),
                code: crate::syllable_id::Code::new(),
                custom_code: String::new(),
                weight: entry.weight,
                quality_len: 0.0,
                commit_count: entry.commit_count,
                remaining_code_length: 0,
                matching_code_size: 0,
            }));
        }

        entries.sort_by(|a, b| {
            b.weight
                .partial_cmp(&a.weight)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        let count = entries.len().min(limit);
        result.set_entries(entries);
        result.sort();

        if let Some(key) = resume_key {
            if count < result.cache_size() {
                let last = &result.cache[count - 1];
                key.push_str(&format!("{}\t{}", last.text, last.weight));
            }
        }

        count
    }

    /// Create a DictEntry from a string key and value from the database.
    ///
    /// Mirrors librime's `CreateDictEntry()`.
    pub fn create_dict_entry(
        key: &str,
        value: &str,
        present_tick: TickCount,
        credibility: f64,
        quality_len: f64,
    ) -> Option<Arc<DictEntry>> {
        // Parse "code\ttext" from key
        let mut parts = key.splitn(2, '\t');
        let code_str = parts.next().unwrap_or("");
        let text = parts.next().unwrap_or("");

        // Parse "weight\ttick\tcommit_count" from value
        let mut vparts = value.splitn(3, '\t');
        let weight: f64 = vparts.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
        let tick: TickCount = vparts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        let commit_count: i32 = vparts.next().and_then(|s| s.parse().ok()).unwrap_or(0);

        if commit_count <= 0 {
            return None;
        }

        // Apply decay to stored weight
        let elapsed = present_tick.saturating_sub(tick) as f64;
        let decayed_weight = weight * DECAY_FACTOR.powf(elapsed);

        Some(Arc::new(DictEntry {
            text: text.to_string(),
            comment: String::new(),
            preedit: String::new(),
            code: crate::syllable_id::Code::from(
                code_str
                    .split_whitespace()
                    .filter_map(|s| s.parse::<SyllableId>().ok())
                    .collect::<Vec<_>>(),
            ),
            custom_code: code_str.to_string(),
            weight: decayed_weight,
            quality_len,
            commit_count,
            remaining_code_length: 0,
            matching_code_size: 0,
        }))
    }

    /// DFS lookup through the syllable graph.
    ///
    /// This is the main lookup method used by ScriptTranslator.
    /// It walks the syllable graph, building up code prefixes, and
    /// looks up matching user phrases in the dictionary.
    ///
    /// Mirrors librime's `UserDictionary::Lookup()` and `DfsLookup()`.
    pub fn lookup_syllable_graph(
        &self,
        graph: &crate::syllable_graph::SyllableGraph,
        start_pos: usize,
    ) -> BTreeMap<usize, UserDictEntryIterator> {
        let mut collector: BTreeMap<usize, UserDictEntryIterator> = BTreeMap::new();
        // Nothing learned yet: the traversal cannot produce anything.
        if self.by_code.is_empty() {
            return collector;
        }
        let mut state = DfsState::new();
        state.positions.push(start_pos);
        let mut prefix = String::new();

        self.dfs_lookup(graph, start_pos, &mut prefix, &mut state, &mut collector);

        collector
    }

    /// Internal DFS traversal of the syllable graph.
    ///
    /// At each position, explores the outgoing edges (syllable -> end_pos),
    /// accumulates the code prefix, and recruits entries whose code equals it.
    /// A branch is only expanded while a learned phrase still has the
    /// accumulated prefix; the number of visited nodes per call is bounded.
    fn dfs_lookup(
        &self,
        graph: &crate::syllable_graph::SyllableGraph,
        current_pos: usize,
        prefix: &mut String,
        state: &mut DfsState,
        collector: &mut BTreeMap<usize, UserDictEntryIterator>,
    ) {
        if state.nodes >= MAX_DFS_NODES || state.code.len() >= MAX_CODE_SYLLABLES {
            return;
        }
        let Some(edges) = graph.edges.get(&current_pos) else {
            return;
        };
        let base_len = prefix.len();

        for (end_pos, spellings) in edges {
            for (syllable_id, props) in spellings {
                if props.spelling_type == SpellingType::Invalid {
                    continue;
                }
                state.nodes += 1;
                if state.nodes > MAX_DFS_NODES {
                    prefix.truncate(base_len);
                    return;
                }
                state.has_completion =
                    state.has_completion || props.spelling_type == SpellingType::Completion;

                // Extend the code prefix in place (no allocation per edge).
                if !prefix.is_empty() {
                    prefix.push(' ');
                }
                match self.rev_syllabary.get(syllable_id) {
                    Some(syllable) => prefix.push_str(syllable),
                    None => prefix.push_str(&syllable_id.to_string()),
                }

                if let Some(keys) = self.by_code.get(prefix.as_str()) {
                    let iter = collector
                        .entry(*end_pos)
                        .or_insert_with(UserDictEntryIterator::new);
                    let mut recruited = false;
                    for key in keys {
                        let Some(entry) = self.entries.get(key) else {
                            continue;
                        };
                        if entry.commit_count <= 0 {
                            continue;
                        }
                        let decayed_weight = formula_d(entry.weight, entry.tick, self.tick)
                            + formula_p(entry.commit_count);
                        iter.add(Arc::new(DictEntry {
                            text: entry.text.clone(),
                            comment: String::new(),
                            preedit: prefix.clone(),
                            code: crate::syllable_id::Code::new(),
                            custom_code: entry.code.clone(),
                            weight: decayed_weight,
                            quality_len: 0.0,
                            commit_count: entry.commit_count,
                            remaining_code_length: 0,
                            matching_code_size: prefix.len(),
                        }));
                        recruited = true;
                    }
                    if recruited {
                        iter.sort();
                    }
                }

                // Prune: only descend while a learned phrase can still match.
                if self.has_code_prefix(prefix) {
                    state.code.push(*syllable_id);
                    state.positions.push(*end_pos);
                    self.dfs_lookup(graph, *end_pos, prefix, state, collector);
                    state.positions.pop();
                    state.code.pop();
                }

                prefix.truncate(base_len);
            }
        }
    }

    // ── Update / Learning ────────────────────────────────────────────────

    /// Update (learn) an entry from user input.
    ///
    /// `commit_count_delta`:
    ///   +1 = user committed this phrase (learn)
    ///    0 = touch (update weight without incrementing commits)
    ///   -1 = user deleted this phrase (unlearn)
    pub fn update_entry(&mut self, text: &str, code: &str, commit_count_delta: i32) -> bool {
        let key = format!("{}\t{}", code, text);
        self.tick += 1;

        let is_new = !self.entries.contains_key(&key);
        let entry = self
            .entries
            .entry(key.clone())
            .or_insert_with(|| UserDictEntry {
                text: text.to_string(),
                code: code.to_string(),
                weight: INITIAL_WEIGHT,
                tick: self.tick,
                commit_count: 0,
            });
        if is_new {
            self.by_code
                .entry(code.to_string())
                .or_default()
                .push(key.clone());
        }

        match commit_count_delta.cmp(&0) {
            std::cmp::Ordering::Greater => {
                if entry.commit_count < 0 {
                    entry.commit_count = 0;
                    entry.weight = INITIAL_WEIGHT;
                }
                entry.commit_count += commit_count_delta;
                entry.weight =
                    formula_d(entry.weight, entry.tick, self.tick) + formula_p(entry.commit_count);
            }
            std::cmp::Ordering::Equal => {
                entry.weight = formula_d(entry.weight, entry.tick, self.tick) + 0.1;
            }
            std::cmp::Ordering::Less => {
                entry.commit_count += commit_count_delta;
                if entry.commit_count <= 0 {
                    entry.commit_count = -1;
                    entry.weight = 0.0;
                }
            }
        }

        entry.tick = self.tick;

        if self.in_transaction {
            self.transaction_pending.push((key, entry.clone()));
        }

        true
    }

    /// Update an entry using a DictEntry (librime-compatible API).
    pub fn update_dict_entry(&mut self, entry: &DictEntry, commits: i32) -> bool {
        let code = entry.custom_code.clone();
        let text = entry.text.clone();
        self.update_entry(&text, &code, commits)
    }

    // ── Transaction management ──────────────────────────────────────────

    /// Start a new transaction.
    pub fn new_transaction(&mut self) -> bool {
        self.in_transaction = true;
        self.transaction_pending.clear();
        true
    }

    /// Commit pending transaction to the database.
    ///
    /// Only updates the in-memory database and marks it dirty: writing (and
    /// flushing) the whole file here used to happen on the key-handling thread
    /// and cost milliseconds per commit. The engine flushes on a background
    /// thread via `flush_if_dirty()`.
    pub fn commit_pending_transaction(&mut self) -> bool {
        self.in_transaction = false;
        for (key, entry) in &self.transaction_pending {
            let value = format!("{}\t{}\t{}", entry.weight, entry.tick, entry.commit_count);
            self.db.put(key, &value);
        }
        self.transaction_pending.clear();
        self.dirty = true;
        true
    }

    /// Revert the pending transaction.
    pub fn revert_transaction(&mut self) -> bool {
        self.in_transaction = false;
        self.transaction_pending.clear();
        true
    }

    // ── Queries ─────────────────────────────────────────────────────────

    /// Get all active entries (commit_count > 0).
    pub fn active_entries(&self) -> Vec<&UserDictEntry> {
        self.entries
            .values()
            .filter(|e| e.commit_count > 0)
            .collect()
    }

    /// Check if an entry exists.
    pub fn contains(&self, text: &str, code: &str) -> bool {
        let key = format!("{}\t{}", code, text);
        self.entries.get(&key).map_or(false, |e| e.commit_count > 0)
    }
}

// ── Tests ──────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syllable_graph::{EdgeProperties, SpellingType, SyllableGraph};

    fn make_graph() -> SyllableGraph {
        let mut graph = SyllableGraph::new();
        graph.input_length = 5;
        graph.interpreted_length = 5;

        // Add edges: 0 → {2: {syll_id(0, "ni"): props}}
        let mut end_vertex = BTreeMap::new();
        let mut spelling_map = BTreeMap::new();
        spelling_map.insert(
            0,
            EdgeProperties {
                spelling_type: SpellingType::Normal,
                end_pos: 2,
                credibility: 1.0,
                is_correction: false,
                tips: String::new(),
                ambiguous_source_positions: Default::default(),
            },
        );
        end_vertex.insert(2, spelling_map);
        graph.edges.insert(0, end_vertex);

        // Add edges: 2 → {5: {syll_id(1, "hao"): props}}
        let mut end_vertex2 = BTreeMap::new();
        let mut spelling_map2 = BTreeMap::new();
        spelling_map2.insert(
            1,
            EdgeProperties {
                spelling_type: SpellingType::Normal,
                end_pos: 5,
                credibility: 1.0,
                is_correction: false,
                tips: String::new(),
                ambiguous_source_positions: Default::default(),
            },
        );
        end_vertex2.insert(5, spelling_map2);
        graph.edges.insert(2, end_vertex2);

        graph
    }

    // ── Basic learning ────────────────────────────────────────────────────

    #[test]
    fn test_user_dict_learn() {
        let mut dict = UserDictionary::in_memory();
        dict.update_entry("你好", "ni hao", 1);

        let results = dict.lookup("ni hao");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].text, "你好");
        assert_eq!(results[0].commit_count, 1);
        assert!(results[0].weight > 0.0);
    }

    #[test]
    fn test_user_dict_repeated_learning() {
        let mut dict = UserDictionary::in_memory();
        dict.update_entry("你好", "ni hao", 1);
        let w1 = dict.lookup("ni hao")[0].weight;

        dict.update_entry("你好", "ni hao", 1);
        let w2 = dict.lookup("ni hao")[0].weight;

        assert!(
            w2 > w1,
            "repeated commits should increase weight: {} > {}",
            w2,
            w1
        );
        assert_eq!(dict.lookup("ni hao")[0].commit_count, 2);
    }

    #[test]
    fn test_user_dict_delete() {
        let mut dict = UserDictionary::in_memory();
        dict.update_entry("你好", "ni hao", 1);
        assert!(dict.contains("你好", "ni hao"));

        dict.update_entry("你好", "ni hao", -1);
        assert!(!dict.contains("你好", "ni hao"));
        assert!(dict.lookup("ni hao").is_empty());
    }

    #[test]
    fn test_user_dict_prefix_lookup() {
        let mut dict = UserDictionary::in_memory();
        dict.update_entry("你好", "ni hao", 1);
        dict.update_entry("你", "ni", 1);
        dict.update_entry("好", "hao", 1);

        let results = dict.lookup_prefix("ni", 10);
        assert_eq!(results.len(), 2); // "ni hao" and "ni"
    }

    #[test]
    fn test_user_dict_transaction() {
        let mut dict = UserDictionary::in_memory();
        dict.new_transaction();
        dict.update_entry("你好", "ni hao", 1);
        dict.commit_pending_transaction();

        assert!(dict.contains("你好", "ni hao"));
    }

    #[test]
    fn test_decay_formula() {
        let w = formula_d(10.0, 0, 10);
        assert!(w < 10.0, "weight should decay over time");
        assert!(w > 0.0, "weight should remain positive");
    }

    // ── SyllableGraph lookup ──────────────────────────────────────────────

    #[test]
    fn test_syllable_graph_lookup() {
        let mut dict = UserDictionary::in_memory();
        // Populate rev_syllabary so DFS can build code prefixes
        dict.rev_syllabary.insert(0, "ni".to_string());
        dict.rev_syllabary.insert(1, "hao".to_string());
        dict.update_entry("你好", "ni hao", 1);

        let graph = make_graph();
        let collector = dict.lookup_syllable_graph(&graph, 0);

        // Should have entries at position 5 (end of "ni hao")
        assert!(collector.contains_key(&5), "expected entries at position 5");
        let iter = &collector[&5];
        assert!(!iter.exhausted());
    }

    #[test]
    fn test_syllable_graph_lookup_empty() {
        let dict = UserDictionary::in_memory();
        let graph = make_graph();
        let collector = dict.lookup_syllable_graph(&graph, 0);

        // No user entries, so collector should be empty
        assert!(collector.is_empty());
    }

    // ── UserDictEntryIterator ─────────────────────────────────────────────

    #[test]
    fn test_entry_iterator_empty() {
        let iter = UserDictEntryIterator::new();
        assert!(iter.exhausted());
        assert_eq!(iter.cache_size(), 0);
    }

    #[test]
    fn test_entry_iterator_basic() {
        let mut iter = UserDictEntryIterator::new();
        iter.add(Arc::new(DictEntry {
            text: "你".to_string(),
            comment: String::new(),
            preedit: String::new(),
            code: crate::syllable_id::Code::new(),
            custom_code: String::new(),
            weight: 1.0,
            quality_len: 0.0,
            commit_count: 1,
            remaining_code_length: 0,
            matching_code_size: 0,
        }));

        assert!(!iter.exhausted());
        assert!(iter.peek().is_some());
        assert!(iter.next());
        assert!(iter.exhausted());
    }

    // ── CreateDictEntry ───────────────────────────────────────────────────

    #[test]
    fn test_create_dict_entry() {
        let entry = UserDictionary::create_dict_entry("ni hao\t你好", "5.0\t10\t3", 20, 0.0, 0.0);
        assert!(entry.is_some());
        let e = entry.unwrap();
        assert_eq!(e.text, "你好");
        assert_eq!(e.commit_count, 3);
        // Weight should be decayed from tick 10 to 20
        assert!(e.weight < 5.0);
    }

    #[test]
    fn test_create_dict_entry_deleted() {
        // commit_count <= 0 means deleted
        let entry = UserDictionary::create_dict_entry("ni hao\t你好", "5.0\t10\t0", 20, 0.0, 0.0);
        assert!(entry.is_none());
    }
}
