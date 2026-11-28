//! Gear: concrete pipeline components (processors, segmentors, translators, filters).
//!
//! Mirrors librime's src/rime/gear/ directory.

// ── Processors ────────────────────────────────────────────────────────
mod speller;
mod selector;
mod navigator;
mod ascii_composer;
mod chord_composer;
mod key_binder;
mod punctuator;
mod recognizer;
mod express_editor;
mod fluid_editor;

pub use speller::{Speller, AutoClearMethod};
pub use selector::{Selector, TextOrientation, CandidateListLayout};
pub use navigator::{Navigator, SyllableJumpPosition};
pub use ascii_composer::{AsciiComposer, AsciiModeSwitchStyle, AsciiModeSwitchKeyBindings};
pub use chord_composer::{ChordComposer, Chord, ChordingState};
pub use key_binder::{KeyBinder, KeyBindings, KeyBinding, KeyBindingCondition, KeyBindingConditions, KeyBindingAction, KeyBindingDef};
pub use punctuator::{PunctConfig, PunctTranslator, Punctuator};
pub use recognizer::Recognizer;
pub use express_editor::ExpressEditor;
pub use fluid_editor::FluidEditor;

// ── Segmentors ────────────────────────────────────────────────────────
mod abc_segmentor;
mod ascii_segmentor;
mod fallback_segmentor;
mod matcher;
mod affix_segmentor;
mod punct_segmentor;
mod punct_table;
mod simple_segmentor;

pub use abc_segmentor::AbcSegmentor;
pub use ascii_segmentor::AsciiSegmentor;
pub use fallback_segmentor::FallbackSegmentor;
pub use matcher::Matcher;
pub use matcher::MatcherPattern;
pub use affix_segmentor::AffixSegmentor;
pub use punct_segmentor::PunctSegmentor;
pub use punct_table::{PunctTable, Punctuation};
pub use simple_segmentor::SimpleSegmentor;

// ── Translators ───────────────────────────────────────────────────────
mod translator_commons;
mod memory;
mod echo_translator;
mod script_translator;
mod table_translator;
mod switch_translator;
mod reverse_lookup_translator;
mod unity_table_encoder;
mod contextual_translation;
mod history_translator;
mod schema_list_translator;

pub use translator_commons::{Phrase, Sentence, Spans, TranslatorOptions, PhraseSyllabifier};
pub use memory::Memory;
pub use echo_translator::EchoTranslator;
pub use script_translator::ScriptTranslator;
pub use table_translator::TableTranslator;
pub use switch_translator::{SwitchTranslator, SwitchOption, SwitchOptionType, SwitchCandidate, RadioOption, FoldedOptions};
pub use reverse_lookup_translator::ReverseLookupTranslator;
pub use unity_table_encoder::UnityTableEncoder;
pub use contextual_translation::ContextualTranslator;
pub use history_translator::HistoryTranslator;
pub use schema_list_translator::SchemaListTranslator;

// ── Filters ───────────────────────────────────────────────────────────
mod uniquifier;
mod single_char_filter;
mod reverse_lookup_filter;
mod simplifier;
mod shape;
mod charset_filter;
mod filter_commons;

pub use uniquifier::Uniquifier;
pub use single_char_filter::SingleCharFilter;
pub use reverse_lookup_filter::ReverseLookupFilter;
pub use corrector_filter::CorrectorFilter;
pub use date_translator::{DateTranslator, DateTriggers};
pub use long_word_filter::LongWordFilter;
pub use lunar_translator::LunarTranslator;
pub use pin_cand_filter::PinCandidateFilter;
pub use reduce_english_filter::ReduceEnglishFilter;
pub use simplifier::{Converter, Simplifier, SimplifierOptions, TipsLevel};
pub use shape::ShapeFormatter;
pub use shape::ShapeProcessor;
pub use charset_filter::CharsetFilter;
pub use filter_commons::{has_prefix, contains, matches_pattern, by_length, sort_by_length, sort_by_quality};

// ── Grammar ───────────────────────────────────────────────────────────
mod bigram_grammar;
mod personal_context_filter;
mod personal_grammar;
mod grammar;
pub use bigram_grammar::{bigram_evidence, build_model, BigramModel, WordList};
pub use personal_context_filter::PersonalContextFilter;
pub use personal_grammar::{PersonalAndCorpusGrammar, PersonalGrammar, SharedPersonalGrammar};
pub use grammar::{Grammar, DefaultGrammar};

// ── OpenCC ────────────────────────────────────────────────────────────
mod opencc;
pub use opencc::Opencc;

// ── Poet ──────────────────────────────────────────────────────────────
mod poet;
pub use poet::{Poet, WordGraph, Line, LineCompare};

// ── KeyBindingProcessor ──────────────────────────────────────────────
mod key_binding_processor;
mod corrector_filter;
mod date_translator;
mod long_word_filter;
mod lunar;
mod lunar_data;
mod lunar_translator;
mod pin_cand_filter;
mod reduce_english_filter;
pub use key_binding_processor::{KeyBindingProcessor, FallbackOptions, ActionHandler};

// ── Module registration ────────────────────────────────────────────────
pub mod gears_module;
pub use gears_module::{gears_initialize, gears_finalize, register_gears_module};
