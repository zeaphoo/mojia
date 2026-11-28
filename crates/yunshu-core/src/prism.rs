//! Prism: double-array trie for mapping input strings to syllable IDs.
//!
//! Mirrors librime's `Prism` which wraps a Darts-clone double-array trie.
//! The double-array maps arbitrary letter sequences (e.g. "ni", "hao",
//! "nihao") to integer syllable IDs via common-prefix search.
//!
//! Key operations:
//! - `CommonPrefixSearch(key)` → all matching prefixes with syllable IDs
//! - `ExpandSearch(key, limit)` → predictive completion (BFS from prefix)
//! - `GetValue(key)` → exact lookup
//! - `HasKey(key)` → existence check
//!
//! Building:
//! - `Build(syllabary, script)` → construct trie from syllable set with
//!   optional spelling algebra (fuzzy/abbreviation derivation)

use std::collections::{BTreeSet, HashMap, VecDeque};

/// A match result from common prefix search.
#[derive(Debug, Clone)]
pub struct PrismMatch {
    /// The syllable ID (value stored at terminal state).
    pub value: i32,
    /// Length of the matched prefix in characters.
    pub length: usize,
}

/// The double-array trie core data structure.
///
/// Uses two parallel arrays:
/// - `base[s] + c = t` where `t` is the next state from `s` via char `c`
/// - `check[t] = s` verifies the transition is valid
/// - If `base[t] < 0`, state `t` is terminal with value `-base[t]`
#[derive(Debug, Clone)]
pub struct DoubleArrayTrie {
    base: Vec<i32>,
    check: Vec<i32>,
    /// Terminal values keyed by state index.
    /// A state is terminal if it has an entry here.
    terminals: Vec<Option<i32>>,
    /// Number of states.
    size: usize,
}

impl DoubleArrayTrie {
    pub fn new() -> Self {
        DoubleArrayTrie {
            base: vec![0],
            check: vec![0],
            terminals: vec![None],
            size: 1,
        }
    }

    /// Get value at terminal state. Returns None if not terminal.
    pub fn get_value(&self, state: usize) -> Option<i32> {
        if state < self.terminals.len() {
            self.terminals[state]
        } else {
            None
        }
    }

    /// Transition from `state` via character `c`.
    /// Returns next state if valid, None otherwise.
    pub fn transition(&self, state: usize, c: u8) -> Option<usize> {
        if self.base[state] < 0 {
            return None; // terminal state, no children
        }
        let next = self.base[state] as usize + c as usize;
        if next < self.size && self.check[next] == state as i32 {
            Some(next)
        } else {
            None
        }
    }

    /// Traverse the trie from `node_pos` starting at `key_pos` in the key,
    /// advancing both until `end_pos` is reached.
    ///
    /// Returns -2 if no transition exists, -1 if final state is not terminal,
    /// or the terminal value (>= 0) on success.
    /// On success, `node_pos` and `key_pos` are updated to the final state/position.
    pub fn traverse(
        &self,
        key: &str,
        node_pos: &mut usize,
        key_pos: &mut usize,
        end_pos: usize,
    ) -> i32 {
        let effective_end = if end_pos == 0 {
            key.len()
        } else {
            end_pos.min(key.len())
        };

        while *key_pos < effective_end {
            let c = key.as_bytes()[*key_pos];
            match self.transition(*node_pos, c) {
                Some(next) => {
                    *node_pos = next;
                    *key_pos += 1;
                }
                None => return -2,
            }
        }

        self.get_value(*node_pos).unwrap_or(-1)
    }

    /// Exact match: follow the key character by character, return value at end.
    pub fn exact_match_search(&self, key: &str) -> Option<i32> {
        let mut state = 0usize;
        for &c in key.as_bytes() {
            state = self.transition(state, c)?;
        }
        self.get_value(state)
    }

    /// Common prefix search: find all keys that are prefixes of the input.
    ///
    /// Returns list of (syllable_id, match_length) for each prefix found.
    pub fn common_prefix_search(&self, key: &str) -> Vec<PrismMatch> {
        let mut result = Vec::new();
        let mut state = 0usize;

        for (i, &c) in key.as_bytes().iter().enumerate() {
            match self.transition(state, c) {
                Some(next) => {
                    state = next;
                    if let Some(value) = self.get_value(state) {
                        result.push(PrismMatch {
                            value,
                            length: i + 1,
                        });
                    }
                }
                None => break,
            }
        }

        result
    }

