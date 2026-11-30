//! Table: hierarchical index mapping syllable ID sequences to word entries.
//!
//! Runtime tables are **memory mapped**: the binary file is laid out as
//! offset-based flat arrays so queries read directly from the mapping instead
//! of rebuilding hundreds of thousands of `Vec`s. That keeps the engine's RSS
//! close to the file size (and shared with the page cache) instead of ~9x it.
//!
//! File layout (all integers little-endian):
//!
//! ```text
//! header  : magic[8]="YSTABLE2", u32 version, u32 num_syllables,
//!           u32 num_entries, u32 syllabary_pool, u32 strings_pool,
//!           u32 heads_off, u32 file_size, reserved[32]
//! pool    : u32 count, u32 data_off, u32 data_len, u32 offsets[count],
//!           then the concatenated UTF-8 blob
//! heads   : [head; num_syllables] where head = { u32 entries_off, u32 phrase_off }
//! entries : u32 count, [ { u32 text_id, f32 weight }; count ]
//! phrase  : u32 tag (1=trunk, 2=tail), u32 count,
//!           trunk: [ { i32 key, u32 entries_off, u32 phrase_off }; count ]
//!           tail : [ { u32 extra_len, u32 extra_off, u32 text_id, f32 weight }; count ]
//! ```
//!
//! A zero offset means "absent". `Table::build` produces the same layout in
//! memory, so building, saving and mapped querying share one code path.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;
use std::sync::Arc;

use memmap2::Mmap;

use crate::dict_entry::ShortDictEntryList;
use crate::string_table::StringTable;
use crate::syllable_graph::SyllableGraph;
use crate::syllable_id::{Code, SyllableId, INDEX_CODE_MAX_LENGTH};

const MAGIC: &[u8; 8] = b"YSTABLE2";
const VERSION: u32 = 2;
const HEADER_SIZE: usize = 64;

const HEAD_ENTRIES: usize = 0;
const HEAD_PHRASE: usize = 4;
const HEAD_SIZE: usize = 8;

const TAG_TRUNK: u32 = 1;
const TAG_TAIL: u32 = 2;

// ── Builder-side types ───────────────────────────────────────────────

/// A table entry: text_id (index into the string pool) + weight.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Entry {
    pub text_id: u32,
    pub weight: f32,
}

impl Entry {
    pub fn new(text_id: u32, weight: f32) -> Self {
        Entry { text_id, weight }
    }
}

/// An entry with extra code (for phrases longer than the index length).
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

/// PhraseIndex: union of TrunkIndex (levels 2-3) or TailIndex (level 4+).
#[derive(Debug, Clone)]
pub enum PhraseIndex {
    Trunk(Vec<TrunkIndexNode>),
    Tail(Vec<LongEntry>),
}

/// The complete builder-side index.
pub type Index = Vec<HeadIndexNode>;

// ── Backing storage ──────────────────────────────────────────────────

#[derive(Clone)]
enum Backing {
    /// Built in memory (deploy / tests).
    Owned(Arc<Vec<u8>>),
    /// Loaded from disk; never copied.
    Mapped(Arc<Mmap>),
}

impl Backing {
    fn bytes(&self) -> &[u8] {
        match self {
            Backing::Owned(v) => v.as_slice(),
            Backing::Mapped(m) => m.as_ref(),
        }
    }
}

/// The table used at runtime. Cloning is cheap (one `Arc` bump).
#[derive(Clone)]
pub struct Table {
    data: Arc<Backing>,
    num_syllables: usize,
    num_entries: usize,
    /// Syllable id → syllable text. Shared so cloning a `Table` into a
    /// `TableAccessor` is refcount-only: queries create thousands of
    /// accessors and a deep clone of this vector dominated lookup time.
    syllabary: Arc<Vec<String>>,
    syllabary_pool: u32,
    strings_pool: u32,
    heads_off: u32,
}

impl fmt::Debug for Table {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Table")
            .field("bytes", &self.data.bytes().len())
            .field("num_syllables", &self.num_syllables)
            .field("num_entries", &self.num_entries)
            .finish()
    }
}

// ── Little-endian scalar access ──────────────────────────────────────

#[inline]
fn read_u32(bytes: &[u8], off: usize) -> Option<u32> {
    let slice = bytes.get(off..off + 4)?;
    Some(u32::from_le_bytes(slice.try_into().ok()?))
}

