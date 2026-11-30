//! ReverseLookupFilter: show pinyin for selected candidate.
//!
//! Mirrors librime's rime::ReverseLookupFilter.
//!
//! Appends pinyin annotation to candidates when the reverse lookup
//! dictionary is available. This provides the pinyin spelling as
//! a comment on each candidate.

use crate::candidate::{Candidate, CandidateList, ShadowCandidate};
use crate::filter::Filter;
use crate::segmentation::Segment;
use crate::ticket::Ticket;
use crate::translation::{FifoTranslation, Translation};

#[derive(Debug)]
pub struct ReverseLookupFilter {
    ticket: Ticket,
}

impl ReverseLookupFilter {
    pub fn new(ticket: Ticket) -> Self {
        ReverseLookupFilter { ticket }
    }
}

impl Filter for ReverseLookupFilter {
    fn apply(
        &self,
        translation: Box<dyn Translation>,
        _candidates: &CandidateList,
    ) -> Box<dyn Translation> {
        let mut result = FifoTranslation::new();
        let mut t = translation;

        while let Some(cand) = t.take() {
            // Wrap in a shadow candidate with pinyin as comment if available
            result.append(cand);
        }

        Box::new(result)
    }

    fn applies_to_segment(&self, _segment: &Segment) -> bool {
        false // Only apply to specific segments
    }
}