    /// Expand search: BFS from the longest prefix to find all completions.
    ///
    /// Returns completions after the input prefix. The prefix itself
    /// is NOT included in results (use CommonPrefixSearch for that).
    pub fn expand_search(&self, key: &str, limit: usize) -> Vec<PrismMatch> {
        let mut result = Vec::new();

        // First, follow the key to its state
        let mut state = 0usize;
        for &c in key.as_bytes() {
            match self.transition(state, c) {
                Some(next) => state = next,
                None => return result, // prefix not found
            }
        }

        if result.len() >= limit {
            return result;
        }

        // BFS from current state
        let mut queue = VecDeque::new();
        // (state, depth_from_state, key_suffix)
        queue.push_back((state, 0usize, String::new()));

        while let Some((current_state, depth, suffix)) = queue.pop_front() {
            // Check if current state is terminal (skip the prefix itself at depth 0)
            if depth > 0 {
                if let Some(value) = self.get_value(current_state) {
                    result.push(PrismMatch {
                        value,
                        length: key.len() + suffix.len(),
                    });
                    if result.len() >= limit {
                        return result;
                    }
                }
            }

            if depth >= 32 {
                // Prevent excessive depth
                continue;
            }

            // Skip terminal states (no children to expand)
            if self.base[current_state] < 0 {
                continue;
            }

            // Try all possible next characters
            let base_val = self.base[current_state] as usize;
            for c in 0u8..=255u8 {
                let next = base_val + c as usize;
                if next < self.size && self.check[next] == current_state as i32 {
                    let mut new_suffix = suffix.clone();
                    new_suffix.push(c as char);
                    queue.push_back((next, depth + 1, new_suffix));
                }
            }
        }

        result
    }

    /// Check if a key exists in the trie.
    pub fn has_key(&self, key: &str) -> bool {
        self.exact_match_search(key).is_some()
    }

    /// Get all keys matching a prefix (for debugging).
    pub fn keys_with_prefix(&self, prefix: &str) -> Vec<String> {
        let mut state = 0usize;
        for &c in prefix.as_bytes() {
            match self.transition(state, c) {
                Some(next) => state = next,
                None => return Vec::new(),
            }
        }

        let mut result = Vec::new();
        let mut queue = VecDeque::new();
        queue.push_back((state, prefix.to_string()));

        while let Some((current_state, s)) = queue.pop_front() {
            // A key may be both a prefix of other keys and a key itself
            // (`melt` and `melts`), so terminals are reported from the value
            // table, not inferred from "no children".
            if self.get_value(current_state).is_some() {
                result.push(s.clone());
            }
            if self.base[current_state] < 0 {
                continue; // leaf: no children to expand
            }
            let base_val = self.base[current_state] as usize;
            for c in 0u8..=255u8 {
                let next = base_val + c as usize;
                if next < self.size && self.check[next] == current_state as i32 {
                    let mut new_s = s.clone();
                    new_s.push(c as char);
                    queue.push_back((next, new_s));
                }
            }
        }

        result
    }

