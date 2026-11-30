use crate::gear;
use crate::registry::Registry;
use crate::ticket::Ticket;

pub fn initialize() {
    let lock = Registry::instance();
    let mut reg = lock.write();
    register_all_components(&mut reg);
}

pub fn register_all_components(reg: &mut Registry) {
    // ── Processors ────────────────────────────────────────────────────
    reg.register_processor("speller", |t| Box::new(gear::Speller::new(t)));
    reg.register_processor("selector", |t| Box::new(gear::Selector::new(t)));
    reg.register_processor("navigator", |t| Box::new(gear::Navigator::new(t)));
    reg.register_processor("ascii_composer", |t| Box::new(gear::AsciiComposer::new(t)));
    reg.register_processor("chord_composer", |t| Box::new(gear::ChordComposer::new(t)));
    reg.register_processor("key_binder", |t| Box::new(gear::KeyBinder::new(t)));
    reg.register_processor("punctuator", |t| Box::new(gear::Punctuator::new(t)));
    reg.register_processor("recognizer", |t| Box::new(gear::Recognizer::new(t)));
    reg.register_processor("express_editor", |t| Box::new(gear::ExpressEditor::new(t)));
    reg.register_processor("fluid_editor", |t| Box::new(gear::FluidEditor::new(t)));
    reg.register_processor("fluency_editor", |t| Box::new(gear::FluidEditor::new(t)));
    reg.register_processor("shape_processor", |t| {
        Box::new(gear::ShapeProcessor::new(t))
    });

    // ── Segmentors ────────────────────────────────────────────────────
    reg.register_segmentor("abc_segmentor", |t| Box::new(gear::AbcSegmentor::new(t)));
    reg.register_segmentor("ascii_segmentor", |_| Box::new(gear::AsciiSegmentor::new()));
    reg.register_segmentor("fallback_segmentor", |_| {
        Box::new(gear::FallbackSegmentor::new())
    });
    reg.register_segmentor("affix_segmentor", |t| {
        Box::new(gear::AffixSegmentor::new(t))
    });
    reg.register_segmentor("punct_segmentor", |_| Box::new(gear::PunctSegmentor::new()));
    reg.register_segmentor("simple_segmentor", |t| {
        Box::new(gear::SimpleSegmentor::new(t))
    });

    // ── Translators ───────────────────────────────────────────────────
    reg.register_translator("echo_translator", |t| {
        Box::new(gear::EchoTranslator::new(t))
    });
    reg.register_translator("script_translator", |t| {
        Box::new(gear::ScriptTranslator::new(t))
    });
    reg.register_translator("r10n_translator", |t| {
        Box::new(gear::ScriptTranslator::new(t))
    });
    reg.register_translator("table_translator", |t| {
        Box::new(gear::TableTranslator::new(t))
    });
    reg.register_translator("reverse_lookup_translator", |t| {
        Box::new(gear::ReverseLookupTranslator::new(t))
    });
    reg.register_translator("history_translator", |t| {
        Box::new(gear::HistoryTranslator::new(t))
    });
    reg.register_translator("schema_list_translator", |t| {
        Box::new(gear::SchemaListTranslator::new(t))
    });
    reg.register_translator("switch_translator", |t| {
        Box::new(gear::SwitchTranslator::new(t))
    });

    // ── Filters ───────────────────────────────────────────────────────
    reg.register_filter("uniquifier", |t| Box::new(gear::Uniquifier::new(t)));
    reg.register_filter("single_char_filter", |t| {
        Box::new(gear::SingleCharFilter::new(t))
    });
    reg.register_filter("long_word_filter", |t| {
        Box::new(gear::LongWordFilter::new(t))
    });
    reg.register_filter("corrector", |t| Box::new(gear::CorrectorFilter::new(t)));
    reg.register_filter("pin_cand_filter", |t| {
        Box::new(gear::PinCandidateFilter::new(t))
    });
    reg.register_filter("reduce_english_filter", |t| {
        Box::new(gear::ReduceEnglishFilter::new(t))
    });
    reg.register_filter("reverse_lookup_filter", |t| {
        Box::new(gear::ReverseLookupFilter::new(t))
    });
    reg.register_filter("simplifier", |t| Box::new(gear::Simplifier::new(t, None)));
    reg.register_filter("charset_filter", |t| Box::new(gear::CharsetFilter::new(t)));
    reg.register_filter("cjk_minifier", |t| Box::new(gear::CharsetFilter::new(t)));

    // ── Formatters (registered as filters for simplicity) ─────────────
    reg.register_filter("shape_formatter", |t| {
        Box::new(gear::ShapeFormatter::new(t))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_initialize_registers_all_components() {
        initialize();
        let lock = Registry::instance();
        let reg = lock.read();

        // Processors
        assert!(reg.has_processor("speller"));
        assert!(reg.has_processor("selector"));
        assert!(reg.has_processor("navigator"));
        assert!(reg.has_processor("ascii_composer"));
        assert!(reg.has_processor("chord_composer"));
        assert!(reg.has_processor("key_binder"));
        assert!(reg.has_processor("punctuator"));
        assert!(reg.has_processor("recognizer"));
        assert!(reg.has_processor("express_editor"));
        assert!(reg.has_processor("fluid_editor"));
        assert!(reg.has_processor("fluency_editor"));
        assert!(reg.has_processor("shape_processor"));

        // Segmentors
        assert!(reg.has_segmentor("abc_segmentor"));
        assert!(reg.has_segmentor("ascii_segmentor"));
        assert!(reg.has_segmentor("fallback_segmentor"));
        assert!(reg.has_segmentor("affix_segmentor"));
        assert!(reg.has_segmentor("punct_segmentor"));
        assert!(reg.has_segmentor("simple_segmentor"));

        // Translators
        assert!(reg.has_translator("echo_translator"));
        assert!(reg.has_translator("script_translator"));
        assert!(reg.has_translator("r10n_translator"));
        assert!(reg.has_translator("table_translator"));
        assert!(reg.has_translator("reverse_lookup_translator"));
        assert!(reg.has_translator("history_translator"));
        assert!(reg.has_translator("schema_list_translator"));
        assert!(reg.has_translator("switch_translator"));

        // Filters
        assert!(reg.has_filter("uniquifier"));
        assert!(reg.has_filter("single_char_filter"));
        assert!(reg.has_filter("reverse_lookup_filter"));
        assert!(reg.has_filter("simplifier"));
        assert!(reg.has_filter("charset_filter"));
        assert!(reg.has_filter("cjk_minifier"));
        assert!(reg.has_filter("shape_formatter"));
    }

    #[test]
    fn test_create_components_from_registry() {
        initialize();
        let lock = Registry::instance();
        let reg = lock.read();
        let ticket = Ticket::null();

        assert!(reg.create_processor("speller", ticket.clone()).is_some());
        assert!(reg
            .create_segmentor("abc_segmentor", ticket.clone())
            .is_some());
        assert!(reg
            .create_translator("echo_translator", ticket.clone())
            .is_some());
        assert!(reg.create_filter("uniquifier", ticket.clone()).is_some());

        // Non-existent component returns None
        assert!(reg.create_processor("nonexistent", ticket).is_none());
    }
}
