//! LongWordFilter: move long words up in the candidate list.
//!
//! Native Rust replacement for rime-ice's `lua/long_word_filter.lua`.
//! It takes up to `count` multi-character words and inserts them starting at
//! zero-based position `index`.

use std::sync::Arc;

use crate::candidate::{Candidate, CandidateList};
use crate::filter::Filter;
use crate::segmentation::Segment;
use crate::ticket::Ticket;
use crate::translation::{FifoTranslation, Translation};

#[derive(Debug)]
pub struct LongWordFilter {
    ticket: Ticket,
    count: usize,
    index: usize,
}

impl LongWordFilter {
    pub fn new(ticket: Ticket) -> Self {
        Self {
            ticket,
            count: 2,
            index: 4,
        }
    }

    pub fn with_config(ticket: Ticket, count: usize, index: usize) -> Self {
        Self {
            ticket,
            count,
            index,
        }
    }
}

impl Filter for LongWordFilter {
    fn apply(
        &self,
        translation: Box<dyn Translation>,
        _candidates: &CandidateList,
    ) -> Box<dyn Translation> {
        let mut all: Vec<Arc<Candidate>> = Vec::new();
        let mut translation = translation;
        while let Some(candidate) = translation.take() {
            all.push(candidate);
        }

        let mut selected = Vec::new();
        let mut remaining = Vec::new();
        for candidate in all {
            if selected.len() < self.count && candidate.text.chars().count() > 1 {
                selected.push(candidate);
            } else {
                remaining.push(candidate);
            }
        }

        let insert_at = self.index.min(remaining.len());
        for (offset, candidate) in selected.into_iter().enumerate() {
            remaining.insert(insert_at + offset, candidate);
        }

        let mut result = FifoTranslation::new();
        for candidate in remaining {
            result.append(candidate);
        }
        Box::new(result)
    }

    fn applies_to_segment(&self, _segment: &Segment) -> bool {
        true
    }
}
