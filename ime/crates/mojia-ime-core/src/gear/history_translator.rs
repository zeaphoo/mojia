//! HistoryTranslator: translates using commit history.
//!
//! Mirrors librime's `rime/gear/history_translator.h`

use std::sync::Arc;

use crate::candidate::Candidate;
use crate::commit_history::CommitHistory;
use crate::context::Context;
use crate::processor::Translator;
use crate::segmentation::Segment;
use crate::ticket::Ticket;
use crate::translation::{FifoTranslation, Translation};

/// Translates input by looking at the user's commit history.
/// Provides previously committed text as candidates.
#[derive(Debug)]
pub struct HistoryTranslator {
    ticket: Ticket,
    tag: String,
    input: String,
    size: usize,
    initial_quality: f64,
}

impl HistoryTranslator {
    pub fn new(ticket: Ticket) -> Self {
        HistoryTranslator {
            ticket,
            tag: "history".to_string(),
            input: String::new(),
            size: 10,
            initial_quality: 0.0,
        }
    }
}

impl Translator for HistoryTranslator {
    fn query(&self, input: &str, segment: &Segment) -> Option<Box<dyn Translation>> {
        let segment_text = &input[segment.start..segment.end];
        if segment_text.is_empty() {
            return None;
        }

        let mut result = FifoTranslation::new();

        // In librime this queries the user dictionary for history entries.
        // For now, return a simple candidate.
        let candidate = Arc::new(Candidate::new_simple(
            "history",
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
