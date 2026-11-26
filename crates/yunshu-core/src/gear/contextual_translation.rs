//! ContextualTranslation: context-aware translation.
//!
//! Mirrors librime's `rime/gear/contextual_translation.h`
//!
//! ContextualTranslation considers surrounding text and grammar
//! to re-rank candidates based on their context.

use std::sync::Arc;

use crate::candidate::Candidate;
use crate::processor::Translator;
use crate::segmentation::Segment;
use crate::ticket::Ticket;
use crate::translation::{FifoTranslation, Translation};

/// Context-sensitive translator that considers surrounding text.
#[derive(Debug)]
pub struct ContextualTranslator {
    ticket: Ticket,
    /// Maximum number of preceding characters to consider.
    max_preceding: usize,
}

impl ContextualTranslator {
    pub fn new(ticket: Ticket) -> Self {
        ContextualTranslator {
            ticket,
            max_preceding: 2,
        }
    }

    /// Set the max preceding characters to consider for context.
    pub fn set_max_preceding(&mut self, n: usize) {
        self.max_preceding = n;
    }

    /// Get preceding context text from a segment.
    pub fn preceding_text(&self, input: &str, segment: &Segment) -> String {
        if segment.start == 0 {
            return String::new();
        }
        let start = segment.start.saturating_sub(self.max_preceding);
        input[start..segment.start].to_string()
    }

    /// Rank candidates based on contextual weight.
    /// Returns candidates sorted by contextual relevance.
    pub fn reorder_by_context(
        &self,
        candidates: &mut Vec<Arc<Candidate>>,
        _preceding: &str,
    ) {
        // Sort by quality descending (context-free for now)
        candidates.sort_by(|a, b| {
            b.quality.partial_cmp(&a.quality)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    }
}

impl Translator for ContextualTranslator {
    fn query(&self, input: &str, segment: &Segment) -> Option<Box<dyn Translation>> {
        let segment_text = &input[segment.start..segment.end];
        if segment_text.is_empty() {
            return None;
        }

        let mut result = FifoTranslation::new();
        let candidate = Arc::new(Candidate::new_simple(
            "contextual",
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_preceding_text() {
        let ticket = Ticket::null();
        let ctx = ContextualTranslator::new(ticket);

        let segment = Segment::new(3, 5);
        assert_eq!(ctx.preceding_text("abcdef", &segment), "bc");

        let segment2 = Segment::new(0, 2);
        assert_eq!(ctx.preceding_text("ab", &segment2), "");
    }

    #[test]
    fn test_query_empty() {
        let ticket = Ticket::null();
        let ctx = ContextualTranslator::new(ticket);

        let segment = Segment::new(0, 0);
        assert!(ctx.query("", &segment).is_none());
    }

    #[test]
    fn test_query_with_text() {
        let ticket = Ticket::null();
        let ctx = ContextualTranslator::new(ticket);

        let segment = Segment::new(0, 3);
        let result = ctx.query("abc", &segment);
        assert!(result.is_some());
    }
}
