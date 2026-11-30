//! Syllable graph: DAG representing all possible pinyin segmentations
//! of an input string.
//!
//! Mirrors librime's `SyllableGraph`, `EdgeProperties`, and `SpellingType`.
//!
//! The syllable graph is the central data structure that bridges
//! input text and dictionary lookup. Given input "nihao", the graph
//! captures:
//!   vertices: {0, 2, 5}  (text positions after each syllable)
//!   edges: {0 → {2: {syll_id(ni): props}, 5: {syll_id(niao): props}}}
//!           {2 → {5: {syll_id(hao): props}}}
//!
//! The graph handles ambiguous inputs like "xian" which could be
//! "xian" (one syllable) or "xi" + "an" (two syllables).

use std::collections::{BTreeMap, BTreeSet};

use crate::syllable_id::SyllableId;

/// Type of spelling match, ordered by preference (lower = better).
///
/// Mirrors librime's `SpellingType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SpellingType {
    /// Normal/full pinyin spelling (best quality).
    Normal = 0,
    /// Fuzzy spelling (e.g. z→zh, an→ang).
    Fuzzy = 1,
    /// Abbreviation (e.g. "sh" for "shi", "d" for "da").
    Abbreviation = 2,
    /// Completion (user hasn't finished typing).
    Completion = 3,
    /// Ambiguous spelling (overlapping segmentations).
    Ambiguous = 4,
    /// Invalid (no match).
    Invalid = 5,
}

impl Default for SpellingType {
    fn default() -> Self {
        SpellingType::Invalid
    }
}

/// Properties associated with an edge in the syllable graph.
///
/// Mirrors librime's `EdgeProperties` (inherits from `SpellingProperties`).
#[derive(Debug, Clone)]
pub struct EdgeProperties {
    /// The type of spelling match.
    pub spelling_type: SpellingType,
    /// End position of this spelling in the input string.
    pub end_pos: usize,
    /// Credibility score for this spelling (log probability adjustment).
    pub credibility: f64,
    /// Whether this is a correction (edit distance).
    pub is_correction: bool,
    /// Tips text (e.g. correction hint).
    pub tips: String,
    /// Positions in the input that make this an ambiguous syllable joint.
    pub ambiguous_source_positions: BTreeSet<usize>,
}

impl EdgeProperties {
    pub fn new(spelling_type: SpellingType, end_pos: usize) -> Self {
        EdgeProperties {
            spelling_type,
            end_pos,
            credibility: 0.0,
            is_correction: false,
            tips: String::new(),
            ambiguous_source_positions: BTreeSet::new(),
        }
    }
}

/// Map from syllable_id → EdgeProperties for spellings ending at a position.
pub type SpellingMap = BTreeMap<SyllableId, EdgeProperties>;

/// Map from end_pos → SpellingMap: all possible next syllables from a position.
pub type EndVertexMap = BTreeMap<usize, SpellingMap>;

/// Map from start_pos → EndVertexMap: the complete edge structure.
pub type EdgeMap = BTreeMap<usize, EndVertexMap>;

/// Map from start_pos → SpellingType for each vertex.
pub type VertexMap = BTreeMap<usize, SpellingType>;

/// Transposed index: start_pos → syllable_id → list of property pointers.
pub type SpellingPropertiesList = Vec<*const EdgeProperties>;
pub type SpellingIndex = BTreeMap<SyllableId, SpellingPropertiesList>;
pub type SpellingIndices = BTreeMap<usize, SpellingIndex>;

/// The syllable graph: a DAG representing all possible pinyin
/// segmentations of an input string.
#[derive(Debug, Clone)]
pub struct SyllableGraph {
    /// Total length of the input string.
    pub input_length: usize,
    /// Farthest position reached in syllable interpretation.
    pub interpreted_length: usize,
    /// Map from position → best spelling type reaching that position.
    pub vertices: VertexMap,
    /// Map from start_pos → { end_pos → { syllable_id → properties } }
    pub edges: EdgeMap,
    /// Transposed index for efficient dictionary lookup.
    ///
    /// For each start_pos, maps syllable_id → list of EdgeProperties
    /// that end at various positions. This is the primary access
    /// structure used by Dictionary.Lookup().
    pub indices: SpellingIndices,
}

impl SyllableGraph {
    pub fn new() -> Self {
        SyllableGraph {
            input_length: 0,
            interpreted_length: 0,
            vertices: BTreeMap::new(),
            edges: BTreeMap::new(),
            indices: SpellingIndices::new(),
        }
    }

    /// Mark a position as having an overlapped (ambiguous) spelling.
    pub fn mark_overlapped(&mut self, _pos: usize) {
        // In a full implementation, this would mark the vertex/edge
        // at this position as overlapped, which affects how translators
        // handle disambiguation.
    }
}

impl Default for SyllableGraph {
    fn default() -> Self {
        Self::new()
    }
}

// SAFETY: The raw pointers in SpellingIndices point to EdgeProperties owned
// by this SyllableGraph (self-referential). The graph is never mutated in a way
// that invalidates those pointers after construction.
unsafe impl Send for SyllableGraph {}
unsafe impl Sync for SyllableGraph {}
