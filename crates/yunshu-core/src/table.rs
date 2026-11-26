//! Table: hierarchical index mapping syllable ID sequences to word entries.
//!
//! Mirrors librime's `Table` with a 4-level index structure:
//! - Level 1 (HeadIndex): indexed by first syllable
//! - Level 2-3 (TrunkIndex): indexed by subsequent syllables
//! - Level 4 (TailIndex): remaining syllables in long entries

use std::collections::BTreeMap;

use crate::dict_entry::{ShortDictEntryList};
use crate::string_table::StringTable;
use crate::syllable_graph::SyllableGraph;
use crate::syllable_id::{Code, SyllableId, INDEX_CODE_MAX_LENGTH};

/// A table entry: text_id (index into string table) + weight.
#[derive(Debug, Clone)]
pub struct Entry {
    pub text_id: u32,
    pub weight: f32,
}

impl Entry {
    pub fn new(text_id: u32, weight: f32) -> Self {
        Entry { text_id, weight }
    }
}

/// An entry with extra code (for phrases longer than index length).
#[derive(Debug, Clone)]
pub struct LongEntry {
    pub extra_code: Vec<SyllableId>,
    pub entry: Entry,
}

impl LongEntry {
    pub fn new(extra_code: Vec<SyllableId>, text_id: u32, weight: f32) -> Self {
        LongEntry {
            extra_code,
            entry: Entry::new(text_id, weight),
        }
    }
}

/// HeadIndexNode: first-level index by first syllable.
#[derive(Debug, Clone)]
pub struct HeadIndexNode {
    pub entries: Vec<Entry>,
    pub next_level: Option<PhraseIndex>,
}

impl HeadIndexNode {
    pub fn new() -> Self {
        HeadIndexNode {
            entries: Vec::new(),
            next_level: None,
        }
    }
}

/// TrunkIndexNode: subsequent level index by next syllable.
#[derive(Debug, Clone)]
pub struct TrunkIndexNode {
    pub key: SyllableId,
    pub entries: Vec<Entry>,
    pub next_level: Option<PhraseIndex>,
}

impl TrunkIndexNode {
    pub fn new(key: SyllableId) -> Self {
        TrunkIndexNode {
            key,
            entries: Vec::new(),
            next_level: None,
        }
    }
}

/// PhraseIndex: union of TrunkIndex (levels 2-3) or TailIndex (level 4).
#[derive(Debug, Clone)]
pub enum PhraseIndex {
    Trunk(Vec<TrunkIndexNode>),
    Tail(Vec<LongEntry>),
}

impl PhraseIndex {
    pub fn trunk(nodes: Vec<TrunkIndexNode>) -> Self {
        PhraseIndex::Trunk(nodes)
    }

    pub fn tail(entries: Vec<LongEntry>) -> Self {
        PhraseIndex::Tail(entries)
    }
}

/// The complete index: array of HeadIndexNodes, one per syllable.
pub type Index = Vec<HeadIndexNode>;

/// The Table stores word entries in a hierarchical syllable → word index.
#[derive(Debug, Clone)]
pub struct Table {
    syllabary: Vec<String>,
    index: Index,
    string_table: StringTable,
    num_entries: usize,
    num_syllables: usize,
}

impl Table {
    /// Read-only access to the hierarchical index (used by binary export).
    pub fn index(&self) -> &Index {
        &self.index
    }

    /// Read-only access to the string table (used by binary export).
    pub fn string_table(&self) -> &StringTable {
        &self.string_table
    }

    /// Rebuild a table from its serialized parts.
    pub fn from_parts(
        syllabary: Vec<String>,
        string_table: StringTable,
        index: Index,
        num_entries: usize,
        num_syllables: usize,
    ) -> Self {
        Table { syllabary, index, string_table, num_entries, num_syllables }
    }

    pub fn new() -> Self {
        Table {
            syllabary: Vec::new(),
            index: Vec::new(),
            string_table: StringTable::new(),
            num_entries: 0,
            num_syllables: 0,
        }
    }

