//! mojia-ime-core: Pinyin IME engine (librime-compatible architecture)
//!
//! Core data structures and engine for Chinese pinyin input method,
//! following librime's architecture:
//!
//! - Prism: double-array trie mapping input strings → syllable IDs
//! - Table: hierarchical index mapping syllable IDs → word entries
//! - Dictionary: combined Prism + Table query interface
//! - Syllabifier: builds syllable graph from input text
//! - ScriptTranslator: translates input segments to candidates
//! - DictCompiler: builds binary dictionary files from rime-ice .dict.yaml
//!
//! NOTE: this crate is a work-in-progress port of librime. A fair amount of
//! the machinery (schema switching, plugins, OpenCC, table/level db backends)
//! is not wired up yet, so the crate opts out of dead-code/lint noise for now.
//! The `ibis`-facing behavior is covered by tests in `tests/` and in
//! `mojia-ime-ibus`.
#![allow(
    dead_code,
    unused_imports,
    unused_variables,
    unused_mut,
    unused_assignments,
    unreachable_patterns
)]

// ── Core data type modules ────────────────────────────────────────────
mod candidate;
mod commit_history;
mod composition;
mod context;
pub mod filter;
mod key_event;
mod menu;
mod processor;
mod schema;
mod segmentation;
mod segmentor;
mod switches;
mod ticket;
mod translation;
mod translator;

// ── Top-level service & language ─────────────────────────────────────
mod language;
mod service;

// ── Infrastructure ───────────────────────────────────────────────────
pub mod deployer;
pub mod formatter;
pub mod messenger;
pub mod registry;
pub mod resource;
pub mod setup;
pub mod signature;
pub mod switcher;

// ── Config system ────────────────────────────────────────────────────
pub mod config;

// ── Lever (deployment + settings) ────────────────────────────────────
pub mod lever;

// ── Algo modules ─────────────────────────────────────────────────────
pub mod algo;

// ── Gear pipeline components ─────────────────────────────────────────
pub mod gear;

// ── User dictionary ──────────────────────────────────────────────────
pub mod dict;

// ── Internal modules ──────────────────────────────────────────────────
mod dict_compiler;
mod dict_entry;
mod dict_loader;
mod dict_settings;
mod entry_collector;
mod prism;
mod string_table;
mod syllabifier;
mod syllable_graph;
mod syllable_id;
mod table;
mod vocabulary;

// ── Key table ─────────────────────────────────────────────────────────
mod key_table;

// ── Old engine ────────────────────────────────────────────────────────
mod engine;

// ── Module system ──────────────────────────────────────────────────────
pub mod component;
mod core_module;
pub mod module;

// Re-export new types
pub use candidate::{Candidate, CandidateList, ShadowCandidate, UniquifiedCandidate};
pub use commit_history::{CommitHistory, CommitRecord};
pub use composition::{Composition, Preedit};
pub use context::Context;
pub use deployer::{Deployer, DeploymentTask};
pub use filter::FilterEnv;
pub use formatter::Formatter;
pub use key_event::{keys, KeyEvent, KeySequence, Modifier};
pub use language::Language;
pub use menu::{Menu, Page};
pub use messenger::Messenger;
pub use processor::{Filter, ProcessResult, Processor, Segmentor, Translator};
pub use registry::Registry;
pub use resource::{
    BasicResourceResolver, FallbackResourceResolver, ResourceResolver, ResourceType,
};
pub use schema::{Schema, TranslatorInstance};
pub use segmentation::{Segment, SegmentStatus, Segmentation};
pub use service::{Service, Session, SessionId, INVALID_SESSION_ID};
pub use setup::initialize;
pub use signature::Signature;
pub use switches::Switches;
pub use ticket::Ticket;
pub use translation::{
    fifo_translation, unique_translation, CacheTranslation, DistinctTranslation, FifoTranslation,
    MergedTranslation, Translation, UnionTranslation, UniqueTranslation,
};

// Re-export existing types
pub use dict_compiler::{
    build_char_pinyin_table, compile_dict, compile_table_text, load_compiled_dict,
    save_compiled_dict, CompileError, CompiledDict,
};
pub use dict_entry::{
    DictEntry, DictEntryFilter, DictEntryList, RawCode, RawDictEntry, ShortDictEntry,
    ShortDictEntryList,
};
pub use dict_loader::{Dictionary, DictionarySet};
pub use dict_settings::{parse_dict_settings, DictSettings, DictSettingsError};
pub use entry_collector::{CharPinyinEntry, CharPinyinTable, CollectionError, EntryCollector};
pub use key_table::{get_key_name, get_keycode_by_name, get_modifier_by_name, get_modifier_name};
pub use prism::{DoubleArrayTrie, Prism, PrismData, PrismMatch, TrieData};
pub use string_table::{StringTable, StringTableBuilder};
pub use syllabifier::{SpellingTable, Syllabifier};
pub use syllable_graph::{
    EdgeMap, EdgeProperties, EndVertexMap, SpellingIndex, SpellingIndices, SpellingMap,
    SpellingType, SyllableGraph, VertexMap,
};
pub use syllable_id::{Code, SyllableId, INDEX_CODE_MAX_LENGTH};
pub use table::{
    Entry, HeadIndexNode, LongEntry, PhraseIndex, Table, TableAccessor, TrunkIndexNode,
};
pub use vocabulary::{
    DictChunk, DictEntryCollector, DictEntryIterator, Vocabulary, VocabularyPage,
};

// Old engine exports (will be replaced)
pub use core_module::{core_finalize, core_initialize, register_core_module};
pub use engine::{create_pinyin_engine, load_user_dictionary, ComposeSnapshot, PinyinEngine};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum KeyAction {
    Consumed,
    Forward,
    Commit(String),
    Update {
        preedit: String,
        caret: i32,
        candidates: Vec<String>,
    },
}

pub trait Engine: Send {
    fn reset(&mut self);
    fn process_key(&mut self, keyval: u32, state: u32, is_press: bool) -> KeyAction;
    fn candidates(&self) -> &[String];
}

/// Demo engine kept for testing; will be replaced by PinyinEngine.
#[derive(Default)]
pub struct SimpleEngine {
    preedit: String,
    cands: Vec<String>,
}

impl Engine for SimpleEngine {
    fn reset(&mut self) {
        self.preedit.clear();
        self.cands.clear();
    }

    fn process_key(&mut self, keyval: u32, _state: u32, is_press: bool) -> KeyAction {
        if !is_press {
            return KeyAction::Forward;
        }
        match keyval {
            // Return
            0xFF0D | 0x000D => {
                if !self.preedit.is_empty() {
                    let commit = self.preedit.clone();
                    self.reset();
                    KeyAction::Commit(commit)
                } else {
                    KeyAction::Forward
                }
            }
            // Backspace
            0xFF08 | 0x0008 => {
                self.preedit.pop();
                self.cands = if self.preedit == "a" {
                    vec!["啊".into(), "阿".into()]
                } else {
                    vec![]
                };
                KeyAction::Update {
                    preedit: self.preedit.clone(),
                    caret: self.preedit.len() as i32,
                    candidates: self.cands.clone(),
                }
            }
            // ASCII a-z (only demo 'a')
            val if val == b'a' as u32 => {
                self.preedit.push('a');
                self.cands = vec!["啊".into(), "阿".into()];
                KeyAction::Update {
                    preedit: self.preedit.clone(),
                    caret: self.preedit.len() as i32,
                    candidates: self.cands.clone(),
                }
            }
            _ => KeyAction::Forward,
        }
    }

    fn candidates(&self) -> &[String] {
        &self.cands
    }
}
