//! EchoTranslator: echoes input text as a candidate.
//!
//! Mirrors librime's rime::EchoTranslator.
//!
//! The simplest translator — creates a single candidate containing the
//! raw input text. Used when no other translator produces candidates.

use std::sync::Arc;

use crate::candidate::Candidate;
use crate::processor::Translator;
use crate::segmentation::Segment;
use crate::ticket::Ticket;
use crate::translation::{FifoTranslation, Translation};

#[derive(Debug)]
pub struct EchoTranslator {
    ticket: Ticket,
}

impl EchoTranslator {
    pub fn new(ticket: Ticket) -> Self {
        EchoTranslator { ticket }
    }
}

impl Translator for EchoTranslator {
    fn query(&self, input: &str, segment: &Segment) -> Option<Box<dyn Translation>> {
        if input.is_empty() {
            return None;
        }
        // Literal segments get their fallback candidates from the engine
        // (prefix first, then the whole segment). Adding the echo here would
        // put the whole raw string ahead of the `40` prefix in `40ge`.
        if segment.has_tag("raw") {
            return None;
        }

        let mut result = FifoTranslation::new();
        // Echo only the segment being composed. Using the whole input here
        // made the remainder after a partial selection (`ge` in `woshige`)
        // echo the full string and, because the echo candidate is
        // multi-character, hid the real single-character candidates from the
        // single-character filter.
        let text = input.get(segment.start..segment.end).unwrap_or(input);
        let candidate = Arc::new(Candidate::new_simple(
            "echo",
            segment.start,
            segment.end,
            text,
            "",
            text,
        ));
        result.append(candidate);
        Some(Box::new(result))
    }
}