    /// Build the table from a vocabulary.
    pub fn build(
        syllabary: &[String],
        vocabulary: &BTreeMap<Code, ShortDictEntryList>,
    ) -> Self {
        let num_syllables = syllabary.len();
        let mut index: Index = (0..num_syllables).map(|_| HeadIndexNode::new()).collect();
        let mut string_table = StringTable::new();
        let mut num_entries = 0;

        for (code, entries) in vocabulary {
            for entry in entries {
                string_table.add(&entry.text);
            }

            let code_vec = code.to_vec();
            if code_vec.is_empty() {
                continue;
            }

            let first_syllable = code_vec[0] as usize;
            if first_syllable >= index.len() {
                continue;
            }

            let head = &mut index[first_syllable];

            if code_vec.len() == 1 {
                for entry in entries {
                    let text_id = string_table.add(&entry.text);
                    head.entries.push(Entry::new(text_id, entry.weight as f32));
                    num_entries += 1;
                }
            } else if code_vec.len() <= INDEX_CODE_MAX_LENGTH {
                let tail = &code_vec[1..];
                Self::add_to_trunk(head, tail, entries, &mut string_table, &mut num_entries);
            } else {
                let trunk_part = &code_vec[1..INDEX_CODE_MAX_LENGTH];
                let tail_part = &code_vec[INDEX_CODE_MAX_LENGTH..];
                Self::add_to_trunk_with_tail(
                    head, trunk_part, tail_part, entries,
                    &mut string_table, &mut num_entries,
                );
            }
        }

        Table {
            syllabary: syllabary.to_vec(),
            index,
            string_table,
            num_entries,
            num_syllables,
        }
    }

    fn add_to_trunk(
        head: &mut HeadIndexNode,
        tail: &[SyllableId],
        entries: &ShortDictEntryList,
        string_table: &mut StringTable,
        num_entries: &mut usize,
    ) {
        if tail.is_empty() {
            return;
        }

        let phrase_index = head.next_level.get_or_insert_with(|| {
            PhraseIndex::Trunk(Vec::new())
        });

        match phrase_index {
            PhraseIndex::Trunk(nodes) => {
                Self::add_to_trunk_nodes(nodes, tail, 0, entries, string_table, num_entries);
            }
            _ => {}
        }
    }

    fn add_to_trunk_nodes(
        nodes: &mut Vec<TrunkIndexNode>,
        tail: &[SyllableId],
        depth: usize,
        entries: &ShortDictEntryList,
        string_table: &mut StringTable,
        num_entries: &mut usize,
    ) {
        if depth >= tail.len() {
            return;
        }

        let syllable_id = tail[depth];
        let is_last = depth == tail.len() - 1;

        // Find or create node by index to avoid borrow conflicts
        let node_idx = nodes.iter().position(|n| n.key == syllable_id);
        let idx = match node_idx {
            Some(i) => i,
            None => {
                nodes.push(TrunkIndexNode::new(syllable_id));
                nodes.len() - 1
            }
        };

        let node = &mut nodes[idx];

        if is_last {
            for entry in entries {
                let text_id = string_table.add(&entry.text);
                node.entries.push(Entry::new(text_id, entry.weight as f32));
                *num_entries += 1;
            }
        } else {
            let next = node.next_level.get_or_insert_with(|| {
                PhraseIndex::Trunk(Vec::new())
            });
            match next {
                PhraseIndex::Trunk(next_nodes) => {
                    Self::add_to_trunk_nodes(next_nodes, tail, depth + 1, entries, string_table, num_entries);
                }
                _ => {}
            }
        }
    }

