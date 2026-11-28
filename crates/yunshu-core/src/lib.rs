//! yunshu-core: Pinyin IME engine (librime-compatible architecture)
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
//! `yunshu-engine`.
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
mod key_event;
mod commit_history;
mod segmentation;
mod composition;
mod menu;
mod translation;
mod context;
mod ticket;
mod schema;
mod switches;
mod processor;
mod segmentor;
pub mod filter;
mod translator;

// ── Top-level service & language ─────────────────────────────────────
mod service;
mod language;

// ── Infrastructure ───────────────────────────────────────────────────
pub mod resource;
pub mod deployer;
pub mod messenger;
pub mod signature;
pub mod switcher;
pub mod formatter;
pub mod registry;
pub mod setup;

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
mod syllable_id;
mod dict_entry;
mod vocabulary;
mod syllable_graph;
mod string_table;
mod prism;
mod table;
mod syllabifier;
mod dict_settings;
mod entry_collector;
mod dict_compiler;
mod dict_loader;

// ── Key table ─────────────────────────────────────────────────────────
mod key_table;

// ── Old engine ────────────────────────────────────────────────────────
mod engine;

// ── Module system ──────────────────────────────────────────────────────
pub mod module;
pub mod component;
mod core_module;

// Re-export new types
pub use candidate::{Candidate, ShadowCandidate, UniquifiedCandidate, CandidateList};
pub use key_event::{KeyEvent, KeySequence, Modifier, keys};
pub use commit_history::{CommitHistory, CommitRecord};
pub use segmentation::{Segment, SegmentStatus, Segmentation};
pub use composition::{Composition, Preedit};
pub use menu::{Menu, Page};
pub use translation::{
    Translation, UniqueTranslation, FifoTranslation, UnionTranslation,
    MergedTranslation, CacheTranslation, DistinctTranslation,
    unique_translation, fifo_translation,
};
pub use context::Context;
pub use ticket::Ticket;
pub use schema::{Schema, TranslatorInstance};
pub use switches::Switches;
pub use processor::{Processor, ProcessResult, Segmentor, Translator, Filter};
pub use filter::FilterEnv;
pub use service::{Service, SessionId, INVALID_SESSION_ID, Session};
pub use language::Language;
pub use resource::{ResourceResolver, ResourceType, BasicResourceResolver, FallbackResourceResolver};
pub use deployer::{Deployer, DeploymentTask};
pub use messenger::Messenger;
pub use signature::Signature;
pub use formatter::Formatter;
pub use registry::Registry;
pub use setup::initialize;

// Re-export existing types
pub use syllable_id::{SyllableId, Code, INDEX_CODE_MAX_LENGTH};
pub use dict_entry::{
    DictEntry, ShortDictEntry, RawDictEntry, RawCode,
    ShortDictEntryList, DictEntryList, DictEntryFilter,
};
pub use vocabulary::{
    Vocabulary, VocabularyPage, DictEntryCollector, DictEntryIterator, DictChunk,
};
pub use syllable_graph::{
    SyllableGraph, EdgeProperties, SpellingType,
    SpellingMap, EndVertexMap, EdgeMap, VertexMap,
    SpellingIndex, SpellingIndices,
};
pub use string_table::{StringTable, StringTableBuilder};
pub use prism::{Prism, PrismData, TrieData, DoubleArrayTrie, PrismMatch};
pub use table::{Table, Entry, LongEntry, HeadIndexNode, TrunkIndexNode, PhraseIndex, TableAccessor};
pub use syllabifier::{Syllabifier, SpellingTable};
pub use dict_settings::{DictSettings, parse_dict_settings, DictSettingsError};
pub use entry_collector::{EntryCollector, CharPinyinTable, CharPinyinEntry, CollectionError};
pub use dict_compiler::{
    build_char_pinyin_table, compile_dict, compile_table_text, load_compiled_dict,
    save_compiled_dict, CompileError, CompiledDict,
};
pub use dict_loader::{Dictionary, DictionarySet};
pub use key_table::{get_modifier_by_name, get_modifier_name, get_key_name, get_keycode_by_name};

// Old engine exports (will be replaced)
pub use engine::{
    PinyinEngine, ComposeSnapshot, create_pinyin_engine, load_user_dictionary,
};
pub use core_module::{core_initialize, core_finalize, register_core_module};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum KeyAction {
    Consumed,
    Forward,
    Commit(String),
    Update { preedit: String, caret: i32, candidates: Vec<String> },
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
        if !is_press { return KeyAction::Forward; }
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
                self.cands = if self.preedit == "a" { vec!["啊".into(), "阿".into()] } else { vec![] };
                KeyAction::Update { preedit: self.preedit.clone(), caret: self.preedit.len() as i32, candidates: self.cands.clone() }
            }
            // ASCII a-z (only demo 'a')
            val if val == b'a' as u32 => {
                self.preedit.push('a');
                self.cands = vec!["啊".into(), "阿".into()];
                KeyAction::Update { preedit: self.preedit.clone(), caret: self.preedit.len() as i32, candidates: self.cands.clone() }
            }
            _ => KeyAction::Forward,
        }
    }

    fn candidates(&self) -> &[String] { &self.cands }
}
