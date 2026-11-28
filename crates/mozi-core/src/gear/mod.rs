//! Gear: concrete pipeline components (processors, segmentors, translators, filters).
//!
//! Mirrors librime's src/rime/gear/ directory.

// ── Processors ────────────────────────────────────────────────────────
mod ascii_composer;
mod chord_composer;
mod express_editor;
mod fluid_editor;
mod key_binder;
mod navigator;
mod punctuator;
mod recognizer;
mod selector;
mod speller;

pub use ascii_composer::{AsciiComposer, AsciiModeSwitchKeyBindings, AsciiModeSwitchStyle};
pub use chord_composer::{Chord, ChordComposer, ChordingState};
pub use express_editor::ExpressEditor;
pub use fluid_editor::FluidEditor;
pub use key_binder::{
    KeyBinder, KeyBinding, KeyBindingAction, KeyBindingCondition, KeyBindingConditions,
    KeyBindingDef, KeyBindings,
};
pub use navigator::{Navigator, SyllableJumpPosition};
pub use punctuator::{PunctConfig, PunctTranslator, Punctuator};
pub use recognizer::Recognizer;
pub use selector::{CandidateListLayout, Selector, TextOrientation};
pub use speller::{AutoClearMethod, Speller};

// ── Segmentors ────────────────────────────────────────────────────────
mod abc_segmentor;
mod affix_segmentor;
mod ascii_segmentor;
mod fallback_segmentor;
mod matcher;
mod punct_segmentor;
mod punct_table;
mod simple_segmentor;

pub use abc_segmentor::AbcSegmentor;
pub use affix_segmentor::AffixSegmentor;
pub use ascii_segmentor::AsciiSegmentor;
pub use fallback_segmentor::FallbackSegmentor;
pub use matcher::Matcher;
pub use matcher::MatcherPattern;
pub use punct_segmentor::PunctSegmentor;
pub use punct_table::{PunctTable, Punctuation};
pub use simple_segmentor::SimpleSegmentor;

// ── Translators ───────────────────────────────────────────────────────
mod contextual_translation;
mod echo_translator;
mod history_translator;
mod memory;
mod reverse_lookup_translator;
mod schema_list_translator;
mod script_translator;
mod switch_translator;
mod table_translator;
mod translator_commons;
mod unity_table_encoder;

pub use contextual_translation::ContextualTranslator;
pub use echo_translator::EchoTranslator;
pub use history_translator::HistoryTranslator;
pub use memory::Memory;
pub use reverse_lookup_translator::ReverseLookupTranslator;
pub use schema_list_translator::SchemaListTranslator;
pub use script_translator::ScriptTranslator;
pub use switch_translator::{
    FoldedOptions, RadioOption, SwitchCandidate, SwitchOption, SwitchOptionType, SwitchTranslator,
};
pub use table_translator::TableTranslator;
pub use translator_commons::{Phrase, PhraseSyllabifier, Sentence, Spans, TranslatorOptions};
pub use unity_table_encoder::UnityTableEncoder;

// ── Filters ───────────────────────────────────────────────────────────
mod charset_filter;
mod filter_commons;
mod reverse_lookup_filter;
mod shape;
mod simplifier;
mod single_char_filter;
mod uniquifier;

pub use charset_filter::CharsetFilter;
pub use corrector_filter::CorrectorFilter;
pub use date_translator::{DateTranslator, DateTriggers};
pub use filter_commons::{
    by_length, contains, has_prefix, matches_pattern, sort_by_length, sort_by_quality,
};
pub use long_word_filter::LongWordFilter;
pub use lunar_translator::LunarTranslator;
pub use pin_cand_filter::PinCandidateFilter;
pub use reduce_english_filter::ReduceEnglishFilter;
pub use reverse_lookup_filter::ReverseLookupFilter;
pub use shape::ShapeFormatter;
pub use shape::ShapeProcessor;
pub use simplifier::{Converter, Simplifier, SimplifierOptions, TipsLevel};
pub use single_char_filter::SingleCharFilter;
pub use uniquifier::Uniquifier;

// ── Grammar ───────────────────────────────────────────────────────────
mod bigram_grammar;
mod grammar;
mod personal_context_filter;
mod personal_grammar;
pub use bigram_grammar::{bigram_evidence, build_model, BigramModel, WordList};
pub use grammar::{DefaultGrammar, Grammar};
pub use personal_context_filter::PersonalContextFilter;
pub use personal_grammar::{PersonalAndCorpusGrammar, PersonalGrammar, SharedPersonalGrammar};

// ── OpenCC ────────────────────────────────────────────────────────────
mod opencc;
pub use opencc::Opencc;

// ── Poet ──────────────────────────────────────────────────────────────
mod poet;
pub use poet::{Line, LineCompare, Poet, WordGraph};

// ── KeyBindingProcessor ──────────────────────────────────────────────
mod corrector_filter;
mod date_translator;
mod key_binding_processor;
mod long_word_filter;
mod lunar;
mod lunar_data;
mod lunar_translator;
mod pin_cand_filter;
mod reduce_english_filter;
pub use key_binding_processor::{ActionHandler, FallbackOptions, KeyBindingProcessor};

// ── Module registration ────────────────────────────────────────────────
pub mod gears_module;
pub use gears_module::{gears_finalize, gears_initialize, register_gears_module};
