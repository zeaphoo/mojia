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

        let mut result = FifoTranslation::new();
        let candidate = Arc::new(Candidate::new_simple(
            "echo",
            segment.start,
            segment.end,
            input,
            "",
            input,
        ));
        result.append(candidate);
        Some(Box::new(result))
    }
}
