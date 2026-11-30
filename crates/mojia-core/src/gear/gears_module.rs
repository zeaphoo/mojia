//! Gears module: registers all gear components (processors, segmentors, translators, filters).
//!
//! Mirrors librime's `rime/gear/gears_module.cc`.

use crate::registry::Registry;
use crate::ticket::Ticket;

/// Initialize gears components.
pub fn gears_initialize() {
    log::info!("registering gears components.");

    let mut reg = Registry::instance().write();

    // ── Processors ──────────────────────────────────────────────────
    reg.register_processor("ascii_composer", |t| {
        Box::new(crate::gear::AsciiComposer::new(t))
    });
    reg.register_processor("chord_composer", |t| {
        Box::new(crate::gear::ChordComposer::new(t))
    });
    reg.register_processor("express_editor", |t| {
        Box::new(crate::gear::ExpressEditor::new(t))
    });
    reg.register_processor("fluid_editor", |t| {
        Box::new(crate::gear::FluidEditor::new(t))
    });
    reg.register_processor("fluency_editor", |t| {
        Box::new(crate::gear::FluidEditor::new(t))
    }); // alias
    reg.register_processor("key_binder", |t| Box::new(crate::gear::KeyBinder::new(t)));
    reg.register_processor("navigator", |t| Box::new(crate::gear::Navigator::new(t)));
    reg.register_processor("punctuator", |t| Box::new(crate::gear::Punctuator::new(t)));
    reg.register_processor("recognizer", |t| Box::new(crate::gear::Recognizer::new(t)));
    reg.register_processor("selector", |t| Box::new(crate::gear::Selector::new(t)));
    reg.register_processor("speller", |t| Box::new(crate::gear::Speller::new(t)));

    // ── Segmentors ──────────────────────────────────────────────────
    reg.register_segmentor("abc_segmentor", |t| {
        Box::new(crate::gear::AbcSegmentor::new(t))
    });
    reg.register_segmentor("affix_segmentor", |t| {
        Box::new(crate::gear::AffixSegmentor::new(t))
    });
    reg.register_segmentor("ascii_segmentor", |_t| {
        Box::new(crate::gear::AsciiSegmentor::new())
    });
    reg.register_segmentor("matcher", |_t| Box::new(crate::gear::Matcher::new(vec![])));
    reg.register_segmentor("punct_segmentor", |_t| {
        Box::new(crate::gear::PunctSegmentor::new())
    });
    reg.register_segmentor("fallback_segmentor", |_t| {
        Box::new(crate::gear::FallbackSegmentor::new())
    });
    reg.register_segmentor("simple_segmentor", |t| {
        Box::new(crate::gear::SimpleSegmentor::new(t))
    });

    // ── Translators ─────────────────────────────────────────────────
    reg.register_translator("echo_translator", |t| {
        Box::new(crate::gear::EchoTranslator::new(t))
    });
    reg.register_translator("punct_translator", |t| {
        Box::new(crate::gear::PunctTranslator::new(t))
    });
    reg.register_translator("table_translator", |t| {
        Box::new(crate::gear::TableTranslator::new(t))
    });
    reg.register_translator("script_translator", |t| {
        Box::new(crate::gear::ScriptTranslator::new(t))
    });
    reg.register_translator("r10n_translator", |t| {
        Box::new(crate::gear::ScriptTranslator::new(t))
    }); // alias
    reg.register_translator("reverse_lookup_translator", |t| {
        Box::new(crate::gear::ReverseLookupTranslator::new(t))
    });
    reg.register_translator("schema_list_translator", |t| {
        Box::new(crate::gear::SchemaListTranslator::new(t))
    });
    reg.register_translator("switch_translator", |t| {
        Box::new(crate::gear::SwitchTranslator::new(t))
    });
    reg.register_translator("history_translator", |t| {
        Box::new(crate::gear::HistoryTranslator::new(t))
    });

    // ── Filters ─────────────────────────────────────────────────────
    reg.register_filter("uniquifier", |t| Box::new(crate::gear::Uniquifier::new(t)));
    reg.register_filter("simplifier", |t| {
        Box::new(crate::gear::Simplifier::new(t, None))
    });
    if !reg.has_filter("charset_filter") {
        reg.register_filter("charset_filter", |t| {
            Box::new(crate::gear::CharsetFilter::new(t))
        });
    }
    reg.register_filter("cjk_minifier", |t| {
        Box::new(crate::gear::CharsetFilter::new(t))
    }); // alias
    reg.register_filter("reverse_lookup_filter", |t| {
        Box::new(crate::gear::ReverseLookupFilter::new(t))
    });
    reg.register_filter("single_char_filter", |t| {
        Box::new(crate::gear::SingleCharFilter::new(t))
    });
    reg.register_filter("long_word_filter", |t| {
        Box::new(crate::gear::LongWordFilter::new(t))
    });
    reg.register_filter("corrector", |t| {
        Box::new(crate::gear::CorrectorFilter::new(t))
    });
    reg.register_filter("pin_cand_filter", |t| {
        Box::new(crate::gear::PinCandidateFilter::new(t))
    });
    reg.register_filter("reduce_english_filter", |t| {
        Box::new(crate::gear::ReduceEnglishFilter::new(t))
    });
}

/// Finalize gears.
pub fn gears_finalize() {}

/// Register the gears module with ModuleManager.
pub fn register_gears_module() {
    use crate::module::{register_module, RimeModule};

    register_module(
        "gears",
        RimeModule {
            module_name: "gears".to_string(),
            initialize: Some(gears_initialize),
            finalize: Some(gears_finalize),
            get_api: None,
        },
    );
}
