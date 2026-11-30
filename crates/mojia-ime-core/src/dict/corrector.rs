//! Corrector: spelling correction with edit distance and keyboard-aware search.
//!
//! Mirrors librime's `rime/dict/corrector.h` and `rime/dict/corrector.cc`.
//!
//! Components:
//! - `keyboard_map` / `SubstCost`: keyboard-adjacency cost for substitutions
//! - `SymDeleteCollector`: generates deletion variants of syllables
//! - `Corrections`: map from syllable_id to best Correction
//! - `EditDistanceCorrector`: Levenshtein + RestrictedDistance via Prism traversal
//! - `NearSearchCorrector`: BFS through keyboard adjacency graph

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

use crate::prism::Prism;

// ── SyllableId type ────────────────────────────────────────────────────────

pub type SyllableId = i32;

// ── Keyboard Map ───────────────────────────────────────────────────────────

/// Keyboard adjacency map for computing substitution costs.
/// Mirrors the `keyboard_map` static in librime's corrector.cc.
fn build_keyboard_map() -> HashMap<char, HashSet<char>> {
    let pairs: &[(char, &[char])] = &[
        ('1', &['2', 'q', 'w']),
        ('2', &['1', '3', 'q', 'w', 'e']),
        ('3', &['2', '4', 'w', 'e', 'r']),
        ('4', &['3', '5', 'e', 'r', 't']),
        ('5', &['4', '6', 'r', 't', 'y']),
        ('6', &['5', '7', 't', 'y', 'u']),
        ('7', &['6', '8', 'y', 'u', 'i']),
        ('8', &['7', '9', 'u', 'i', 'o']),
        ('9', &['8', '0', 'i', 'o', 'p']),
        ('0', &['9', '-', 'o', 'p', '[']),
        ('-', &['0', '=', 'p', '[', ']']),
        ('=', &['-', '[', ']', '\\']),
        ('q', &['w']),
        ('w', &['q', 'e']),
        ('e', &['w', 'r']),
        ('r', &['e', 't']),
        ('t', &['r', 'y']),
        ('y', &['t', 'u']),
        ('u', &['y', 'i']),
        ('i', &['u', 'o']),
        ('o', &['i', 'p']),
        ('p', &['o', '[']),
        ('[', &['p', ']']),
        (']', &['[', '\\']),
        ('\\', &[']']),
        ('a', &['s']),
        ('s', &['a', 'd']),
        ('d', &['s', 'f']),
        ('f', &['d', 'g']),
        ('g', &['f', 'h']),
        ('h', &['g', 'j']),
        ('j', &['h', 'k']),
        ('k', &['j', 'l']),
        ('l', &['k', ';']),
        (';', &['l', '\'']),
        ('\'', &[';']),
        ('z', &['x']),
        ('x', &['z', 'c']),
        ('c', &['x', 'v']),
        ('v', &['c', 'b']),
        ('b', &['v', 'n']),
        ('n', &['b', 'm']),
        ('m', &['n', ',']),
        (',', &['m', '.']),
        ('.', &[',', '/']),
        ('/', &['.']),
    ];
    let mut map = HashMap::new();
    for &(key, neighbors) in pairs {
        map.insert(key, neighbors.iter().copied().collect());
    }
    map
}

/// Get the substitution cost between two characters.
/// Returns 0 if same, 1 if keyboard-adjacent, 4 otherwise.
pub fn subst_cost(left: char, right: char) -> u8 {
    if left == right {
        return 0;
    }
    let kb = build_keyboard_map();
    if let Some(neighbors) = kb.get(&left) {
        if neighbors.contains(&right) {
            return 1;
        }
    }
    4
}

// ── Correction / Corrections ──────────────────────────────────────────────

/// A single spelling correction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Correction {
    pub distance: usize,
    pub syllable: SyllableId,
    pub length: usize,
}

/// Map of syllable_id → best Correction.
/// The `alter` method keeps the correction with smallest distance.
#[derive(Debug, Clone, Default)]
pub struct Corrections {
    inner: HashMap<SyllableId, Correction>,
}

impl Corrections {
    pub fn new() -> Self {
        Corrections {
            inner: HashMap::new(),
        }
    }

    /// Insert or update a correction, keeping the one with smallest distance.
    pub fn alter(&mut self, syllable: SyllableId, correction: Correction) {
        match self.inner.get(&syllable) {
            Some(existing) if existing.distance <= correction.distance => {}
            _ => {
                self.inner.insert(syllable, correction);
            }
        }
    }

