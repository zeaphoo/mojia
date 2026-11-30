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

        // Re-rank candidates by the input offset they end at, never across it.
        //
        // The personal model is word-level evidence (`zai` after 明天 is more
        // likely 再 than 在), so it may reorder candidates that cover the same
        // input. It must not compare a short prefix with a candidate that
        // covers more of the input: sentence candidates are emitted first and
        // carry quality 0, so sorting the whole list by quality would bury
        // 「变得很难用」 under every single character and leave the user
        // picking one word at a time.
        let mut groups: Vec<(usize, Vec<Arc<Candidate>>)> = Vec::new();
        for candidate in collected {
            match groups.iter_mut().find(|(end, _)| *end == candidate.end) {
                Some((_, items)) => items.push(candidate),
                None => groups.push((candidate.end, vec![candidate])),
            }
        }

        let mut output = FifoTranslation::new();
        let mut offset = 0usize;
        for (_, group) in groups {
            // A sentence candidate has no dictionary quality to compare with;
            // leave any group that contains one in the translator's order.
            if group.iter().any(|candidate| candidate.r#type == "sentence") {
                offset += group.len();
                for candidate in group {
                    output.append(candidate);
                }
                continue;
            }

            let mut scored: Vec<(f64, Arc<Candidate>)> = group
                .into_iter()
                .enumerate()
                .map(|(index, candidate)| {
                    let boost = if offset + index < MAX_REORDER {
                        model.score(&env.last_commit, &candidate.text)
                    } else {
                    0.0
                    };
                    (candidate.quality + boost, candidate)
                })
                .collect();
            offset += scored.len();

            // Stable: equal scores keep the translator's order.
            scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
            for (_, candidate) in scored {
                output.append(candidate);
            }
        }
        drop(model);

        Box::new(output)
    }

    fn applies_to_segment(&self, _segment: &Segment) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gear::personal_grammar::PersonalGrammar;

    fn candidate(kind: &str, start: usize, end: usize, text: &str, quality: f64) -> Arc<Candidate> {
        let mut candidate = Candidate::new_simple(kind, start, end, text, "", text);
        candidate.quality = quality;
        Arc::new(candidate)
    }

    fn apply(
        candidates: Vec<Arc<Candidate>>,
        last_commit: &str,
        pairs: &[(&str, &str)],
    ) -> Vec<String> {
        let mut model = PersonalGrammar::in_memory();
        for (previous, word) in pairs {
            model.record(previous, word);
        }
        let filter = PersonalContextFilter::new(
            Ticket::null(),
            Arc::new(std::sync::Mutex::new(model)),
        );
        let mut source = FifoTranslation::new();
        for candidate in candidates {
            source.append(candidate);
        }
        let env = FilterEnv {
            last_commit: last_commit.to_string(),
            ..FilterEnv::default()
        };
        let mut output = filter.apply_with_env(Box::new(source), &CandidateList::new(), &env);
        let mut texts = Vec::new();
        while let Some(candidate) = output.take() {
            texts.push(candidate.text.clone());
        }
        texts
    }

    #[test]
    fn sentence_stays_above_shorter_candidates() {
        // `hennanyong` after committing 变得: the personal pair boosts 和, but
        // the sentence covers all of the input and must stay first.
        let out = apply(
            vec![
                candidate("sentence", 0, 10, "很难用", 0.0),
                candidate("phrase", 0, 2, "和", 20.0),
                candidate("phrase", 0, 3, "很", 19.0),
            ],
            "变得",
            &[("变得", "和")],
        );
        assert_eq!(out, vec!["很难用", "和", "很"]);
    }

    #[test]
    fn same_span_candidates_are_reranked() {
        // `zai` after committing 明天: the learned pair puts 再 before 在.
        let out = apply(
            vec![
                candidate("phrase", 0, 3, "在", 20.0),
                candidate("phrase", 0, 3, "再", 19.0),
            ],
            "明天",
            &[("明天", "再")],
        );
        assert_eq!(out, vec!["再", "在"]);
    }

    #[test]
    fn no_context_leaves_the_list_alone() {
        let out = apply(
            vec![
                candidate("sentence", 0, 10, "很难用", 0.0),
                candidate("phrase", 0, 2, "和", 20.0),
            ],
            "",
            &[("变得", "和")],
        );
        assert_eq!(out, vec!["很难用", "和"]);
    }
}