    fn add_to_trunk_with_tail(
        head: &mut HeadIndexNode,
        trunk_part: &[SyllableId],
        tail_part: &[SyllableId],
        entries: &ShortDictEntryList,
        string_table: &mut StringTable,
        num_entries: &mut usize,
    ) {
        // Navigate or create trunk path
        let phrase_index = head.next_level.get_or_insert_with(|| {
            PhraseIndex::Trunk(Vec::new())
        });

        match phrase_index {
            PhraseIndex::Trunk(nodes) => {
                // Navigate trunk part one level at a time
                let mut current_nodes = nodes as *mut Vec<TrunkIndexNode>;
                unsafe {
                    for (depth, &sid) in trunk_part.iter().enumerate() {
                        let nodes_ref = &mut *current_nodes;
                        let is_last = depth == trunk_part.len() - 1;
                        let node_idx = nodes_ref.iter().position(|n| n.key == sid);
                        let idx = match node_idx {
                            Some(i) => i,
                            None => {
                                nodes_ref.push(TrunkIndexNode::new(sid));
                                nodes_ref.len() - 1
                            }
                        };

                        let node = &mut nodes_ref[idx];

                        if is_last {
                            // Add tail entries at the last trunk node
                            for entry in entries {
                                let text_id = string_table.add(&entry.text);
                                let long_entry = LongEntry::new(
                                    tail_part.to_vec(),
                                    text_id,
                                    entry.weight as f32,
                                );
                                match node.next_level.get_or_insert_with(|| {
                                    PhraseIndex::Tail(Vec::new())
                                }) {
                                    PhraseIndex::Tail(tail_entries) => {
                                        tail_entries.push(long_entry);
                                        *num_entries += 1;
                                    }
                                    _ => {}
                                }
                            }
                        } else {
                            let next = node.next_level.get_or_insert_with(|| {
                                PhraseIndex::Trunk(Vec::new())
                            });
                            match next {
                                PhraseIndex::Trunk(next_nodes) => {
                                    current_nodes = next_nodes as *mut Vec<TrunkIndexNode>;
                                }
                                _ => break,
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// Query single-syllable words for a given syllable_id.
    pub fn query_words(&self, syllable_id: SyllableId) -> TableAccessor {
        if syllable_id < 0 || syllable_id as usize >= self.index.len() {
            return TableAccessor::empty();
        }
        let head = &self.index[syllable_id as usize];
        if head.entries.is_empty() {
            TableAccessor::empty()
        } else {
            TableAccessor::new_single(
                Code::from_slice(&[syllable_id]),
                &head.entries,
                self,
            )
        }
    }

    /// Query phrases matching a complete code.
    pub fn query_phrases(&self, code: &Code) -> TableAccessor {
        let code_vec = code.to_vec();
        if code_vec.is_empty() {
            return TableAccessor::empty();
        }
        let first = code_vec[0] as usize;
        if first >= self.index.len() {
            return TableAccessor::empty();
        }
        let head = &self.index[first];
        if code_vec.len() == 1 {
            return self.query_words(code_vec[0]);
        }

        let tail = &code_vec[1..];
        self.navigate_trunk(head, tail, code.clone())
    }

    fn navigate_trunk(&self, node: &HeadIndexNode, tail: &[SyllableId], original_code: Code) -> TableAccessor {
        if tail.is_empty() {
            return TableAccessor::empty();
        }

        let phrase_index = match &node.next_level {
            Some(pi) => pi,
            None => return TableAccessor::empty(),
        };

        match phrase_index {
            PhraseIndex::Trunk(nodes) => {
                if let Some(trunk_node) = nodes.iter().find(|n| n.key == tail[0]) {
                    if tail.len() == 1 {
                        if trunk_node.entries.is_empty() && trunk_node.next_level.is_none() {
                            TableAccessor::empty()
                        } else {
                            TableAccessor::new_phrases(
                                original_code,
                                &trunk_node.entries,
                                &trunk_node.next_level,
                            )
                        }
                    } else {
                        let rest = &tail[1..];
                        match &trunk_node.next_level {
                            Some(PhraseIndex::Trunk(next_nodes)) => {
                                if let Some(next_node) = next_nodes.iter().find(|n| n.key == rest[0]) {
                                    TableAccessor::new_phrases(
                                        original_code,
                                        &next_node.entries,
                                        &next_node.next_level,
                                    )
                                } else {
                                    TableAccessor::empty()
                                }
                            }
                            Some(PhraseIndex::Tail(_)) => TableAccessor::empty(),
                            None => TableAccessor::empty(),
                        }
                    }
                } else {
                    TableAccessor::empty()
                }
            }
            PhraseIndex::Tail(entries) => {
                TableAccessor::new_tail(original_code, entries)
            }
        }
    }

    /// Query the table using a syllable graph.
    pub fn query(
        &self,
        syllable_graph: &SyllableGraph,
        start_pos: usize,
    ) -> BTreeMap<usize, Vec<TableAccessor>> {
        let mut result: BTreeMap<usize, Vec<TableAccessor>> = BTreeMap::new();

        if let Some(edges) = syllable_graph.edges.get(&start_pos) {
            for (&end_pos, spellings) in edges {
                for (&syllable_id, _) in spellings {
                    let accessor = self.query_words(syllable_id);
                    if !accessor.is_exhausted() {
                        result.entry(end_pos).or_default().push(accessor);
                    }

                    self.query_multi_syllable(
                        syllable_graph,
                        start_pos,
                        end_pos,
                        syllable_id,
                        &mut result,
                    );
                }
            }
        }

        result
    }

    fn query_multi_syllable(
        &self,
        syllable_graph: &SyllableGraph,
        _original_start: usize,
        current_pos: usize,
        first_syllable: SyllableId,
        result: &mut BTreeMap<usize, Vec<TableAccessor>>,
    ) {
        let first = first_syllable as usize;
        if first >= self.index.len() {
            return;
        }
        let head = &self.index[first];
        let Some(phrase_index) = head.next_level.as_ref() else {
            return;
        };
        let trunk = match phrase_index {
            PhraseIndex::Trunk(nodes) => nodes.as_slice(),
            // A Tail at the head level would mean a 1-syllable code, which is
            // stored in `head.entries` instead.
            PhraseIndex::Tail(_) => return,
        };

        // Walk the syllable graph one syllable at a time, descending the trunk
        // in lock-step. A node's entries are recorded at the graph position
        // reached *after* consuming that node's syllable.
        let mut stack: Vec<(usize, &[TrunkIndexNode], Code)> =
            vec![(current_pos, trunk, Code::from_slice(&[first_syllable]))];

        while let Some((pos, nodes, code)) = stack.pop() {
            let Some(edges) = syllable_graph.edges.get(&pos) else {
                continue;
            };
            for (&end, spellings) in edges {
                for (&syllable, _) in spellings {
                    let Some(node) = nodes.iter().find(|n| n.key == syllable) else {
                        continue;
                    };

                    let mut full_code = code.clone();
                    full_code.push(syllable);

                    if !node.entries.is_empty() {
                        let accessor = TableAccessor::new_phrases(
                            full_code.clone(),
                            &node.entries,
                            &node.next_level,
                        );
                        if !accessor.is_exhausted() {
                            result.entry(end).or_default().push(accessor);
                        }
                    }

                    match node.next_level.as_ref() {
                        Some(PhraseIndex::Trunk(next)) => {
                            stack.push((end, next.as_slice(), full_code));
                        }
                        Some(PhraseIndex::Tail(entries)) => {
                            for long in entries {
                                if let Some(final_end) = match_extra_code(
                                    syllable_graph,
                                    end,
                                    &long.extra_code,
                                ) {
                                    let mut tail_code = full_code.clone();
                                    for &sid in &long.extra_code {
                                        tail_code.push(sid);
                                    }
                                    let accessor = TableAccessor::new_tail(
                                        tail_code,
                                        std::slice::from_ref(long),
                                    );
                                    if !accessor.is_exhausted() {
                                        result
                                            .entry(final_end)
                                            .or_default()
                                            .push(accessor);
                                    }
                                }
                            }
                        }
                        None => {}
                    }
                }
            }
        }
    }

    pub fn num_entries(&self) -> usize {
        self.num_entries
    }

    pub fn num_syllables(&self) -> usize {
        self.num_syllables
    }

    pub fn get_syllable_by_id(&self, id: SyllableId) -> Option<&str> {
        if id >= 0 && (id as usize) < self.syllabary.len() {
            Some(&self.syllabary[id as usize])
        } else {
            None
        }
    }

    pub fn get_entry_text(&self, text_id: u32) -> Option<&str> {
        self.string_table.get(text_id)
    }

    pub fn get_syllabary(&self) -> &[String] {
        &self.syllabary
    }
}

impl Default for Table {
    fn default() -> Self {
        Self::new()
    }
}

/// Accessor for iterating over table entries from a query.
#[derive(Debug, Clone)]
pub struct TableAccessor {
    pub index_code: Code,
    entries: Vec<Entry>,
    cursor: usize,
    tail_entries: Vec<LongEntry>,
    tail_cursor: usize,
    exhausted: bool,
}

impl TableAccessor {
    pub fn empty() -> Self {
        TableAccessor {
            index_code: Code::new(),
            entries: Vec::new(),
            cursor: 0,
            tail_entries: Vec::new(),
            tail_cursor: 0,
            exhausted: true,
        }
    }

    fn new_single(code: Code, entries: &[Entry], _table: &Table) -> Self {
        TableAccessor {
            exhausted: entries.is_empty(),
            index_code: code,
            entries: entries.to_vec(),
            cursor: 0,
            tail_entries: Vec::new(),
            tail_cursor: 0,
        }
    }

    fn new_phrases(code: Code, entries: &[Entry], next_level: &Option<PhraseIndex>) -> Self {
        let tail_entries = match next_level {
            Some(PhraseIndex::Tail(tail)) => tail.clone(),
            _ => Vec::new(),
        };

        let exhausted = entries.is_empty() && tail_entries.is_empty();
        TableAccessor {
            exhausted,
            index_code: code,
            entries: entries.to_vec(),
            cursor: 0,
            tail_entries,
            tail_cursor: 0,
        }
    }

    fn new_tail(code: Code, entries: &[LongEntry]) -> Self {
        TableAccessor {
            exhausted: entries.is_empty(),
            index_code: code,
            entries: Vec::new(),
            cursor: 0,
            tail_entries: entries.to_vec(),
            tail_cursor: 0,
        }
    }

    pub fn next(&mut self) -> bool {
        if self.exhausted {
            return false;
        }

        // Try to advance in entries
        if self.cursor < self.entries.len() - 1 {
            self.cursor += 1;
            return true;
        }

        // Check if we exhausted entries and need to move to tail
        if !self.entries.is_empty() && self.tail_entries.is_empty() {
            self.exhausted = true;
            return false;
        }

        if self.cursor < self.entries.len() - 1 {
            self.cursor += 1;
            return true;
        }

        // Move to tail entries
        if self.cursor >= self.entries.len() {
            self.tail_cursor += 1;
            if self.tail_cursor < self.tail_entries.len() {
                return true;
            }
        } else {
            // Just finished entries, move to start of tail
            self.cursor = self.entries.len(); // mark entries as done
            if !self.tail_entries.is_empty() {
                return true; // first tail entry
            }
        }

        self.exhausted = true;
        false
    }

    pub fn is_exhausted(&self) -> bool {
        self.exhausted
    }

    pub fn remaining(&self) -> usize {
        let entries_remaining = if self.cursor < self.entries.len() {
            self.entries.len() - self.cursor
        } else {
            0
        };
        let tail_remaining = if self.tail_cursor < self.tail_entries.len() {
            self.tail_entries.len() - self.tail_cursor
        } else {
            0
        };
        entries_remaining + tail_remaining
    }

    pub fn entry(&self) -> Option<&Entry> {
        if self.cursor < self.entries.len() {
            Some(&self.entries[self.cursor])
        } else if self.tail_cursor < self.tail_entries.len() {
            Some(&self.tail_entries[self.tail_cursor].entry)
        } else {
            None
        }
    }

    pub fn extra_code(&self) -> Option<&[SyllableId]> {
        if self.cursor < self.entries.len() {
            None
        } else if self.tail_cursor < self.tail_entries.len() {
            Some(&self.tail_entries[self.tail_cursor].extra_code)
        } else {
            None
        }
    }

    pub fn credibility(&self) -> f64 {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use crate::dict_entry::ShortDictEntry;

    #[test]
    fn test_build_and_query_single() {
        let mut vocabulary: BTreeMap<Code, ShortDictEntryList> = BTreeMap::new();
        let syllabary = vec!["ni".to_string(), "hao".to_string()];

        let mut entries = ShortDictEntryList::new();
        entries.push(Arc::new(ShortDictEntry::new("你", Code::from_slice(&[0]), 1000.0)));
        vocabulary.insert(Code::from_slice(&[0]), entries);

        let table = Table::build(&syllabary, &vocabulary);
        let accessor = table.query_words(0);
        assert!(!accessor.is_exhausted());
        assert_eq!(accessor.remaining(), 1);
    }

    #[test]
    fn test_build_and_query_multi() {
        let mut vocabulary: BTreeMap<Code, ShortDictEntryList> = BTreeMap::new();
        let syllabary = vec!["ni".to_string(), "hao".to_string()];

        let mut entries = ShortDictEntryList::new();
        entries.push(Arc::new(ShortDictEntry::new("你好", Code::from_slice(&[0, 1]), 500.0)));
        vocabulary.insert(Code::from_slice(&[0, 1]), entries);

        let table = Table::build(&syllabary, &vocabulary);
        let accessor = table.query_phrases(&Code::from_slice(&[0, 1]));
        assert!(!accessor.is_exhausted());
    }
}

/// Follow `extra` syllables through the graph starting at `start`.
/// Returns the resulting end position, if exactly that path exists.
fn match_extra_code(
    graph: &SyllableGraph,
    start: usize,
    extra: &[SyllableId],
) -> Option<usize> {
    if extra.is_empty() {
        return Some(start);
    }
    let mut positions = vec![start];
    for &syllable in extra {
        let mut next_positions = Vec::new();
        for pos in positions {
            let Some(edges) = graph.edges.get(&pos) else {
                continue;
            };
            for (&end, spellings) in edges {
                if spellings.contains_key(&syllable) {
                    next_positions.push(end);
                }
            }
        }
        if next_positions.is_empty() {
            return None;
        }
        positions = next_positions;
    }
    positions.into_iter().max()
}
