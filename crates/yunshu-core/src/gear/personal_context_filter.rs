//! PersonalContextFilter: prefer candidates that follow the last committed word.
//!
//! This is the other half of the personal n-gram (see `PersonalGrammar`). The
//! composer uses the pairs to score sentences; this filter uses them to
//! re-rank the candidate list of the *next* input. After committing 明天, a
//! user who typed `zai` means 再 far more often than 在, and once that pair has
//! been committed a couple of times the model says so.

use std::sync::Arc;

use crate::candidate::{Candidate, CandidateList};
use crate::filter::{Filter, FilterEnv};
use crate::gear::personal_grammar::SharedPersonalGrammar;
use crate::segmentation::Segment;
use crate::ticket::Ticket;
use crate::translation::{FifoTranslation, Translation};

/// How far down the list re-ranking may reach.
///
/// Beyond the first page the list is mostly homophones the user never looks
/// at; keeping the window small means a personal pair cannot promote junk
/// from the tail.
const MAX_REORDER: usize = 20;

#[derive(Debug)]
pub struct PersonalContextFilter {
    ticket: Ticket,
    model: SharedPersonalGrammar,
}

impl PersonalContextFilter {
    pub fn new(ticket: Ticket, model: SharedPersonalGrammar) -> Self {
        PersonalContextFilter { ticket, model }
    }
}

impl Filter for PersonalContextFilter {
    fn apply(
        &self,
        translation: Box<dyn Translation>,
        _candidates: &CandidateList,
    ) -> Box<dyn Translation> {
        translation
    }

    fn apply_with_env(
        &self,
        translation: Box<dyn Translation>,
        _candidates: &CandidateList,
        env: &FilterEnv,
    ) -> Box<dyn Translation> {
        if env.last_commit.is_empty() {
            return translation;
        }

        let mut collected: Vec<Arc<Candidate>> = Vec::new();
        let mut translation = translation;
        while let Some(candidate) = translation.take() {
            collected.push(candidate);
        }

        let model = match self.model.lock() {
            Ok(model) => model,
            Err(poisoned) => poisoned.into_inner(),
        };
        let mut scored: Vec<(f64, Arc<Candidate>)> = collected
            .into_iter()
            .enumerate()
            .map(|(index, candidate)| {
                let boost = if index < MAX_REORDER {
                    model.score(&env.last_commit, &candidate.text)
                } else {
                    0.0
                };
                (candidate.quality + boost, candidate)
            })
            .collect();
        drop(model);

        // Stable: equal scores keep the translator's order.
        scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));

        let mut output = FifoTranslation::new();
        for (_, candidate) in scored {
            output.append(candidate);
        }
        Box::new(output)
    }

    fn applies_to_segment(&self, _segment: &Segment) -> bool {
        true
    }
}