    pub fn get(&self, syllable: &SyllableId) -> Option<&Correction> {
        self.inner.get(syllable)
    }

    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    pub fn len(&self) -> usize {
        self.inner.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&SyllableId, &Correction)> {
        self.inner.iter()
    }
}

impl std::ops::Deref for Corrections {
    type Target = HashMap<SyllableId, Correction>;
    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

// ── SymDeleteCollector ────────────────────────────────────────────────────

/// Collects deletion variants of all syllables in a syllabary.
pub struct SymDeleteCollector {
    syllabary: Vec<String>,
}

impl SymDeleteCollector {
    pub fn new(syllabary: Vec<String>) -> Self {
        SymDeleteCollector { syllabary }
    }

    /// Collect all deletion variants up to `ed` deletions per syllable.
    /// Returns a map from deletion variant → list of origin syllable strings.
    pub fn collect(&self, ed: usize) -> HashMap<String, Vec<String>> {
        let mut script = HashMap::new();
        for v in &self.syllabary {
            dfs_collect(v, v.clone(), ed, &mut script);
        }
        script
    }
}

/// DFS: generate all strings reachable by deleting up to `ed` characters.
fn dfs_collect(
    origin: &str,
    current: String,
    ed: usize,
    result: &mut HashMap<String, Vec<String>>,
) {
    if ed == 0 {
        return;
    }
    for i in 0..current.len() {
        let mut temp = current.clone();
        temp.remove(i);
        result
            .entry(temp.clone())
            .or_default()
            .push(origin.to_string());
        dfs_collect(origin, temp, ed - 1, result);
    }
}

// ── Corrector trait ────────────────────────────────────────────────────────

/// Unified interface for spelling correctors.
pub trait Corrector {
    /// Search for corrections of `key` using the given prism,
    /// filling `results` with syllables within `tolerance` edit distance.
    fn tolerance_search(
        &self,
        prism: &Prism,
        key: &str,
        results: &mut Corrections,
        tolerance: usize,
    );
}

// ── EditDistanceCorrector ─────────────────────────────────────────────────

/// Edit-distance-based corrector that traverses the prism trie,
/// skipping one character position at a time and checking if the
/// resulting traversal matches known spellings.
///
/// In librime, `EditDistanceCorrector` extends both `Corrector` and `Prism`.
/// Here we use composition: it owns a `Prism`.
#[derive(Debug)]
pub struct EditDistanceCorrector {
    prism: Prism,
}

impl EditDistanceCorrector {
    pub fn new(prism: Prism) -> Self {
        EditDistanceCorrector { prism }
    }

    /// Access the underlying prism.
    pub fn prism(&self) -> &Prism {
        &self.prism
    }

    /// Levenshtein distance with keyboard-aware substitution costs.
    /// Uses O(min(m,n)) space.
    pub fn levenshtein_distance(&self, s1: &str, s2: &str) -> usize {
        let s1len = s1.len();
        let s2len = s2.len();
        let s1_bytes = s1.as_bytes();
        let s2_bytes = s2.as_bytes();

        let mut column: Vec<usize> = (0..=s1len).collect();

        for x in 1..=s2len {
            let mut last_diagonal = column[0];
            column[0] = x;
            for y in 1..=s1len {
                let old_diagonal = column[y];
                let cost = subst_cost(s1_bytes[y - 1] as char, s2_bytes[x - 1] as char) as usize;
                column[y] = (column[y] + 1)
                    .min(column[y - 1] + 1)
                    .min(last_diagonal + cost);
                last_diagonal = old_diagonal;
            }
        }
        column[s1len]
    }

