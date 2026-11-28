//! Syllabifier: builds a syllable graph from input text using the Prism.
//!
//! Mirrors librime's `Syllabifier`. The syllabifier takes an input string
//! (e.g. "nihao") and uses `prism.common_prefix_search()` to find all
//! possible syllable segmentations, building a DAG (SyllableGraph) that
//! captures all valid interpretations.
//!
//! The graph supports:
//! - Normal full-pinyin spellings (best quality)
//! - Fuzzy/abbreviation spellings (via spelling algebra)
//! - Completion mode (predictive typing)
//! - Overlapped spelling detection (ambiguous joints)

use std::collections::{BTreeSet, VecDeque};

use crate::algo::algebra::{Projection, Script};
use crate::prism::Prism;
use crate::syllable_graph::{EdgeProperties, SpellingType, SyllableGraph};
use crate::syllable_id::SyllableId;

/// Penalty values (log probabilities) matching librime's constants.
const COMPLETION_PENALTY: f64 = -2.995732273553991; // log(0.05)
const CORRECTION_CREDIBILITY: f64 = -4.605170185988091; // log(0.01)

/// Precomputed spelling → syllable mapping produced by applying `speller/algebra`.
///
/// Without algebra a spelling is simply the canonical pinyin syllable. With
/// `abbrev` / `derive` / `fuzz` rules one syllable can have several spellings
/// (e.g. `ni` → `ni`, `n`), each carrying a quality penalty.
#[derive(Debug, Clone, Default)]
pub struct SpellingTable {
    entries: std::collections::BTreeMap<String, Vec<(SyllableId, EdgeProperties)>>,
}

impl SpellingTable {
    pub fn build(prism: &Prism, projection: Option<&Projection>) -> Self {
        let mut entries: std::collections::BTreeMap<String, Vec<(SyllableId, EdgeProperties)>> =
            std::collections::BTreeMap::new();

        for id in 0..prism.num_syllables() as SyllableId {
            let Some(syllable) = prism.get_syllable(id) else {
                continue;
            };

            let mut script = Script::new();
            script.add_syllable(syllable);
            if let Some(projection) = projection {
                projection.apply_script(&mut script);
            }

            for spellings in script.entries.values() {
                for spelling in spellings {
                    if spelling.str.is_empty() {
                        continue;
                    }
                    let mut props = EdgeProperties::new(
                        convert_spelling_type(spelling.properties.spelling_type),
                        spelling.str.len(),
                    );
                    props.credibility = spelling.properties.credibility;
                    props.is_correction = spelling.properties.is_correction;
                    props.tips = spelling.properties.tips.clone();
                    entries
                        .entry(spelling.str.clone())
                        .or_default()
                        .push((id, props));
                }
            }
        }

        SpellingTable { entries }
    }

