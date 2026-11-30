//! ReduceEnglishFilter: demote configured English candidates.
//!
//! Native Rust replacement for rime-ice's `lua/reduce_english_filter.lua`.

use std::sync::Arc;

use crate::candidate::{Candidate, CandidateList};
use crate::filter::Filter;
use crate::segmentation::Segment;
use crate::ticket::Ticket;
use crate::translation::{FifoTranslation, Translation};

#[derive(Debug)]
pub struct ReduceEnglishFilter {
    ticket: Ticket,
    index: usize,
    words: Vec<String>,
}

impl ReduceEnglishFilter {
    pub fn new(ticket: Ticket) -> Self {
        Self {
            ticket,
            index: 2,
            words: Vec::new(),
        }
    }

    pub fn with_config(ticket: Ticket, index: usize, words: Vec<String>) -> Self {
        Self {
            ticket,
            index,
            words,
        }
    }
}

impl Filter for ReduceEnglishFilter {
    fn apply(
        &self,
        translation: Box<dyn Translation>,
        _candidates: &CandidateList,
    ) -> Box<dyn Translation> {
        if self.words.is_empty() {
            return translation;
        }

        let mut all: Vec<Arc<Candidate>> = Vec::new();
        let mut translation = translation;
        while let Some(candidate) = translation.take() {
            all.push(candidate);
        }

        let mut demoted = Vec::new();
        let mut remaining = Vec::new();
        for candidate in all {
            if self
                .words
                .iter()
                .any(|word| word.eq_ignore_ascii_case(&candidate.text))
            {
                demoted.push(candidate);
            } else {
                remaining.push(candidate);
            }
        }

        let insert_at = self.index.min(remaining.len());
        for (offset, candidate) in demoted.into_iter().enumerate() {
            remaining.insert(insert_at + offset, candidate);
        }

        let mut output = FifoTranslation::new();
        for candidate in remaining {
            output.append(candidate);
        }
        Box::new(output)
    }

    fn applies_to_segment(&self, _segment: &Segment) -> bool {
        true
    }
}