    /// Restricted edit distance (with transposition, early termination at threshold).
    /// Returns the distance, or threshold+1 if it exceeds threshold.
    pub fn restricted_distance(&self, s1: &str, s2: &str, threshold: usize) -> usize {
        let len1 = s1.len();
        let len2 = s2.len();
        let s1_bytes = s1.as_bytes();
        let s2_bytes = s2.as_bytes();

        let index = |i: usize, j: usize| i * (len2 + 1) + j;

        let mut d: Vec<usize> = vec![0; (len1 + 1) * (len2 + 1)];
        d[0] = 0;
        for i in 1..=len1 {
            d[index(i, 0)] = i * 2;
        }
        for i in 1..=len2 {
            d[index(0, i)] = i * 2;
        }

        for i in 1..=len1 {
            let mut min_d = threshold + 1;
            for j in 1..=len2 {
                let cost = subst_cost(s1_bytes[i - 1] as char, s2_bytes[j - 1] as char) as usize;
                d[index(i, j)] = (d[index(i - 1, j)] + 2)
                    .min(d[index(i, j - 1)] + 2)
                    .min(d[index(i - 1, j - 1)] + cost);

                if i > 1
                    && j > 1
                    && s1_bytes[i - 2] == s2_bytes[j - 1]
                    && s1_bytes[i - 1] == s2_bytes[j - 2]
                {
                    d[index(i, j)] = d[index(i, j)].min(d[index(i - 2, j - 2)] + 2);
                }
                min_d = min_d.min(d[index(i, j)]);
            }
            if min_d > threshold {
                return min_d;
            }
        }
        d[index(len1, len2)]
    }
}

impl Corrector for EditDistanceCorrector {
    /// ToleranceSearch: walk the prism trie, skipping one character position
    /// at a time (like deleting one char from the key), and check if the
    /// traversal hits a known syllable. If so, compute the restricted distance
    /// between the original syllable text and the current input prefix.
    fn tolerance_search(
        &self,
        prism: &Prism,
        key: &str,
        results: &mut Corrections,
        threshold: usize,
    ) {
        if key.is_empty() {
            return;
        }
        let key_len = key.len();
        let trie = prism.trie();

        // Pass through origin key, cache trie nodes at each position
        let mut jump_pos = vec![0usize; key_len + 1];
        let mut max_match = 0usize;
        let mut next_node = 0usize;

        while max_match < key_len {
            jump_pos[max_match] = next_node;
            let mut pos = max_match;
            let end = pos + 1;
            let val = trie.traverse(key, &mut next_node, &mut pos, end);
            if val == -2 {
                break;
            }
            max_match = pos;
            if val >= 0 {
                // Found a match — check if the original syllable matches the input
                let syllable_str = prism.get_syllable(val);
                let current_input = &key[..max_match];
                if syllable_str.as_deref() != Some(current_input) {
                    if let Some(origin) = syllable_str {
                        let distance = self.restricted_distance(&origin, current_input, threshold);
                        if distance <= threshold {
                            if let Some(corrected) = prism.get_value(&origin) {
                                results.alter(
                                    corrected,
                                    Correction {
                                        distance,
                                        syllable: corrected,
                                        length: max_match,
                                    },
                                );
                            }
                        }
                    }
                }
            }
        }

        // Start at the next position after each possible deletion point
        for del_pos in 0..=max_match {
            let mut next_node = jump_pos[del_pos];
            let mut key_point = del_pos + 1;
            while key_point < key_len {
                let mut pos = key_point;
                let end = pos + 1;
                let val = trie.traverse(key, &mut next_node, &mut pos, end);
                if val == -2 {
                    break;
                }
                key_point = pos;
                if val >= 0 {
                    let syllable_str = prism.get_syllable(val);
                    let current_input = &key[..key_point];
                    if syllable_str.as_deref() != Some(current_input) {
                        if let Some(origin) = syllable_str {
                            let distance =
                                self.restricted_distance(&origin, current_input, threshold);
                            if distance <= threshold {
                                if let Some(corrected) = prism.get_value(&origin) {
                                    results.alter(
                                        corrected,
                                        Correction {
                                            distance,
                                            syllable: corrected,
                                            length: key_point,
                                        },
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

// ── NearSearchCorrector ───────────────────────────────────────────────────

/// Near-search corrector using BFS through the keyboard adjacency graph.
/// For each position in the input key, it tries the original character
/// and all keyboard-adjacent substitutions, traversing the prism trie.
#[derive(Debug, Default)]
pub struct NearSearchCorrector;

impl NearSearchCorrector {
    pub fn new() -> Self {
        NearSearchCorrector
    }
}

impl Corrector for NearSearchCorrector {
    fn tolerance_search(
        &self,
        prism: &Prism,
        key: &str,
        results: &mut Corrections,
        threshold: usize,
    ) {
        if key.is_empty() {
            return;
        }

        #[derive(Debug, Clone)]
        struct Record {
            node_pos: usize,
            idx: usize,
            distance: usize,
            ch: char,
        }

        let mut queue = VecDeque::new();
        let kb = build_keyboard_map();

        // Start with the original first char
        queue.push_back(Record {
            node_pos: 0,
            idx: 0,
            distance: 0,
            ch: key.as_bytes()[0] as char,
        });

        // And all keyboard-adjacent substitutions
        if let Some(neighbors) = kb.get(&(key.as_bytes()[0] as char)) {
            for &subst in neighbors {
                queue.push_back(Record {
                    node_pos: 0,
                    idx: 0,
                    distance: 1,
                    ch: subst,
                });
            }
        }

        while let Some(rec) = queue.pop_front() {
            let key_bytes = key.as_bytes();
            // We need mutable access to key for char swap.
            // Since we can't modify the key string, we build a temporary one.
            let mut temp_key: Vec<u8> = key_bytes.to_vec();
            temp_key[rec.idx] = rec.ch as u8;
            let temp_key_str = String::from_utf8_lossy(&temp_key);

            let mut node_pos = rec.node_pos;
            let mut idx = rec.idx;
            let end = idx + 1;
            let val = prism
                .trie()
                .traverse(&temp_key_str, &mut node_pos, &mut idx, end);

            if val == -2 {
                continue;
            }
            if val >= 0 {
                results.alter(
                    val,
                    Correction {
                        distance: rec.distance,
                        syllable: val,
                        length: idx,
                    },
                );
            }
            if idx < key.len() {
                // Push the original next char (no cost increase)
                queue.push_back(Record {
                    node_pos,
                    idx,
                    distance: rec.distance,
                    ch: key_bytes[idx] as char,
                });
                // Push keyboard-adjacent substitutions if within tolerance
                if rec.distance < threshold {
                    if let Some(neighbors) = kb.get(&(key_bytes[idx] as char)) {
                        for &subst in neighbors {
                            queue.push_back(Record {
                                node_pos,
                                idx,
                                distance: rec.distance + 1,
                                ch: subst,
                            });
                        }
                    }
                }
            }
        }
    }
}

// ── Tests ──────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prism::Prism;

    fn make_prism() -> Prism {
        // BTreeSet sorts alphabetically: "hao" → id 0, "ni" → id 1, "nihao" → id 2
        let syllabary: BTreeSet<String> = ["hao", "ni", "nihao"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        Prism::build(&syllabary, None)
    }

    // Expected syllable IDs from the sorted BTreeSet
    const HAO_ID: SyllableId = 0;
    const NI_ID: SyllableId = 1;
    const NIHAO_ID: SyllableId = 2;

    // ── SubstCost tests ──────────────────────────────────────────────────

    #[test]
    fn test_subst_cost_same() {
        assert_eq!(subst_cost('a', 'a'), 0);
        assert_eq!(subst_cost('1', '1'), 0);
    }

    #[test]
    fn test_subst_cost_adjacent() {
        // 'w' is adjacent to 'q' on QWERTY
        assert_eq!(subst_cost('q', 'w'), 1);
        assert_eq!(subst_cost('w', 'q'), 1);
        // 's' is adjacent to 'a'
        assert_eq!(subst_cost('a', 's'), 1);
    }

    #[test]
    fn test_subst_cost_distant() {
        // 'q' and 'p' are far apart
        assert_eq!(subst_cost('q', 'p'), 4);
        assert_eq!(subst_cost('a', '1'), 4);
    }

    // ── LevenshteinDistance tests ─────────────────────────────────────────

    #[test]
    fn test_levenshtein_same() {
        let c = EditDistanceCorrector::new(Prism::new());
        assert_eq!(c.levenshtein_distance("hello", "hello"), 0);
        assert_eq!(c.levenshtein_distance("", ""), 0);
    }

    #[test]
    fn test_levenshtein_substitution() {
        let c = EditDistanceCorrector::new(Prism::new());
        // 'w' for 'q': keyboard-adjacent costs 1 for substitution
        assert_eq!(c.levenshtein_distance("qat", "wat"), 1);
        // 'x' for 'q': distance 4 for substitution, min(1+1, 1+1, 0+4) = 2
        assert_eq!(c.levenshtein_distance("qat", "xat"), 2);
    }

    #[test]
    fn test_levenshtein_complex() {
        let c = EditDistanceCorrector::new(Prism::new());
        // "kitten" → "sitting": with keyboard-aware costs
        let d = c.levenshtein_distance("kitten", "sitting");
        // verify it computes something reasonable (not testing exact value)
        assert!(d > 0, "different strings should have positive distance");
        assert!(d <= 20, "distance should be reasonable");
    }

    // ── RestrictedDistance tests ──────────────────────────────────────────

    #[test]
    fn test_restricted_distance_same() {
        let c = EditDistanceCorrector::new(Prism::new());
        assert_eq!(c.restricted_distance("hello", "hello", 5), 0);
    }

    #[test]
    fn test_restricted_distance_threshold() {
        let c = EditDistanceCorrector::new(Prism::new());
        // "abc" → "xyz": all chars distant, exceeds threshold quickly
        let d = c.restricted_distance("abc", "xyz", 2);
        assert!(d > 2, "should exceed threshold");
    }

    #[test]
    fn test_restricted_distance_transposition() {
        let c = EditDistanceCorrector::new(Prism::new());
        // "ab" → "ba": transposition costs 2 (same as 2*substCost of 1 for adjacent)
        let d = c.restricted_distance("ab", "ba", 5);
        assert_eq!(d, 2);
    }

    // ── SymDeleteCollector tests ──────────────────────────────────────────

    #[test]
    fn test_sym_delete_collector() {
        let collector = SymDeleteCollector::new(vec!["abc".to_string(), "abd".to_string()]);
        let script = collector.collect(1);
        // Should contain deletion variants of both syllables
        assert!(script.contains_key("ab"));
        assert!(script.contains_key("ac"));
        assert!(script.contains_key("bc"));
    }

    #[test]
    fn test_sym_delete_collector_multi_ed() {
        let collector = SymDeleteCollector::new(vec!["abcd".to_string()]);
        let script = collector.collect(3);
        // With 3 deletions from "abcd", all substrings of length 1-3 should appear
        assert!(script.len() > 5);
    }

    // ── Corrections tests ─────────────────────────────────────────────────

    #[test]
    fn test_corrections_alter_keeps_best() {
        let mut c = Corrections::new();
        c.alter(
            1,
            Correction {
                distance: 3,
                syllable: 1,
                length: 2,
            },
        );
        c.alter(
            1,
            Correction {
                distance: 1,
                syllable: 1,
                length: 2,
            },
        );
        assert_eq!(c.get(&1).unwrap().distance, 1);

        // Worse correction should not overwrite
        c.alter(
            1,
            Correction {
                distance: 5,
                syllable: 1,
                length: 3,
            },
        );
        assert_eq!(c.get(&1).unwrap().distance, 1);
    }

    // ── NearSearchCorrector tests ─────────────────────────────────────────

    #[test]
    fn test_nearsearch_exact_match() {
        let prism = make_prism();
        let corrector = NearSearchCorrector::new();
        let mut results = Corrections::new();
        corrector.tolerance_search(&prism, "ni", &mut results, 0);
        // "ni" has ID NI_ID (=1) in the sorted syllabary
        assert!(results.get(&NI_ID).is_some());
    }

    #[test]
    fn test_nearsearch_no_tolerance() {
        let prism = make_prism();
        let corrector = NearSearchCorrector::new();
        let mut results = Corrections::new();
        corrector.tolerance_search(&prism, "na", &mut results, 0);
        // "na" is not in the prism
        assert!(results.is_empty());
    }

    #[test]
    fn test_nearsearch_with_tolerance() {
        let prism = make_prism();
        let corrector = NearSearchCorrector::new();
        let mut results = Corrections::new();
        corrector.tolerance_search(&prism, "ni", &mut results, 1);
        // Should find "ni" (exact) even with tolerance
        assert!(results.get(&NI_ID).is_some());
    }

    #[test]
    fn test_nearsearch_empty_key() {
        let prism = make_prism();
        let corrector = NearSearchCorrector::new();
        let mut results = Corrections::new();
        corrector.tolerance_search(&prism, "", &mut results, 1);
        assert!(results.is_empty());
    }

    // ── EditDistanceCorrector ToleranceSearch tests ───────────────────────

    #[test]
    fn test_edit_distance_corrector_skips_exact() {
        let prism = make_prism();
        let corrector = EditDistanceCorrector::new(Prism::new());
        let mut results = Corrections::new();
        // Exact match should be skipped (corrector only returns corrections)
        corrector.tolerance_search(&prism, "ni", &mut results, 1);
        assert!(
            results.get(&NI_ID).is_none(),
            "exact matches are skipped by EditDistanceCorrector"
        );
    }

    #[test]
    fn test_edit_distance_corrector_empty_key() {
        let prism = make_prism();
        let corrector = EditDistanceCorrector::new(Prism::new());
        let mut results = Corrections::new();
        corrector.tolerance_search(&prism, "", &mut results, 1);
        assert!(results.is_empty());
    }

    #[test]
    fn test_keyboard_map_adjacency_symmetric() {
        let kb = build_keyboard_map();
        // 'q' adjacent to 'w' → 'w' adjacent to 'q'
        assert!(kb.get(&'q').unwrap().contains(&'w'));
        assert!(kb.get(&'w').unwrap().contains(&'q'));
    }
}