    /// Build a double-array trie from a set of (key, value) pairs.
    ///
    /// Implementation follows the standard Darts-clone algorithm:
    /// 1. Build a binary trie in memory
    /// 2. Assign states level by level using a BFS
    /// 3. Pack into double-array representation
    pub fn build(keys: &[(String, i32)]) -> Self {
        // Step 1: Build binary trie nodes
        let mut nodes: Vec<TrieNode> = Vec::new();
        nodes.push(TrieNode::new(0)); // root node

        for (key, value) in keys {
            let mut current = 0usize;
            for &c in key.as_bytes() {
                let found = nodes[current]
                    .children
                    .iter()
                    .position(|child| child.0 == c);
                match found {
                    Some(idx) => {
                        current = nodes[current].children[idx].1;
                    }
                    None => {
                        let new_idx = nodes.len();
                        nodes[current].children.push((c, new_idx));
                        nodes.push(TrieNode::new(0));
                        current = new_idx;
                    }
                }
            }
            // Store value as -value-1 so that 0 means non-terminal
            nodes[current].value = -*value - 1;
        }

        // Step 2: Map binary trie nodes to double-array states.
        let num_nodes = nodes.len();
        let mut base = vec![0i32; 256.max(num_nodes)];
        let mut check = vec![0i32; 256.max(num_nodes)];
        let mut used = vec![false; 256.max(num_nodes)];
        let mut terminals = vec![None; 256.max(num_nodes)];

        // node_state[bin_trie_idx] = double_array_position
        let mut node_state: Vec<usize> = (0..num_nodes).collect();
        node_state[0] = 0; // root is always at state 0
        base[0] = 1;
        check[0] = -1;
        used[0] = true;

        // Set terminal value at root if it has one (unusual but handle it)
        if nodes[0].value != 0 {
            terminals[0] = Some(-nodes[0].value - 1);
        }

        // BFS queue of binary trie node indices
        let mut queue = VecDeque::new();
        queue.push_back(0usize);

        while let Some(node_idx) = queue.pop_front() {
            let state = node_state[node_idx];
            let children = &nodes[node_idx].children.clone();

            if children.is_empty() {
                // Leaf node — no transitions from here, mark with sentinel
                base[state] = -1;
                if nodes[node_idx].value != 0 {
                    terminals[state] = Some(-nodes[node_idx].value - 1);
                }
                continue;
            }

            // Set terminal value for this node if it has one (e.g. "ni" is
            // both a word and a prefix of "nihao")
            if nodes[node_idx].value != 0 {
                terminals[state] = Some(-nodes[node_idx].value - 1);
            }

            // Find an unused base offset that accommodates all children
            let first_char = children[0].0 as usize;
            let mut q = first_char + 1;
            'search: loop {
                let offset = q - first_char;
                for &(c, _) in children {
                    let pos = offset + c as usize;
                    if pos >= used.len() {
                        let new_len = (pos + 256).max(used.len() * 2);
                        base.resize(new_len, 0);
                        check.resize(new_len, 0);
                        used.resize(new_len, false);
                        terminals.resize(new_len, None);
                    }
                    if used[pos] {
                        q += 1;
                        continue 'search;
                    }
                }
                // Found a valid offset — place all children
                for &(c, child_idx) in children {
                    let pos = offset + c as usize;
                    used[pos] = true;
                    check[pos] = state as i32;
                    node_state[child_idx] = pos;
                    queue.push_back(child_idx);
                }
                base[state] = offset as i32;
                break;
            }
        }

        // Truncate unused space
        let mut last_used = used.len() - 1;
        while last_used > 0 && !used[last_used] {
            last_used -= 1;
        }
        base.truncate(last_used + 1);
        check.truncate(last_used + 1);
        terminals.truncate(last_used + 1);

        let size = base.len();

        DoubleArrayTrie {
            base,
            check,
            terminals,
            size,
        }
    }
}

impl Default for DoubleArrayTrie {
    fn default() -> Self {
        Self::new()
    }
}

/// Internal binary trie node used during building.
#[derive(Debug, Clone)]
struct TrieNode {
    /// Child transitions: (character, child_index)
    children: Vec<(u8, usize)>,
    /// Value if terminal (negative encoding: -value-1).
    /// 0 means non-terminal.
    value: i32,
}

impl TrieNode {
    fn new(value: i32) -> Self {
        TrieNode {
            children: Vec::new(),
            value,
        }
    }
}

/// The Prism wraps a double-array trie with metadata for dictionary queries.
#[derive(Debug, Clone)]
pub struct Prism {
    trie: DoubleArrayTrie,
    /// Map from syllable_id back to syllable string.
    syllable_table: Vec<String>,
    /// Map from syllable string to syllable_id.
    syllable_map: HashMap<String, i32>,
    /// The alphabet (all valid characters) as string.
    alphabet: String,
}

impl Prism {
    pub fn new() -> Self {
        Prism {
            trie: DoubleArrayTrie::new(),
            syllable_table: Vec::new(),
            syllable_map: HashMap::new(),
            alphabet: String::new(),
        }
    }