    /// All syllable spellings that are a prefix of `remaining`.
    pub fn common_prefix(&self, remaining: &str) -> Vec<(usize, SyllableId, EdgeProperties)> {
        let mut result = Vec::new();
        let mut end = 0;
        for ch in remaining.chars() {
            end += ch.len_utf8();
            if let Some(entries) = self.entries.get(&remaining[..end]) {
                for (id, props) in entries {
                    let mut props = props.clone();
                    props.end_pos = end;
                    result.push((end, *id, props));
                }
            }
        }
        result
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Syllabifier configuration.
fn convert_spelling_type(value: crate::algo::spelling::SpellingType) -> SpellingType {
    use crate::algo::spelling::SpellingType as AlgoType;
    match value {
        AlgoType::Normal => SpellingType::Normal,
        AlgoType::Fuzzy => SpellingType::Fuzzy,
        AlgoType::Abbreviation => SpellingType::Abbreviation,
        AlgoType::Completion => SpellingType::Completion,
        AlgoType::Ambiguous => SpellingType::Ambiguous,
        AlgoType::Invalid => SpellingType::Invalid,
    }
}

#[derive(Debug, Clone)]
pub struct Syllabifier {
    /// Delimiter characters (space, apostrophe) that separate syllables.
    pub delimiters: String,
    /// Enable completion mode (predictive suffix).
    pub enable_completion: bool,
    /// Strict spelling mode (disqualify fuzzy/abbrev for single words).
    pub strict_spelling: bool,
}

impl Syllabifier {
    pub fn new() -> Self {
        Syllabifier {
            delimiters: " '".to_string(),
            enable_completion: false,
            strict_spelling: false,
        }
    }

    pub fn with_delimiters(delimiters: &str) -> Self {
        Syllabifier {
            delimiters: delimiters.to_string(),
            enable_completion: false,
            strict_spelling: false,
        }
    }

    /// Build a syllable graph from input text using the prism.
    ///
    /// Returns the farthest position reached in the input that was
    /// successfully syllabified.
    pub fn build_syllable_graph(&self, input: &str, prism: &Prism) -> SyllableGraph {
        self.build_syllable_graph_with_spellings(input, prism, None)
    }

    /// Build a syllable graph using an optional precomputed spelling table.
    /// The table is what makes `abbrev/` and `derive/` algebra rules visible
    /// to the syllabifier (e.g. `nh` → `ni` + `hao`).
    pub fn build_syllable_graph_with_spellings(
        &self,
        input: &str,
        prism: &Prism,
        spellings: Option<&SpellingTable>,
    ) -> SyllableGraph {
        let mut graph = SyllableGraph::new();
        if input.is_empty() {
            return graph;
        }

        let input_len = input.len();

        // BFS / priority queue for graph building
        // Sorted by (position, spelling_type) — lower position, better type first
        let mut queue: VecDeque<(usize, SpellingType)> = VecDeque::new();
        queue.push_back((0, SpellingType::Normal));

        let mut farthest: usize = 0;

        while let Some((current_pos, vertex_type)) = queue.pop_front() {
            // Record visit to vertex (only first visit of best type)
            if graph.vertices.contains_key(&current_pos) {
                let existing = graph.vertices[&current_pos];
                if vertex_type >= existing {
                    continue; // Worse or equal type already visited
                }
            }
            graph.vertices.insert(current_pos, vertex_type);

            if current_pos > farthest {
                farthest = current_pos;
            }

            // Consume leading delimiters
            let mut begin_pos = current_pos;
            while begin_pos < input_len {
                let ch = input[begin_pos..].chars().next().unwrap();
                if self.delimiters.contains(ch) {
                    begin_pos += ch.len_utf8();
                } else {
                    break;
                }
            }

            if begin_pos >= input_len {
                continue;
            }

            let remaining = &input[begin_pos..];
            let matches: Vec<(usize, SyllableId, Option<EdgeProperties>)> =
                if let Some(table) = spellings {
                    table
                        .common_prefix(remaining)
                        .into_iter()
                        .map(|(length, id, props)| (length, id, Some(props)))
                        .collect()
                } else {
                    prism
                        .common_prefix_search(remaining)
                        .into_iter()
                        .map(|pm| (pm.length, pm.value, None))
                        .collect()
                };

            if matches.is_empty() {
                continue;
            }

            let end_vertices = graph.edges.entry(current_pos).or_default();

            for (match_len, syllable_id, match_props) in matches {
                let end_pos = current_pos + (begin_pos - current_pos) + match_len;

                // Consume trailing delimiters
                let mut actual_end = end_pos;
                while actual_end < input_len {
                    let ch = input[actual_end..].chars().next().unwrap();
                    if self.delimiters.contains(ch) {
                        actual_end += ch.len_utf8();
                    } else {
                        break;
                    }
                }

                let matches_input = current_pos == 0 && actual_end == input_len;

                let spellings = end_vertices.entry(actual_end).or_default();
                let mut end_vertex_type = SpellingType::Invalid;

                let mut props = match_props
                    .unwrap_or_else(|| EdgeProperties::new(SpellingType::Normal, actual_end));
                props.end_pos = actual_end;

                if self.strict_spelling
                    && matches_input
                    && props.spelling_type != SpellingType::Normal
                {
                    // Disqualify fuzzy/abbrev for single words
                } else {
                    let st = props.spelling_type;
                    spellings.insert(syllable_id, props);

                    if end_vertex_type > st {
                        end_vertex_type = st;
                    }
                }

                if spellings.is_empty() {
                    end_vertices.remove(&actual_end);
                    continue;
                }

                // Determine type for the end vertex
                let actual_vertex_type = if end_vertex_type < vertex_type {
                    end_vertex_type
                } else {
                    vertex_type
                };

                queue.push_back((actual_end, actual_vertex_type));
            }
        }

        // Remove stale vertices and edges (not connected to farthest)
        self.prune_graph(&mut graph, farthest);

        // Completion mode
        if self.enable_completion && farthest < input_len {
            self.add_completion(&mut graph, farthest, input, prism);
        }

        graph.input_length = input_len;
        graph.interpreted_length = farthest;

        // Build transposed indices
        self.transpose(&mut graph);

        graph
    }

    /// Remove vertices/edges that don't lead to the farthest position.
    fn prune_graph(&self, graph: &mut SyllableGraph, farthest: usize) {
        // Work backwards from farthest, keeping only edges that lead to it.
        let mut good: BTreeSet<usize> = BTreeSet::new();
        good.insert(farthest);

        let positions: Vec<usize> = graph.vertices.keys().copied().collect();
        for &pos in positions.iter().rev() {
            if pos == farthest {
                continue;
            }

            let Some(edges) = graph.edges.get_mut(&pos) else {
                graph.vertices.remove(&pos);
                continue;
            };

            // Drop edges to dead ends instead of keeping the whole edge map
            // just because one edge connects to the farthest vertex.
            edges.retain(|end_pos, _| good.contains(end_pos));

            if edges.is_empty() {
                graph.edges.remove(&pos);
                graph.vertices.remove(&pos);
            } else {
                good.insert(pos);
            }
        }

        graph.vertices.retain(|pos, _| good.contains(pos));
        graph.edges.retain(|pos, _| good.contains(pos));
    }

    /// Add completion edges for the un-syllabified suffix.
    fn add_completion(
        &self,
        graph: &mut SyllableGraph,
        farthest: usize,
        input: &str,
        prism: &Prism,
    ) {
        let suffix = &input[farthest..];
        if suffix.is_empty() {
            return;
        }

        let expand_result = prism.expand_search(suffix, 512);
        if expand_result.is_empty() {
            return;
        }

        let current_pos = farthest;
        let end_pos = input.len();
        let code_length = end_pos - current_pos;

        let end_vertices = graph.edges.entry(current_pos).or_default();
        let spellings = end_vertices.entry(end_pos).or_default();

        for pm in &expand_result {
            if pm.length < code_length {
                continue;
            }
            // Assign completion type
            let mut props = EdgeProperties::new(SpellingType::Completion, end_pos);
            props.credibility = COMPLETION_PENALTY;
            spellings.insert(pm.value, props);
        }

        if spellings.is_empty() {
            end_vertices.remove(&end_pos);
        }
    }

    /// Build transposed index for fast dictionary lookup.
    fn transpose(&self, graph: &mut SyllableGraph) {
        for (&start_pos, end_vertices) in &graph.edges {
            let index = graph.indices.entry(start_pos).or_default();
            for (&_end_pos, spellings) in end_vertices.iter().rev() {
                for (&syll_id, props) in spellings {
                    index.entry(syll_id).or_default().push(props as *const _);
                }
            }
        }
    }

    /// Check for overlapped (ambiguous) spellings and mark them.
    ///
    /// Overlapped spellings occur when a character position can be reached
    /// by edges of different lengths from the same start position, e.g.
    /// "xian" → edge(2, syll("xi")) and edge(4, syll("xian")) both reach
    /// position 2 and 4 from position 0, creating ambiguity.
    pub fn check_overlapped_spellings(&self, graph: &mut SyllableGraph) -> usize {
        let mut overlapped_positions: Vec<usize> = Vec::new();

        for (start_pos, end_vertices) in &graph.edges {
            // Group edges by end position
            let ends: BTreeSet<usize> = end_vertices.keys().copied().collect();

            let positions: Vec<usize> = ends.iter().copied().collect();
            for i in 0..positions.len() {
                for j in (i + 1)..positions.len() {
                    let a = positions[i];
                    let b = positions[j];
                    if a < b && end_vertices.contains_key(&a) {
                        overlapped_positions.push(b);
                    }
                }
            }
        }

        let count = overlapped_positions.len();
        for pos in overlapped_positions {
            graph.mark_overlapped(pos);
        }
        count
    }

    /// Run the full syllabification pipeline: build, prune, overlap, transpose.
    pub fn syllabify(&self, input: &str, prism: &Prism) -> SyllableGraph {
        let mut graph = self.build_syllable_graph(input, prism);
        self.check_overlapped_spellings(&mut graph);
        graph
    }
}

impl Default for Syllabifier {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn test_syllabifier_basic() {
        let mut syllabary = BTreeSet::new();
        syllabary.insert("ni".to_string());
        syllabary.insert("hao".to_string());
        syllabary.insert("shi".to_string());

        let prism = Prism::build(&syllabary, None);
        let syllabifier = Syllabifier::new();

        let graph = syllabifier.build_syllable_graph("nihao", &prism);

        // Should have found "ni" and "nihao" from start
        assert!(!graph.edges.is_empty());
        assert!(graph.interpreted_length > 0);

        // "ni" (2 chars) or "nihao" (5 chars)
        let start_edges = graph.edges.get(&0);
        assert!(start_edges.is_some());
    }

    #[test]
    fn test_syllabifier_nihao() {
        let mut syllabary = BTreeSet::new();
        syllabary.insert("ni".to_string());
        syllabary.insert("hao".to_string());

        let prism = Prism::build(&syllabary, None);
        let syllabifier = Syllabifier::new();

        let graph = syllabifier.build_syllable_graph("nihao", &prism);

        // Should have: 0 → 2 (ni), 2 → 5 (hao), so farthest = 5
        assert!(graph.vertices.contains_key(&0));
        assert!(graph.vertices.contains_key(&2) || graph.vertices.contains_key(&5));

        // Edge from 0 to somewhere
        assert!(graph.edges.contains_key(&0));
    }

    #[test]
    fn test_overlapped_spellings() {
        // "xian" could be "xi"+"an" (positions 2,4) or "xian" (position 4)
        // This creates an overlapped spelling at position 2 → 4
        let mut syllabary = BTreeSet::new();
        syllabary.insert("xi".to_string());
        syllabary.insert("an".to_string());
        syllabary.insert("xian".to_string());

        let prism = Prism::build(&syllabary, None);
        let mut syllabifier = Syllabifier::new();

        let mut graph = syllabifier.build_syllable_graph("xian", &prism);
        let overlap_count = syllabifier.check_overlapped_spellings(&mut graph);

        // "xian" has overlapping paths: xi+an and xian both reach position 4
        assert!(
            overlap_count > 0,
            "Should detect overlapped spellings in 'xian'"
        );
    }
}
