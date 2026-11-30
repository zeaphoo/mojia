//! PinCandidateFilter: put configured candidates first for a given input.
//!
//! Native Rust replacement for rime-ice's `lua/pin_cand_filter.lua`.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use crate::candidate::{Candidate, CandidateList};
use crate::filter::Filter;
use crate::segmentation::Segment;
use crate::ticket::Ticket;
use crate::translation::{FifoTranslation, Translation};

#[derive(Debug)]
pub struct PinCandidateFilter {
    ticket: Ticket,
    pins: BTreeMap<String, Vec<String>>,
}

impl PinCandidateFilter {
    pub fn new(ticket: Ticket) -> Self {
        Self {
            ticket,
            pins: BTreeMap::new(),
        }
    }

    pub fn with_pins(ticket: Ticket, pins: BTreeMap<String, Vec<String>>) -> Self {
        Self { ticket, pins }
    }
}

impl Filter for PinCandidateFilter {
    fn apply(
        &self,
        translation: Box<dyn Translation>,
        _candidates: &CandidateList,
    ) -> Box<dyn Translation> {
        translation
    }

    fn apply_with_input(
        &self,
        translation: Box<dyn Translation>,
        _candidates: &CandidateList,
        input: &str,
    ) -> Box<dyn Translation> {
        let Some(order) = self.pins.get(input) else {
            return translation;
        };
        if order.is_empty() {
            return translation;
        }

        let mut all: Vec<Arc<Candidate>> = Vec::new();
        let mut translation = translation;
        while let Some(candidate) = translation.take() {
            all.push(candidate);
        }

        let mut result: VecDeque<Arc<Candidate>> = VecDeque::new();
        for text in order {
            if let Some(index) = all.iter().position(|candidate| &candidate.text == text) {
                result.push_back(all.remove(index));
            }
        }
        result.extend(all);

        let mut output = FifoTranslation::new();
        for candidate in result {
            output.append(candidate);
        }
        Box::new(output)
    }

    fn applies_to_segment(&self, _segment: &Segment) -> bool {
        true
    }
}