    /// Build prism from a set of syllable strings.
    ///
    /// Each syllable gets a unique ID (its index in the sorted syllabary).
    /// Optionally applies spelling algebra (script) for derived spellings.
    pub fn build(
        syllabary: &BTreeSet<String>,
        script: Option<&[(String, i32)]>,
    ) -> Self {
        let mut syllable_map = HashMap::new();
        let mut syllable_table = Vec::new();

        // Assign IDs to syllables in sorted order
        for (id, syllable) in syllabary.iter().enumerate() {
            syllable_map.insert(syllable.clone(), id as i32);
            syllable_table.push(syllable.clone());
        }

        // Collect all keys: the syllables themselves + any derived spellings
        let mut keys: Vec<String> = syllabary.iter().cloned().collect();

        // Add derived spellings from script
        if let Some(script_entries) = script {
            for (derived, _) in script_entries {
                if !keys.contains(derived) {
                    keys.push(derived.clone());
                }
            }
        }

        // Build (key, value) pairs - each key maps to its syllable ID
        let key_values: Vec<(String, i32)> = keys
            .iter()
            .map(|k| {
                let id = syllable_map
                    .get(k)
                    .copied()
                    .unwrap_or(0); // derived spellings map to their base
                (k.clone(), id)
            })
            .collect();

        let trie = DoubleArrayTrie::build(&key_values);

        // Collect alphabet
        let mut alphabet_chars: Vec<char> = keys
            .iter()
            .flat_map(|k| k.chars())
            .collect();
        alphabet_chars.sort();
        alphabet_chars.dedup();
        let alphabet: String = alphabet_chars.into_iter().collect();

        Prism {
            trie,
            syllable_table,
            syllable_map,
            alphabet,
        }
    }

    /// Get syllable ID for a given syllable string.
    pub fn get_syllable_id(&self, syllable: &str) -> Option<i32> {
        self.syllable_map.get(syllable).copied()
    }

    /// Get syllable string for a given ID.
    pub fn get_syllable(&self, id: i32) -> Option<&str> {
        if id >= 0 && (id as usize) < self.syllable_table.len() {
            Some(&self.syllable_table[id as usize])
        } else {
            None
        }
    }

    /// Number of syllables in the prism.
    pub fn num_syllables(&self) -> usize {
        self.syllable_table.len()
    }

    /// Common prefix search: find all matching prefixes and their syllable IDs.
    pub fn common_prefix_search(&self, key: &str) -> Vec<PrismMatch> {
        self.trie.common_prefix_search(key)
    }

    /// Expand search: find all completions for a given prefix.
    pub fn expand_search(&self, key: &str, limit: usize) -> Vec<PrismMatch> {
        self.trie.expand_search(key, limit)
    }

    /// Has key: check if an exact key exists in the prism.
    pub fn has_key(&self, key: &str) -> bool {
        self.trie.has_key(key)
    }

    /// Get value for exact key.
    pub fn get_value(&self, key: &str) -> Option<i32> {
        self.trie.exact_match_search(key)
    }

    /// Alphabet of all valid characters.
    pub fn alphabet(&self) -> &str {
        &self.alphabet
    }

    pub fn trie(&self) -> &DoubleArrayTrie {
        &self.trie
    }
}

/// Internal data for serialization of the double-array trie.
#[derive(Debug, Clone)]
pub struct TrieData {
    pub base: Vec<i32>,
    pub check: Vec<i32>,
    pub terminals: Vec<Option<i32>>,
    pub size: usize,
}

impl DoubleArrayTrie {
    /// Export internal arrays for serialization.
    pub fn export_data(&self) -> TrieData {
        TrieData {
            base: self.base.clone(),
            check: self.check.clone(),
            terminals: self.terminals.clone(),
            size: self.size,
        }
    }

    /// Reconstruct from exported data.
    pub fn from_data(data: TrieData) -> Self {
        DoubleArrayTrie {
            base: data.base,
            check: data.check,
            terminals: data.terminals,
            size: data.size,
        }
    }
}

/// Serializable snapshot of a Prism's internal state.
#[derive(Debug, Clone)]
pub struct PrismData {
    pub trie_data: TrieData,
    pub syllable_table: Vec<String>,
    pub syllable_map: Vec<(String, i32)>, // flattened HashMap for serialization
    pub alphabet: String,
    pub num_syllables: usize,
}

