use parking_lot::RwLock as SyncRefCell;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use crate::dict_entry::{DictEntry, DictEntryFilter, ShortDictEntryList};
use crate::syllable_id::{Code, INDEX_CODE_MAX_LENGTH};

/// A page in the vocabulary, containing entries for one code prefix.
#[derive(Debug, Clone, Default)]
pub struct VocabularyPage {
    pub entries: ShortDictEntryList,
    pub next_level: Option<Box<Vocabulary>>,
}

/// A multi-level vocabulary mapping Code → ShortDictEntryList.
#[derive(Debug, Clone, Default)]
pub struct Vocabulary {
    pages: BTreeMap<i32, VocabularyPage>,
}

impl Vocabulary {
    pub fn new() -> Self {
        Vocabulary {
            pages: BTreeMap::new(),
        }
    }

    pub fn locate_entries(&mut self, code: &Code) -> Option<&mut ShortDictEntryList> {
        if code.is_empty() {
            return None;
        }

        let mut current = self;
        let len = code.len();

        for (depth, &syllable_id) in code.iter().enumerate() {
            let is_last = depth == len - 1;
            let page = current.pages.entry(syllable_id).or_default();

            if is_last {
                return Some(&mut page.entries);
            }

            if page.next_level.is_none() {
                page.next_level = Some(Box::new(Vocabulary::new()));
            }
            current = page.next_level.as_mut().unwrap();
        }

        None
    }

    pub fn sort_homophones(&mut self) {
        for page in self.pages.values_mut() {
            page.entries.sort_by(|a, b| {
                b.weight
                    .partial_cmp(&a.weight)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            if let Some(ref mut next) = page.next_level {
                next.sort_homophones();
            }
        }
    }

    pub fn iter(&self) -> Vec<(Code, &ShortDictEntryList)> {
        let mut items = Vec::new();
        self.collect_items(Code::new(), &mut items);
        items
    }

    fn collect_items<'a>(&'a self, prefix: Code, items: &mut Vec<(Code, &'a ShortDictEntryList)>) {
        for (&syllable_id, page) in &self.pages {
            let mut code = prefix.clone();
            code.push(syllable_id);

            if !page.entries.is_empty() {
                items.push((code.clone(), &page.entries));
            }

            if let Some(ref next) = page.next_level {
                next.collect_items(code, items);
            }
        }
    }

    /// Flatten the vocabulary into `code → entries` for `Table::build`.
    ///
    /// Codes are kept at full length: `Table::build` splits anything longer
    /// than `INDEX_CODE_MAX_LENGTH` into a three-syllable trunk plus a tail of
    /// extra syllables. Truncating here instead would file a phrase such as
    /// 输入法匠 (shu ru fa jiang) under the code of "shu ru fa", so it would be
    /// offered as a candidate for input the user never typed, and the sentence
    /// composer could build text from it.
    pub fn collect_index_entries(&self) -> BTreeMap<Code, ShortDictEntryList> {
        let mut result: BTreeMap<Code, ShortDictEntryList> = BTreeMap::new();

        for (code, entries) in self.iter() {
            let entry_list = result.entry(code).or_default();
            for e in entries {
                entry_list.push(e.clone());
            }
        }

        result
    }
}

pub type DictEntryCollector = BTreeMap<usize, DictEntryIterator>;

/// Iterator over dict entries from multiple sources (tables).
pub struct DictEntryIterator {
    chunks: Vec<DictChunk>,
    chunk_index: std::sync::atomic::AtomicUsize,
    current_entry: SyncRefCell<Option<Arc<DictEntry>>>,
    filter: Option<DictEntryFilter>,
    entry_count: usize,
}

#[derive(Debug, Clone)]
pub struct DictChunk {
    pub entries: Vec<std::sync::Arc<DictEntry>>,
    pub cursor: usize,
    pub matching_code_size: usize,
    pub credibility: f64,
    pub quality_len: f64,
    pub remaining_code: String,
}

impl DictChunk {
    pub fn is_exact_match(&self) -> bool {
        self.matching_code_size == 0
    }
}

impl Clone for DictEntryIterator {
    fn clone(&self) -> Self {
        DictEntryIterator {
            chunks: self.chunks.clone(),
            chunk_index: AtomicUsize::new(self.chunk_index.load(Ordering::SeqCst)),
            current_entry: SyncRefCell::new(self.current_entry.read().clone()),
            filter: None,
            entry_count: self.entry_count,
        }
    }
}

impl std::fmt::Debug for DictEntryIterator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DictEntryIterator")
            .field("chunks", &self.chunks)
            .field(
                "chunk_index",
                &self.chunk_index.load(std::sync::atomic::Ordering::SeqCst),
            )
            .field("entry_count", &self.entry_count)
            .finish()
    }
}

impl DictEntryIterator {
    pub fn new() -> Self {
        DictEntryIterator {
            chunks: Vec::new(),
            chunk_index: AtomicUsize::new(0),
            current_entry: SyncRefCell::new(None),
            filter: None,
            entry_count: 0,
        }
    }

    pub fn add_chunk(&mut self, chunk: DictChunk) {
        let size = chunk.entries.len();
        self.chunks.push(chunk);
        self.entry_count += size;
    }

