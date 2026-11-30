//! Grammar: language grammar interface for contextual scoring.
//!
//! Mirrors librime's `rime/gear/grammar.h`

use std::sync::Arc;

use crate::candidate::Candidate;

const GRAMMAR_PENALTY: f64 = -13.8155; // log(1e-6)

/// A grammar that provides contextual scoring for sentence building.
pub trait Grammar: Send + Sync + std::fmt::Debug {
    /// Evaluate the weight of a word given preceding context.
    /// Returns a score adjustment (typically negative penalty without real grammar).
    fn evaluate(&self, context: &str, word: &str, base_weight: f64, is_rear: bool) -> f64;

    /// Check if a sequence of candidates is grammatically valid.
    fn check(&self, candidates: &[Arc<Candidate>]) -> bool {
        let _ = candidates;
        true
    }
}

/// Default grammar: applies a fixed penalty (no real language model).
#[derive(Debug)]
pub struct DefaultGrammar;

impl DefaultGrammar {
    pub fn new() -> Self {
        DefaultGrammar
    }
}

impl Grammar for DefaultGrammar {
    fn evaluate(&self, _context: &str, _word: &str, base_weight: f64, _is_rear: bool) -> f64 {
        base_weight + GRAMMAR_PENALTY
    }
}

/// Evaluate weight with optional grammar.
/// Without grammar, applies the fixed penalty.
pub fn evaluate_weight(
    grammar: Option<&dyn Grammar>,
    context: &str,
    word: &str,
    base_weight: f64,
    is_rear: bool,
) -> f64 {
    match grammar {
        Some(g) => g.evaluate(context, word, base_weight, is_rear),
        // No language model: keep the dictionary score. The poet adds its
        // own word-count preference instead of a fixed grammar penalty.
        None => base_weight,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_grammar_penalty() {
        let g = DefaultGrammar::new();
        let score = g.evaluate("context", "word", 5.0, false);
        assert!((score - (5.0 + GRAMMAR_PENALTY)).abs() < 1e-10);
    }

    #[test]
    fn test_evaluate_without_grammar() {
        let score = evaluate_weight(None, "ctx", "word", 3.0, true);
        assert!((score - 3.0).abs() < 1e-10);
    }
}