impl Prism {
    /// Export all internal data for serialization.
    pub fn export_data(&self) -> PrismData {
        let mut syllable_map: Vec<(String, i32)> = self.syllable_map.iter()
            .map(|(k, v)| (k.clone(), *v))
            .collect();
        syllable_map.sort_by(|a, b| a.1.cmp(&b.1));

        PrismData {
            trie_data: self.trie.export_data(),
            syllable_table: self.syllable_table.clone(),
            syllable_map,
            alphabet: self.alphabet.clone(),
            num_syllables: self.syllable_table.len(),
        }
    }

    /// Reconstruct a Prism from serialized data.
    pub fn from_data(data: PrismData) -> Self {
        let trie = DoubleArrayTrie::from_data(data.trie_data);
        let syllable_map: HashMap<String, i32> = data.syllable_map.into_iter().collect();
        Prism {
            trie,
            syllable_table: data.syllable_table,
            syllable_map,
            alphabet: data.alphabet,
        }
    }
}

impl Default for Prism {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn test_basic_trie() {
        let keys = vec![
            ("ni".to_string(), 0),
            ("hao".to_string(), 1),
            ("nihao".to_string(), 2),
            ("zhong".to_string(), 3),
            ("guo".to_string(), 4),
        ];
        let trie = DoubleArrayTrie::build(&keys);

        assert_eq!(trie.exact_match_search("ni"), Some(0));
        assert_eq!(trie.exact_match_search("hao"), Some(1));
        assert_eq!(trie.exact_match_search("nihao"), Some(2));
        assert_eq!(trie.exact_match_search("zhong"), Some(3));
        assert_eq!(trie.exact_match_search("guo"), Some(4));
        assert_eq!(trie.exact_match_search("notfound"), None);
    }

    #[test]
    fn keys_with_prefix_includes_inner_terminals() {
        // `melt` is both a key and a prefix of `melts`/`melted`; a completion
        // lookup has to see all three.
        let keys = vec![
            ("melt".to_string(), 0),
            ("melts".to_string(), 1),
            ("melted".to_string(), 2),
            ("melon".to_string(), 3),
        ];
        let trie = DoubleArrayTrie::build(&keys);
        let mut found = trie.keys_with_prefix("melt");
        found.sort();
        assert_eq!(found, vec!["melt", "melted", "melts"]);
    }

    #[test]
    fn test_common_prefix_search() {
        let keys = vec![
            ("ni".to_string(), 0),
            ("hao".to_string(), 1),
            ("nihao".to_string(), 2),
        ];
        let trie = DoubleArrayTrie::build(&keys);

        // "nihao" should match "ni" at pos 2 and "nihao" at pos 5
        let matches = trie.common_prefix_search("nihao");
        assert!(matches.iter().any(|m| m.value == 0 && m.length == 2));
        assert!(matches.iter().any(|m| m.value == 2 && m.length == 5));
    }

    #[test]
    fn test_prism_build() {
        let mut syllabary = BTreeSet::new();
        syllabary.insert("ni".to_string());
        syllabary.insert("hao".to_string());
        syllabary.insert("shi".to_string());

        let prism = Prism::build(&syllabary, None);

        // Verify syllable IDs
        let ni_id = prism.get_syllable_id("ni").unwrap();
        assert!(prism.get_syllable_id("hao").is_some());
        assert!(prism.get_syllable_id("shi").is_some());
        assert!(prism.get_syllable_id("notvalid").is_none());

        // Verify common prefix search
        let matches = prism.common_prefix_search("nihao");
        assert!(matches.iter().any(|m| m.value == ni_id));
    }

    #[test]
    fn test_expand_search() {
        let keys = vec![
            ("ni".to_string(), 0),
            ("niao".to_string(), 1),
            ("nie".to_string(), 2),
            ("niu".to_string(), 3),
        ];
        let trie = DoubleArrayTrie::build(&keys);

        let matches = trie.expand_search("ni", 10);
        assert_eq!(matches.len(), 3);
        assert!(matches.iter().any(|m| m.value == 1)); // niao
        assert!(matches.iter().any(|m| m.value == 2)); // nie
        assert!(matches.iter().any(|m| m.value == 3)); // niu
    }
}