#[inline]
fn read_i32(bytes: &[u8], off: usize) -> Option<i32> {
    let slice = bytes.get(off..off + 4)?;
    Some(i32::from_le_bytes(slice.try_into().ok()?))
}

#[inline]
fn read_f32(bytes: &[u8], off: usize) -> Option<f32> {
    let slice = bytes.get(off..off + 4)?;
    Some(f32::from_le_bytes(slice.try_into().ok()?))
}

// ── Serialization ────────────────────────────────────────────────────

struct Blob {
    buf: Vec<u8>,
}

impl Blob {
    fn new() -> Self {
        Blob {
            buf: vec![0u8; HEADER_SIZE],
        }
    }

    fn len(&self) -> usize {
        self.buf.len()
    }

    fn align4(&mut self) {
        while self.buf.len() % 4 != 0 {
            self.buf.push(0);
        }
    }

    fn alloc(&mut self, size: usize) -> u32 {
        self.align4();
        let off = self.buf.len() as u32;
        self.buf.resize(off as usize + size, 0);
        off
    }

    fn put_u32(&mut self, off: usize, value: u32) {
        self.buf[off..off + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn put_i32(&mut self, off: usize, value: i32) {
        self.buf[off..off + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn put_f32(&mut self, off: usize, value: f32) {
        self.buf[off..off + 4].copy_from_slice(&value.to_le_bytes());
    }

    /// Write a string pool and return its offset.
    fn write_pool(&mut self, strings: &[String]) -> u32 {
        let data_len: usize = strings.iter().map(|s| s.len()).sum();
        let block_off = self.alloc(12 + 4 * strings.len());
        let data_off = if data_len > 0 {
            self.alloc(data_len)
        } else {
            0
        };

        let mut cursor = data_off as usize;
        for (i, s) in strings.iter().enumerate() {
            let relative = cursor - data_off as usize;
            self.put_u32(block_off as usize + 12 + 4 * i, relative as u32);
            if !s.is_empty() {
                self.buf[cursor..cursor + s.len()].copy_from_slice(s.as_bytes());
            }
            cursor += s.len();
        }

        self.put_u32(block_off as usize, strings.len() as u32);
        self.put_u32(block_off as usize + 4, data_off);
        self.put_u32(block_off as usize + 8, data_len as u32);
        block_off
    }

    fn write_entries(&mut self, entries: &[Entry]) -> u32 {
        if entries.is_empty() {
            return 0;
        }
        let off = self.alloc(4 + 8 * entries.len());
        let base = off as usize;
        self.put_u32(base, entries.len() as u32);
        for (i, entry) in entries.iter().enumerate() {
            self.put_u32(base + 4 + 8 * i, entry.text_id);
            self.put_f32(base + 8 + 8 * i, entry.weight);
        }
        off
    }

    fn write_phrase(&mut self, phrase: &PhraseIndex) -> u32 {
        match phrase {
            PhraseIndex::Trunk(nodes) => {
                // Children first: offsets are absolute and independent.
                let children: Vec<(i32, u32, u32)> = nodes
                    .iter()
                    .map(|node| {
                        let entries = self.write_entries(&node.entries);
                        let next = node
                            .next_level
                            .as_ref()
                            .map(|next| self.write_phrase(next))
                            .unwrap_or(0);
                        (node.key, entries, next)
                    })
                    .collect();

                let off = self.alloc(8 + 12 * children.len());
                let base = off as usize;
                self.put_u32(base, TAG_TRUNK);
                self.put_u32(base + 4, children.len() as u32);
                for (i, (key, entries, next)) in children.iter().enumerate() {
                    let node = base + 8 + 12 * i;
                    self.put_i32(node, *key);
                    self.put_u32(node + 4, *entries);
                    self.put_u32(node + 8, *next);
                }
                off
            }
            PhraseIndex::Tail(entries) => {
                let children: Vec<(u32, u32, u32, f32)> = entries
                    .iter()
                    .map(|long| {
                        let extra = if long.extra_code.is_empty() {
                            0
                        } else {
                            let off = self.alloc(4 * long.extra_code.len());
                            for (i, code) in long.extra_code.iter().enumerate() {
                                self.put_i32(off as usize + 4 * i, *code);
                            }
                            off
                        };
                        (
                            long.extra_code.len() as u32,
                            extra,
                            long.entry.text_id,
                            long.entry.weight,
                        )
                    })
                    .collect();

                let off = self.alloc(8 + 16 * children.len());
                let base = off as usize;
                self.put_u32(base, TAG_TAIL);
                self.put_u32(base + 4, children.len() as u32);
                for (i, (extra_len, extra_off, text_id, weight)) in children.iter().enumerate() {
                    let node = base + 8 + 16 * i;
                    self.put_u32(node, *extra_len);
                    self.put_u32(node + 4, *extra_off);
                    self.put_u32(node + 8, *text_id);
                    self.put_f32(node + 12, *weight);
                }
                off
            }
        }
    }

    fn patch_header(
        &mut self,
        num_syllables: u32,
        num_entries: u32,
        syllabary_pool: u32,
        strings_pool: u32,
        heads_off: u32,
    ) {
        let file_size = self.buf.len() as u32;
        self.buf[0..8].copy_from_slice(MAGIC);
        self.put_u32(8, VERSION);
        self.put_u32(12, num_syllables);
        self.put_u32(16, num_entries);
        self.put_u32(20, syllabary_pool);
        self.put_u32(24, strings_pool);
        self.put_u32(28, heads_off);
        self.put_u32(32, file_size);
    }
}

// ── Runtime queries ──────────────────────────────────────────────────

impl Table {
    pub fn new() -> Self {
        Self::from_parts(Vec::new(), Vec::new(), &Vec::new(), 0)
    }

    /// Build a table from the in-memory index produced by the deployer.
    pub fn build(syllabary: &[String], vocabulary: &BTreeMap<Code, ShortDictEntryList>) -> Self {
        let num_syllables = syllabary.len();
        let mut index: Index = (0..num_syllables).map(|_| HeadIndexNode::new()).collect();
        let mut string_table = StringTable::new();
        let mut num_entries = 0;

        for (code, entries) in vocabulary {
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
                    head,
                    trunk_part,
                    tail_part,
                    entries,
                    &mut string_table,
                    &mut num_entries,
                );
            }
        }

        let strings = string_table.strings().to_vec();
        Self::from_parts(syllabary.to_vec(), strings, &index, num_entries)
    }

    fn from_parts(
        syllabary: Vec<String>,
        strings: Vec<String>,
        index: &Index,
        num_entries: usize,
    ) -> Self {
        let mut blob = Blob::new();
        let syllabary_pool = blob.write_pool(&syllabary);
        let strings_pool = blob.write_pool(&strings);

        let heads_off = blob.alloc(HEAD_SIZE * index.len());
        for (i, head) in index.iter().enumerate() {
            let entries_off = blob.write_entries(&head.entries);
            let phrase_off = head
                .next_level
                .as_ref()
                .map(|phrase| blob.write_phrase(phrase))
                .unwrap_or(0);
            let at = heads_off as usize + HEAD_SIZE * i;
            blob.put_u32(at + HEAD_ENTRIES, entries_off);
            blob.put_u32(at + HEAD_PHRASE, phrase_off);
        }

        blob.patch_header(
            syllabary.len() as u32,
            num_entries as u32,
            syllabary_pool,
            strings_pool,
            heads_off,
        );

        Table {
            data: Arc::new(Backing::Owned(Arc::new(blob.buf))),
            num_syllables: syllabary.len(),
            num_entries,
            syllabary: Arc::new(syllabary),
            syllabary_pool,
            strings_pool,
            heads_off,
        }
    }

    /// Load a table by mapping the file read-only.
    pub fn load(path: &Path) -> Result<Self, String> {
        let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        // SAFETY: the file is only read; no other process is expected to
        // truncate or rewrite it while the engine is running.
        let mmap = unsafe { Mmap::map(&file) }.map_err(|e| e.to_string())?;
        Self::from_backing(Backing::Mapped(Arc::new(mmap)))
    }

    fn from_backing(backing: Backing) -> Result<Self, String> {
        let bytes = backing.bytes();
        if bytes.len() < HEADER_SIZE {
            return Err("table file too short".into());
        }
        if &bytes[0..8] != MAGIC {
            return Err("bad table magic".into());
        }
        let version = read_u32(bytes, 8).ok_or("bad table header")?;
        if version != VERSION {
            return Err(format!("unsupported table version {version}"));
        }
        let num_syllables = read_u32(bytes, 12).ok_or("bad table header")? as usize;
        let num_entries = read_u32(bytes, 16).ok_or("bad table header")? as usize;
        let syllabary_pool = read_u32(bytes, 20).ok_or("bad table header")?;
        let strings_pool = read_u32(bytes, 24).ok_or("bad table header")?;
        let heads_off = read_u32(bytes, 28).ok_or("bad table header")?;
        let file_size = read_u32(bytes, 32).ok_or("bad table header")? as usize;

        if file_size > bytes.len() {
            return Err("truncated table file".into());
        }
        let heads_size = num_syllables
            .checked_mul(HEAD_SIZE)
            .ok_or("bad table header")?;
        if heads_off as usize + heads_size > bytes.len() {
            return Err("table heads out of range".into());
        }

        let mut table = Table {
            data: Arc::new(backing),
            num_syllables,
            num_entries,
            syllabary: Arc::new(Vec::new()),
            syllabary_pool,
            strings_pool,
            heads_off,
        };
        table.syllabary = Arc::new(
            (0..num_syllables)
                .filter_map(|id| {
                    table
                        .pool_string(syllabary_pool, id as u32)
                        .map(str::to_owned)
                })
                .collect(),
        );
        table.num_syllables = table.syllabary.len();
        Ok(table)
    }

    /// Raw bytes of the table (used by `save_table`).
    pub fn bytes(&self) -> &[u8] {
        self.data.bytes()
    }

    fn bytes_ref(&self) -> &[u8] {
        self.data.bytes()
    }

    // ── Low-level views ─────────────────────────────────────────────

    fn pool_string(&self, pool: u32, id: u32) -> Option<&str> {
        let bytes = self.bytes_ref();
        let base = pool as usize;
        let count = read_u32(bytes, base)?;
        if id >= count {
            return None;
        }
        let data_off = read_u32(bytes, base + 4)? as usize;
        let data_len = read_u32(bytes, base + 8)? as usize;
        let start = read_u32(bytes, base + 12 + 4 * id as usize)? as usize;
        let end = if id + 1 < count {
            read_u32(bytes, base + 12 + 4 * (id as usize + 1))? as usize
        } else {
            data_len
        };
        if start > end || end > data_len {
            return None;
        }
        std::str::from_utf8(bytes.get(data_off + start..data_off + end)?).ok()
    }

    fn head(&self, syllable_id: SyllableId) -> Option<(u32, u32)> {
        if syllable_id < 0 || syllable_id as usize >= self.num_syllables {
            return None;
        }
        let at = self.heads_off as usize + HEAD_SIZE * syllable_id as usize;
        Some((
            read_u32(self.bytes_ref(), at + HEAD_ENTRIES)?,
            read_u32(self.bytes_ref(), at + HEAD_PHRASE)?,
        ))
    }

    fn phrase_tag(&self, off: u32) -> Option<u32> {
        read_u32(self.bytes_ref(), off as usize)
    }

    fn entry_count(&self, off: u32) -> usize {
        if off == 0 {
            return 0;
        }
        read_u32(self.bytes_ref(), off as usize).unwrap_or(0) as usize
    }

    fn entry_at(&self, off: u32, index: usize) -> Option<Entry> {
        let at = off as usize + 4 + 8 * index;
        let text_id = read_u32(self.bytes_ref(), at)?;
        let weight = read_f32(self.bytes_ref(), at + 4)?;
        Some(Entry::new(text_id, weight))
    }

    /// (count, offset of the first trunk node)
    fn trunk_array(&self, phrase_off: u32) -> Option<(usize, usize)> {
        let bytes = self.bytes_ref();
        if self.phrase_tag(phrase_off)? != TAG_TRUNK {
            return None;
        }
        let count = read_u32(bytes, phrase_off as usize + 4)? as usize;
        Some((count, phrase_off as usize + 8))
    }

    /// (key, entries_off, phrase_off)
    fn trunk_node(&self, array_off: usize, index: usize, count: usize) -> Option<(i32, u32, u32)> {
        if index >= count {
            return None;
        }
        let bytes = self.bytes_ref();
        let at = array_off + 12 * index;
        Some((
            read_i32(bytes, at)?,
            read_u32(bytes, at + 4)?,
            read_u32(bytes, at + 8)?,
        ))
    }

    fn find_trunk_node(&self, phrase_off: u32, key: SyllableId) -> Option<(u32, u32)> {
        let (count, array_off) = self.trunk_array(phrase_off)?;
        for i in 0..count {
            let (node_key, entries_off, next_off) = self.trunk_node(array_off, i, count)?;
            if node_key == key {
                return Some((entries_off, next_off));
            }
        }
        None
    }

    /// (count, offset of the first tail entry)
    fn tail_array(&self, phrase_off: u32) -> Option<(usize, usize)> {
        let bytes = self.bytes_ref();
        if self.phrase_tag(phrase_off)? != TAG_TAIL {
            return None;
        }
        let count = read_u32(bytes, phrase_off as usize + 4)? as usize;
        Some((count, phrase_off as usize + 8))
    }

    /// (extra_code, text_id, weight)
    fn tail_entry(
        &self,
        array_off: usize,
        index: usize,
        count: usize,
    ) -> Option<(Vec<SyllableId>, u32, f32)> {
        if index >= count {
            return None;
        }
        let bytes = self.bytes_ref();
        let at = array_off + 16 * index;
        let extra_len = read_u32(bytes, at)? as usize;
        let extra_off = read_u32(bytes, at + 4)? as usize;
        let text_id = read_u32(bytes, at + 8)?;
        let weight = read_f32(bytes, at + 12)?;
        let mut extra = Vec::with_capacity(extra_len);
        for i in 0..extra_len {
            extra.push(read_i32(bytes, extra_off + 4 * i)?);
        }
        Some((extra, text_id, weight))
    }

    // ── Public queries ──────────────────────────────────────────────

    pub fn query_words(&self, syllable_id: SyllableId) -> TableAccessor {
        let Some((entries_off, _)) = self.head(syllable_id) else {
            return TableAccessor::empty();
        };
        TableAccessor::new(
            Code::from_slice(&[syllable_id]),
            self.clone(),
            entries_off,
            None,
        )
    }

    pub fn query_phrases(&self, code: &Code) -> TableAccessor {
        let code_vec = code.to_vec();
        let Some(&first) = code_vec.first() else {
            return TableAccessor::empty();
        };
        let Some((_, head_phrase)) = self.head(first) else {
            return TableAccessor::empty();
        };
        if code_vec.len() == 1 {
            return self.query_words(first);
        }
        if head_phrase == 0 {
            return TableAccessor::empty();
        }

        // Older builds could theoretically put a Tail directly at the head;
        // treat that like "entries only".
        if self.phrase_tag(head_phrase) == Some(TAG_TAIL) {
            return TableAccessor::new(code.clone(), self.clone(), 0, Some(head_phrase));
        }

        let Some((entries_off, next_off)) = self.find_trunk_node(head_phrase, code_vec[1]) else {
            return TableAccessor::empty();
        };
        if code_vec.len() == 2 {
            return TableAccessor::new(code.clone(), self.clone(), entries_off, tail_of(next_off));
        }

        // Level 3: exactly one more trunk level is supported here, matching
        // the builder's `INDEX_CODE_MAX_LENGTH`.
        if next_off == 0 || self.phrase_tag(next_off) != Some(TAG_TRUNK) {
            return TableAccessor::empty();
        }
        let Some((entries_off, next_off)) = self.find_trunk_node(next_off, code_vec[2]) else {
            return TableAccessor::empty();
        };
        TableAccessor::new(code.clone(), self.clone(), entries_off, tail_of(next_off))
    }

    pub fn query(
        &self,
        syllable_graph: &SyllableGraph,
        start_pos: usize,
    ) -> BTreeMap<usize, Vec<TableAccessor>> {
        let mut result: BTreeMap<usize, Vec<TableAccessor>> = BTreeMap::new();

        if let Some(edges) = syllable_graph.edges.get(&start_pos) {
            for (&end_pos, spellings) in edges {
                for (&syllable_id, props) in spellings {
                    let credibility = props.credibility;
                    let accessor = self.query_words(syllable_id).with_credibility(credibility);
                    if !accessor.is_exhausted() {
                        result.entry(end_pos).or_default().push(accessor);
                    }
                    self.query_multi_syllable(
                        syllable_graph,
                        start_pos,
                        end_pos,
                        syllable_id,
                        credibility,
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
        first_credibility: f64,
        result: &mut BTreeMap<usize, Vec<TableAccessor>>,
    ) {
        let Some((_, phrase_off)) = self.head(first_syllable) else {
            return;
        };
        if phrase_off == 0 || self.phrase_tag(phrase_off) != Some(TAG_TRUNK) {
            return;
        }

        let mut stack: Vec<(usize, u32, Code, f64)> = vec![(
            current_pos,
            phrase_off,
            Code::from_slice(&[first_syllable]),
            first_credibility,
        )];

        while let Some((pos, nodes_off, code, credibility)) = stack.pop() {
            let Some(edges) = syllable_graph.edges.get(&pos) else {
                continue;
            };
            for (&end, spellings) in edges {
                for (&syllable, props) in spellings {
                    let next_credibility = credibility + props.credibility;
                    let Some((entries_off, next_off)) = self.find_trunk_node(nodes_off, syllable)
                    else {
                        continue;
                    };

                    let mut full_code = code.clone();
                    full_code.push(syllable);

                    if entries_off != 0 {
                        let accessor = TableAccessor::new(
                            full_code.clone(),
                            self.clone(),
                            entries_off,
                            tail_of(next_off),
                        )
                        .with_credibility(next_credibility);
                        if !accessor.is_exhausted() {
                            result.entry(end).or_default().push(accessor);
                        }
                    }

                    if next_off == 0 {
                        continue;
                    }
                    match self.phrase_tag(next_off) {
                        Some(TAG_TRUNK) => stack.push((end, next_off, full_code, next_credibility)),
                        Some(TAG_TAIL) => {
                            if let Some((tail_count, tail_off)) = self.tail_array(next_off) {
                                for i in 0..tail_count {
                                    let Some((extra, _text_id, _weight)) =
                                        self.tail_entry(tail_off, i, tail_count)
                                    else {
                                        continue;
                                    };
                                    let Some(final_end) =
                                        match_extra_code(syllable_graph, end, &extra)
                                    else {
                                        continue;
                                    };
                                    let mut tail_code = full_code.clone();
                                    for sid in &extra {
                                        tail_code.push(*sid);
                                    }
                                    let accessor = TableAccessor::new_tail(
                                        tail_code,
                                        self.clone(),
                                        next_off,
                                        i,
                                        i + 1,
                                    )
                                    .with_credibility(next_credibility);
                                    if !accessor.is_exhausted() {
                                        result.entry(final_end).or_default().push(accessor);
                                    }
                                }
                            }
                        }
                        _ => {}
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
        self.pool_string(self.strings_pool, text_id)
    }

    pub fn get_syllabary(&self) -> &[String] {
        &self.syllabary
    }

    // ── Builder helpers (mono-morphized into from_parts) ────────────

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
        let nodes = match head
            .next_level
            .get_or_insert_with(|| PhraseIndex::Trunk(Vec::new()))
        {
            PhraseIndex::Trunk(nodes) => nodes,
            PhraseIndex::Tail(_) => return,
        };
        Self::add_to_trunk_nodes(nodes, tail, 0, entries, string_table, num_entries);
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

        let idx = match nodes.iter().position(|n| n.key == syllable_id) {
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
            match node
                .next_level
                .get_or_insert_with(|| PhraseIndex::Trunk(Vec::new()))
            {
                PhraseIndex::Trunk(next_nodes) => Self::add_to_trunk_nodes(
                    next_nodes,
                    tail,
                    depth + 1,
                    entries,
                    string_table,
                    num_entries,
                ),
                PhraseIndex::Tail(_) => {}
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
        let mut nodes = match head
            .next_level
            .get_or_insert_with(|| PhraseIndex::Trunk(Vec::new()))
        {
            PhraseIndex::Trunk(nodes) => nodes,
            PhraseIndex::Tail(_) => return,
        };

        for (depth, &syllable_id) in trunk_part.iter().enumerate() {
            let is_last = depth == trunk_part.len() - 1;
            let idx = match nodes.iter().position(|n| n.key == syllable_id) {
                Some(i) => i,
                None => {
                    nodes.push(TrunkIndexNode::new(syllable_id));
                    nodes.len() - 1
                }
            };
            let node = &mut nodes[idx];

            if is_last {
                let tail = match node
                    .next_level
                    .get_or_insert_with(|| PhraseIndex::Tail(Vec::new()))
                {
                    PhraseIndex::Tail(tail) => tail,
                    PhraseIndex::Trunk(_) => return,
                };
                for entry in entries {
                    let text_id = string_table.add(&entry.text);
                    tail.push(LongEntry::new(
                        tail_part.to_vec(),
                        text_id,
                        entry.weight as f32,
                    ));
                    *num_entries += 1;
                }
                return;
            }

            nodes = match node
                .next_level
                .get_or_insert_with(|| PhraseIndex::Trunk(Vec::new()))
            {
                PhraseIndex::Trunk(next_nodes) => next_nodes,
                PhraseIndex::Tail(_) => return,
            };
        }
    }
}

impl Default for Table {
    fn default() -> Self {
        Self::new()
    }
}

fn tail_of(phrase_off: u32) -> Option<u32> {
    (phrase_off != 0).then_some(phrase_off)
}

// ── Accessor ─────────────────────────────────────────────────────────

/// Cursor over the entries of one table node, reading straight from the
/// (possibly mmapped) table bytes.
#[derive(Debug, Clone)]
pub struct TableAccessor {
    pub index_code: Code,
    table: Table,
    entries_off: u32,
    entries_len: usize,
    cursor: usize,
    tail_off: u32,
    tail_first: usize,
    tail_end: usize,
    tail_cursor: usize,
    exhausted: bool,
    credibility: f64,
}

impl TableAccessor {
    pub fn empty() -> Self {
        TableAccessor {
            index_code: Code::new(),
            table: Table::new(),
            entries_off: 0,
            entries_len: 0,
            cursor: 0,
            tail_off: 0,
            tail_first: 0,
            tail_end: 0,
            tail_cursor: 0,
            exhausted: true,
            credibility: 0.0,
        }
    }

    fn new(code: Code, table: Table, entries_off: u32, tail: Option<u32>) -> Self {
        let entries_len = table.entry_count(entries_off);
        let (tail_off, tail_first, tail_end) = match tail {
            Some(off) if table.phrase_tag(off) == Some(TAG_TAIL) => {
                let count = table.tail_array(off).map(|(c, _)| c).unwrap_or(0);
                (off, 0, count)
            }
            _ => (0, 0, 0),
        };
        let tail_len = tail_end.saturating_sub(tail_first);
        let exhausted = entries_len == 0 && tail_len == 0;
        TableAccessor {
            index_code: code,
            table,
            entries_off,
            entries_len,
            cursor: 0,
            tail_off,
            tail_first,
            tail_end,
            tail_cursor: tail_first,
            exhausted,
            credibility: 0.0,
        }
    }

    fn new_tail(code: Code, table: Table, phrase_off: u32, first: usize, end: usize) -> Self {
        let count = table.tail_array(phrase_off).map(|(c, _)| c).unwrap_or(0);
        let end = end.min(count);
        let exhausted = first >= end;
        TableAccessor {
            index_code: code,
            table,
            entries_off: 0,
            entries_len: 0,
            cursor: 0,
            tail_off: phrase_off,
            tail_first: first,
            tail_end: end,
            tail_cursor: first,
            exhausted,
            credibility: 0.0,
        }
    }

    pub fn next(&mut self) -> bool {
        if self.exhausted {
            return false;
        }
        if self.cursor < self.entries_len {
            self.cursor += 1;
            if self.cursor < self.entries_len {
                return true;
            }
            if self.tail_cursor < self.tail_end {
                return true;
            }
            self.exhausted = true;
            return false;
        }
        self.tail_cursor += 1;
        if self.tail_cursor < self.tail_end {
            return true;
        }
        self.exhausted = true;
        false
    }

    pub fn is_exhausted(&self) -> bool {
        self.exhausted
    }

    /// Number of entries whose code is exactly `index_code` (no extra code).
    ///
    /// Entries past this one are phrases longer than the indexed code; they
    /// only belong to a span if their extra code can be matched against the
    /// syllable graph (see `match_extra_code`).
    pub fn entry_count(&self) -> usize {
        self.entries_len
    }

    pub fn remaining(&self) -> usize {
        let entries = self.entries_len.saturating_sub(self.cursor);
        let tails = if self.cursor < self.entries_len {
            self.tail_end.saturating_sub(self.tail_first)
        } else {
            self.tail_end.saturating_sub(self.tail_cursor)
        };
        entries + tails
    }

    pub fn entry(&self) -> Option<Entry> {
        if self.cursor < self.entries_len {
            self.table.entry_at(self.entries_off, self.cursor)
        } else if self.tail_cursor < self.tail_end {
            let (_, array_off) = self.table.tail_array(self.tail_off)?;
            let (_, text_id, weight) =
                self.table
                    .tail_entry(array_off, self.tail_cursor, self.tail_end)?;
            Some(Entry::new(text_id, weight))
        } else {
            None
        }
    }

    pub fn extra_code(&self) -> Option<Vec<SyllableId>> {
        if self.cursor < self.entries_len || self.tail_cursor >= self.tail_end {
            return None;
        }
        let (count, array_off) = self.table.tail_array(self.tail_off)?;
        let (extra, _, _) = self.table.tail_entry(array_off, self.tail_cursor, count)?;
        Some(extra)
    }

    pub fn credibility(&self) -> f64 {
        self.credibility
    }

    fn with_credibility(mut self, credibility: f64) -> Self {
        self.credibility = credibility;
        self
    }
}

/// Follow `extra` syllables through the graph starting at `start`.
fn match_extra_code(graph: &SyllableGraph, start: usize, extra: &[SyllableId]) -> Option<usize> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dict_entry::ShortDictEntry;
    use std::sync::Arc;

    #[test]
    fn test_build_and_query_single() {
        let mut vocabulary: BTreeMap<Code, ShortDictEntryList> = BTreeMap::new();
        let syllabary = vec!["ni".to_string(), "hao".to_string()];

        let mut entries = ShortDictEntryList::new();
        entries.push(Arc::new(ShortDictEntry::new(
            "你",
            Code::from_slice(&[0]),
            1000.0,
        )));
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
        entries.push(Arc::new(ShortDictEntry::new(
            "你好",
            Code::from_slice(&[0, 1]),
            500.0,
        )));
        vocabulary.insert(Code::from_slice(&[0, 1]), entries);

        let table = Table::build(&syllabary, &vocabulary);
        let accessor = table.query_phrases(&Code::from_slice(&[0, 1]));
        assert!(!accessor.is_exhausted());
    }

    #[test]
    fn test_accessor_iterates_entries_and_tail() {
        let mut vocabulary: BTreeMap<Code, ShortDictEntryList> = BTreeMap::new();
        let syllabary: Vec<String> = ["a", "b", "c", "d"].iter().map(|s| s.to_string()).collect();

        let mut short = ShortDictEntryList::new();
        short.push(Arc::new(ShortDictEntry::new(
            "ab",
            Code::from_slice(&[0, 1]),
            10.0,
        )));
        short.push(Arc::new(ShortDictEntry::new(
            "ab2",
            Code::from_slice(&[0, 1]),
            9.0,
        )));
        vocabulary.insert(Code::from_slice(&[0, 1]), short);

        let mut long = ShortDictEntryList::new();
        long.push(Arc::new(ShortDictEntry::new(
            "abcd",
            Code::from_slice(&[0, 1, 2, 3]),
            1.0,
        )));
        vocabulary.insert(Code::from_slice(&[0, 1, 2, 3]), long);

        let table = Table::build(&syllabary, &vocabulary);
        let mut accessor = table.query_phrases(&Code::from_slice(&[0, 1]));
        let mut texts = Vec::new();
        loop {
            if let Some(entry) = accessor.entry() {
                texts.push(table.get_entry_text(entry.text_id).unwrap().to_string());
            }
            if !accessor.next() {
                break;
            }
        }
        assert_eq!(texts, vec!["ab".to_string(), "ab2".to_string()]);

        // The 4-syllable word is reachable through the tail index.
        let tail = table.query_phrases(&Code::from_slice(&[0, 1, 2, 3]));
        let entry = tail.entry().expect("tail entry");
        assert_eq!(table.get_entry_text(entry.text_id).unwrap(), "abcd");
    }
}
