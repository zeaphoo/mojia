//! FilterCommons: common filter utilities.
//!
//! Mirrors librime's `rime/gear/filter_commons.h`

use std::sync::Arc;

use crate::candidate::Candidate;

/// Common utilities for filter implementations.

/// Check if a candidate's text matches a given prefix.
pub fn has_prefix(candidate: &Arc<Candidate>, prefix: &str) -> bool {
    candidate.text.starts_with(prefix)
}

/// Check if a candidate's text contains a substring.
pub fn contains(candidate: &Arc<Candidate>, substring: &str) -> bool {
    candidate.text.contains(substring)
}

/// Check if a candidate's text matches a regex pattern.
pub fn matches_pattern(candidate: &Arc<Candidate>, pattern: &regex::Regex) -> bool {
    pattern.is_match(&candidate.text)
}

/// Filter candidates by text length.
pub fn by_length(candidates: &mut Vec<Arc<Candidate>>, min: usize, max: usize) {
    candidates.retain(|c| {
        let len = c.text.len();
        len >= min && len <= max
    });
}

/// Sort candidates by text length (shortest first).
pub fn sort_by_length(candidates: &mut Vec<Arc<Candidate>>) {
    candidates.sort_by(|a, b| a.text.len().cmp(&b.text.len()));
}

/// Sort candidates by quality (highest first).
pub fn sort_by_quality(candidates: &mut Vec<Arc<Candidate>>) {
    candidates.sort_by(|a, b| {
        b.quality
            .partial_cmp(&a.quality)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
}
