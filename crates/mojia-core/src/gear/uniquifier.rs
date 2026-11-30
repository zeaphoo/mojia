//! Uniquifier: deduplicate candidates by text.
//!
//! Mirrors librime's rime::Uniquifier.
//!
//! Removes duplicate candidates that have the same display text,
//! keeping only the first occurrence.

use std::collections::HashSet;

use crate::candidate::CandidateList;
use crate::filter::Filter;
use crate::segmentation::Segment;
use crate::ticket::Ticket;
use crate::translation::{DistinctTranslation, Translation};

#[derive(Debug)]
pub struct Uniquifier {
    ticket: Ticket,
}

impl Uniquifier {
    pub fn new(ticket: Ticket) -> Self {
        Uniquifier { ticket }
    }
}

impl Filter for Uniquifier {
    fn apply(
        &self,
        translation: Box<dyn Translation>,
        _candidates: &CandidateList,
    ) -> Box<dyn Translation> {
        Box::new(DistinctTranslation::new(translation))
    }

    fn applies_to_segment(&self, _segment: &Segment) -> bool {
        true
    }
}
