//! SchemaListTranslator: translates input to schema names.
//!
//! Mirrors librime's `rime/gear/schema_list_translator.h`

use std::sync::Arc;

use crate::candidate::Candidate;
use crate::processor::Translator;
use crate::segmentation::Segment;
use crate::ticket::Ticket;
use crate::translation::{FifoTranslation, Translation};

/// Translates input to a list of available schemas.
/// Used in the switcher menu to show available input schemas.
#[derive(Debug)]
pub struct SchemaListTranslator {
    ticket: Ticket,
}

impl SchemaListTranslator {
    pub fn new(ticket: Ticket) -> Self {
        SchemaListTranslator { ticket }
    }
}

impl Translator for SchemaListTranslator {
    fn query(&self, input: &str, segment: &Segment) -> Option<Box<dyn Translation>> {
        let segment_text = &input[segment.start..segment.end];
        if segment_text.is_empty() {
            return None;
        }

        let mut result = FifoTranslation::new();

        let candidate = Arc::new(Candidate::new_simple(
            "schema",
            segment.start,
            segment.end,
            segment_text,
            "",
            segment_text,
        ));
        result.append(candidate);

        Some(Box::new(result))
    }
}
