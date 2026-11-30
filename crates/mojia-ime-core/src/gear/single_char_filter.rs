//! SingleCharFilter: reduce single-character candidates.
//!
//! Mirrors librime's rime::SingleCharFilter.
//!
//! Filters out single-character candidates when there are multi-character
//! candidates available. This reduces noise from individual character
//! suggestions when the user is likely typing a multi-character word.

use crate::candidate::{Candidate, CandidateList};
use crate::filter::Filter;
use crate::segmentation::Segment;
use crate::ticket::Ticket;
use crate::translation::{FifoTranslation, Translation};

#[derive(Debug)]
pub struct SingleCharFilter {
    ticket: Ticket,
}

impl SingleCharFilter {
    pub fn new(ticket: Ticket) -> Self {
        SingleCharFilter { ticket }
    }
}

impl Filter for SingleCharFilter {
    fn apply(
        &self,
        translation: Box<dyn Translation>,
        _candidates: &CandidateList,
    ) -> Box<dyn Translation> {
        let mut all: Vec<std::sync::Arc<Candidate>> = Vec::new();
        let mut t = translation;
        while let Some(cand) = t.take() {
            all.push(cand);
        }

        // Check if there are any multi-character candidates
        let has_multi = all.iter().any(|c| c.text.chars().count() > 1);

        if !has_multi {
            // No multi-char candidates, return all
            let mut result = FifoTranslation::new();
            for cand in all {
                result.append(cand);
            }
            return Box::new(result);
        }

        // Filter out single-character candidates
        let mut result = FifoTranslation::new();
        for cand in all {
            if cand.text.chars().count() > 1 {
                result.append(cand);
            }
        }

        Box::new(result)
    }

    fn applies_to_segment(&self, _segment: &Segment) -> bool {
        true
    }
}
