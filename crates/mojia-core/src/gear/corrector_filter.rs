//! CorrectorFilter: rime-ice style wrong-pronunciation / wrong-character hints.
//!
//! The table is copied from rime-ice's `corrector.lua` data into
//! `data/corrections.tsv`; input codes are compared with spaces removed.

use std::collections::HashMap;
use std::sync::Arc;

use crate::candidate::{Candidate, CandidateList};
use crate::filter::Filter;
use crate::segmentation::Segment;
use crate::ticket::Ticket;
use crate::translation::{FifoTranslation, Translation};

const CORRECTIONS: &str = include_str!("../../data/corrections.tsv");

#[derive(Debug, Clone)]
struct Correction {
    text: String,
    comment: String,
}

#[derive(Debug)]
pub struct CorrectorFilter {
    ticket: Ticket,
    corrections: HashMap<String, Correction>,
}

impl CorrectorFilter {
    pub fn new(ticket: Ticket) -> Self {
        let mut corrections = HashMap::new();
        for line in CORRECTIONS.lines() {
            let mut parts = line.splitn(3, '\t');
            let Some(code) = parts.next() else { continue };
            let Some(text) = parts.next() else { continue };
            let comment = parts.next().unwrap_or("");
            let key = code.split_whitespace().collect::<String>();
            if !key.is_empty() {
                corrections.insert(
                    key,
                    Correction {
                        text: text.to_string(),
                        comment: comment.to_string(),
                    },
                );
            }
        }
        Self {
            ticket,
            corrections,
        }
    }
}

impl Filter for CorrectorFilter {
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
        let key = input.split_whitespace().collect::<String>();
        let Some(correction) = self.corrections.get(&key) else {
            return translation;
        };

        let mut all: Vec<Arc<Candidate>> = Vec::new();
        let mut translation = translation;
        while let Some(candidate) = translation.take() {
            if candidate.text == correction.text {
                let mut candidate = (*candidate).clone();
                candidate.comment = correction.comment.clone();
                all.push(Arc::new(candidate));
            } else {
                all.push(candidate);
            }
        }

        let mut result = FifoTranslation::new();
        for candidate in all {
            result.append(candidate);
        }
        Box::new(result)
    }

    fn applies_to_segment(&self, _segment: &Segment) -> bool {
        true
    }
}