    pub fn is_exhausted(&self) -> bool {
        self.chunk_index.load(std::sync::atomic::Ordering::SeqCst) >= self.chunks.len()
    }

    pub fn entry_count(&self) -> usize {
        self.entry_count
    }

    pub fn set_filter(&mut self, filter: DictEntryFilter) {
        self.filter = Some(filter);
        while !self.is_exhausted() {
            let should_reject = {
                if let Some(ref entry) = *self.current_entry.read() {
                    !(self.filter.as_ref().unwrap())(entry)
                } else {
                    false
                }
            };
            if should_reject {
                *self.current_entry.write() = None;
                self.find_next_entry();
                continue;
            }
            break;
        }
    }

    pub fn peek(&self) -> Option<Arc<DictEntry>> {
        if self.current_entry.read().is_none() && !self.is_exhausted() {
            self.load_current();
        }
        self.current_entry.read().clone()
    }

    /// Like `peek`, but first elects the best chunk. Used by translators
    /// before taking the first candidate.
    pub fn peek_mut(&mut self) -> Option<Arc<DictEntry>> {
        if self.current_entry.get_mut().is_none() && !self.is_exhausted() {
            self.partial_sort();
            self.load_current();
        }
        self.current_entry.get_mut().clone()
    }

    pub fn next(&mut self) -> bool {
        *self.current_entry.write() = None;
        self.find_next_entry()
    }

    pub fn skip(&mut self, num: usize) -> bool {
        let mut remaining = num;
        while remaining > 0 {
            if self.is_exhausted() {
                return false;
            }
            let idx = self.chunk_index.load(std::sync::atomic::Ordering::SeqCst);
            let chunk = &mut self.chunks[idx];
            if chunk.cursor + remaining < chunk.entries.len() {
                chunk.cursor += remaining;
                return true;
            }
            remaining -= chunk.entries.len() - chunk.cursor;
            self.chunk_index.store(idx + 1, Ordering::SeqCst);
        }
        true
    }

    fn find_next_entry(&mut self) -> bool {
        if self.is_exhausted() {
            return false;
        }

        let idx = self.chunk_index.load(std::sync::atomic::Ordering::SeqCst);
        let chunk = &mut self.chunks[idx];
        chunk.cursor += 1;

        if chunk.cursor >= chunk.entries.len() {
            self.chunk_index.store(idx + 1, Ordering::SeqCst);
        }

        if self.is_exhausted() {
            return false;
        }

        self.partial_sort();
        self.load_current();

        if let Some(ref filter) = self.filter {
            let should_reject = {
                if let Some(ref entry) = *self.current_entry.read() {
                    !filter(entry)
                } else {
                    false
                }
            };
            if should_reject {
                *self.current_entry.write() = None;
                return self.find_next_entry();
            }
        }

        true
    }

    fn load_current(&self) {
        if self.is_exhausted() {
            return;
        }
        let idx = self.chunk_index.load(std::sync::atomic::Ordering::SeqCst);
        let chunk = &self.chunks[idx];
        if chunk.cursor < chunk.entries.len() {
            *self.current_entry.write() = Some(chunk.entries[chunk.cursor].clone());
        }
    }

    fn partial_sort(&mut self) {
        let ci = self.chunk_index.load(std::sync::atomic::Ordering::SeqCst);
        if ci >= self.chunks.len() {
            return;
        }
        let mut best_index = ci;
        for i in (ci + 1)..self.chunks.len() {
            let chunk = &self.chunks[i];
            if chunk.cursor >= chunk.entries.len() {
                continue;
            }
            let best_chunk = &self.chunks[best_index];
            if best_chunk.cursor >= best_chunk.entries.len() {
                best_index = i;
                continue;
            }
            let a = &best_chunk.entries[best_chunk.cursor];
            let b = &chunk.entries[chunk.cursor];
            if entry_score(b) > entry_score(a) {
                best_index = i;
            }
        }
        if best_index != ci {
            self.chunks.swap(ci, best_index);
            self.chunk_index.store(ci, Ordering::SeqCst); // reset after swap
        }
    }
}

fn entry_score(entry: &DictEntry) -> f64 {
    entry.weight.max(1.0).ln() + entry.quality_len
}

impl Default for DictEntryIterator {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dict_entry::ShortDictEntry;

    #[test]
    fn collect_index_entries_keeps_full_codes() {
        let mut vocabulary = Vocabulary::new();
        let long = Code::from_slice(&[1, 2, 3, 4]);
        vocabulary
            .locate_entries(&long)
            .unwrap()
            .push(Arc::new(ShortDictEntry::new(
                "输入法匠",
                long.clone(),
                100.0,
            )));

        let index = vocabulary.collect_index_entries();
        assert!(
            index.contains_key(&long),
            "phonetic codes longer than INDEX_CODE_MAX_LENGTH must be kept: \
             truncating them files the phrase under a shorter input"
        );
        assert!(
            !index.contains_key(&Code::from_slice(&[1, 2, 3])),
            "a long phrase must not appear under its three-syllable prefix"
        );
    }
}
