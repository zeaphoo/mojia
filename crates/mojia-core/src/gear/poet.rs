//! Poet: sentence-making engine using word graphs.
//!
//! Mirrors librime's `rime/gear/poet.h` and `rime/gear/poet.cc`
//!
//! Builds sentences from a word graph using dynamic programming or beam search.
//! Supports multiple sentence output with cutoff threshold.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use crate::dict_entry::{DictEntry, DictEntryList};
use crate::gear::grammar::{self, Grammar};
use crate::gear::translator_commons::Sentence;

/// Default cost of one more word in a sentence (see
/// [`TranslatorOptions::word_penalty`](crate::gear::TranslatorOptions)).
///
/// Sized so that the composer keeps rime-ice's sentences; it is configurable
/// through `script_translator.word_penalty` for experiments and for a future
/// language model, whose scores are added on the same scale.
pub const DEFAULT_WORD_PENALTY: f64 = 50.0;

/// Word graph: maps start position → (end position → entry list)
pub type WordGraph = HashMap<usize, HashMap<usize, DictEntryList>>;

/// A line in the sentence composition (linked list node).
#[derive(Debug, Clone)]
pub struct Line {
    pub entry: Option<Arc<DictEntry>>,
    pub predecessor: Option<Box<Line>>,
    pub weight: f64,
    pub end_pos: usize,
}

impl Line {
    fn empty() -> Self {
        Line {
            entry: None,
            predecessor: None,
            weight: 0.0,
            end_pos: 0,
        }
    }

    fn extend(&self, entry: Arc<DictEntry>, end_pos: usize, weight: f64) -> Self {
        Line {
            entry: Some(entry),
            predecessor: Some(Box::new(self.clone())),
            weight,
            end_pos,
        }
    }

    /// Collect all entries in forward order.
    fn components(&self) -> Vec<Arc<DictEntry>> {
        let mut entries = Vec::new();
        let mut current = self;
        while let Some(ref entry) = current.entry {
            entries.push(entry.clone());
            match &current.predecessor {
                Some(pred) => current = pred,
                None => break,
            }
        }
        entries.reverse();
        entries
    }

    /// Get the text of the last word.
    fn last_word(&self) -> &str {
        self.entry.as_ref().map(|e| e.text.as_str()).unwrap_or("")
    }

    /// The word immediately before this line's last word.
    ///
    /// A bigram model only needs this one word; passing the concatenation of
    /// the last two words made it impossible to ask "what follows X".
    fn previous_word(&self) -> String {
        let mut words = self.components();
        words.pop();
        words
            .pop()
            .map(|entry| entry.text.clone())
            .unwrap_or_default()
    }

    /// Count words in the line.
    fn word_count(&self) -> usize {
        let mut count = 0;
        let mut current = self;
        while current.entry.is_some() {
            count += 1;
            match &current.predecessor {
                Some(pred) => current = pred,
                None => break,
            }
        }
        count
    }

    /// Get word lengths vector for left-associate comparison.
    fn word_lengths(&self) -> Vec<usize> {
        self.components()
            .iter()
            .map(|e| e.text.chars().count())
            .collect()
    }

    /// Build a Sentence from this line.
    fn to_sentence(&self) -> Sentence {
        let entries = self.components();
        Sentence::from_entries(&entries)
    }
}

/// Line comparator function type. Returns true if `one` is better than `other`.
pub type LineCompare = fn(&Line, &Line) -> bool;

/// Poet: builds sentences from a word graph.
pub struct Poet {
    compare: LineCompare,
    grammar: Option<std::sync::Arc<dyn Grammar>>,
    /// Subtracted once per word when building sentences.
    word_penalty: f64,
}

impl Poet {
    /// Compare by weight (default for script/phonetic input).
    pub fn compare_weight(one: &Line, other: &Line) -> bool {
        one.weight > other.weight
    }

    /// Left-associate compare (for table/shape-based input).
    /// Prefers: higher weight → fewer words → lexicographically larger word lengths.
    pub fn left_associate_compare(one: &Line, other: &Line) -> bool {
        if (one.weight - other.weight).abs() > 1e-6 {
            return one.weight > other.weight;
        }
        let one_count = one.word_count();
        let other_count = other.word_count();
        if one_count != other_count {
            return one_count < other_count;
        }
        one.word_lengths() > other.word_lengths()
    }

    pub fn new(compare: LineCompare) -> Self {
        Poet {
            compare,
            grammar: None,
            word_penalty: DEFAULT_WORD_PENALTY,
        }
    }

    pub fn with_grammar(compare: LineCompare, grammar: std::sync::Arc<dyn Grammar>) -> Self {
        Poet {
            compare,
            grammar: Some(grammar),
            word_penalty: DEFAULT_WORD_PENALTY,
        }
    }

    /// Override the per-word cost (see [`DEFAULT_WORD_PENALTY`]).
    pub fn with_penalty(mut self, penalty: f64) -> Self {
        self.word_penalty = penalty.max(0.0);
        self
    }

    /// Make a single sentence from the word graph using dynamic programming.
    pub fn make_sentence(
        &self,
        graph: &WordGraph,
        total_length: usize,
        preceding_text: &str,
    ) -> Option<Sentence> {
        if graph.is_empty() || total_length == 0 {
            return None;
        }

        let mut states: HashMap<usize, Line> = HashMap::new();
        states.insert(0, Line::empty());

        for start in 0..total_length {
            let source = match states.get(&start) {
                Some(line) => line.clone(),
                None => continue,
            };

            let ends = match graph.get(&start) {
                Some(ends) => ends,
                None => continue,
            };

            for (&end, entry_list) in ends {
                // Skip single-word spans (librime excludes whole-input single words)
                if start == 0 && end == total_length {
                    continue;
                }

                for entry in entry_list {
                    let context = if source.entry.is_none() {
                        preceding_text.to_string()
                    } else {
                        source.previous_word()
                    };

                    let is_rear = end == total_length;
                    let weight = source.weight
                        + grammar::evaluate_weight(
                            self.grammar.as_deref(),
                            &context,
                            &entry.text,
                            entry.weight.max(1.0).ln(),
                            is_rear,
                        );

                    let new_line = source.extend(entry.clone(), end, weight);

                    match states.get(&end) {
                        Some(existing) if !(self.compare)(&new_line, existing) => {}
                        _ => {
                            states.insert(end, new_line);
                        }
                    }
                }
            }
        }

        states.remove(&total_length).map(|line| line.to_sentence())
    }

    /// Make multiple sentences from the word graph using beam search.
    pub fn make_sentences(
        &self,
        graph: &WordGraph,
        total_length: usize,
        preceding_text: &str,
        max_sentences: usize,
        cutoff_threshold: f64,
    ) -> VecDeque<Sentence> {
        if graph.is_empty() || total_length == 0 || max_sentences == 0 {
            return VecDeque::new();
        }

        let beam_width = max_sentences * 3;

        // State: position → list of candidate lines (sorted by weight desc)
        let mut states: HashMap<usize, Vec<Line>> = HashMap::new();
        states.insert(0, vec![Line::empty()]);

        for start in 0..total_length {
            let sources = match states.get(&start) {
                Some(lines) => lines.clone(),
                None => continue,
            };

            let ends = match graph.get(&start) {
                Some(ends) => ends,
                None => continue,
            };

            for source in &sources {
                for (&end, entry_list) in ends {
                    if start == 0 && end == total_length {
                        continue;
                    }

                    for entry in entry_list {
                        let context = if source.entry.is_none() {
                            preceding_text.to_string()
                        } else {
                            source.previous_word()
                        };

                        let is_rear = end == total_length;
                        let weight = source.weight
                            + grammar::evaluate_weight(
                                self.grammar.as_deref(),
                                &context,
                                &entry.text,
                                entry.weight.max(1.0).ln(),
                                is_rear,
                            )
                            - self.word_penalty;

                        let new_line = source.extend(entry.clone(), end, weight);

                        let target = states.entry(end).or_default();
                        target.push(new_line);

                        // Prune to beam width
                        if target.len() > beam_width {
                            target.sort_by(|a, b| {
                                b.weight
                                    .partial_cmp(&a.weight)
                                    .unwrap_or(std::cmp::Ordering::Equal)
                            });
                            target.truncate(beam_width);
                        }
                    }
                }
            }
        }

        // Extract sentences from final position
        let mut final_lines = states.remove(&total_length).unwrap_or_default();
        final_lines.sort_by(|a, b| {
            b.weight
                .partial_cmp(&a.weight)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        // Deduplicate by text
        let mut seen_texts = std::collections::HashSet::new();
        let mut sentences = VecDeque::new();
        let mut prev_weight: Option<f64> = None;
        let mut threshold = cutoff_threshold;

        for line in final_lines {
            if sentences.len() >= max_sentences {
                break;
            }

            let sentence = line.to_sentence();
            let text = &sentence.phrase.candidate.text;

            if !seen_texts.insert(text.clone()) {
                continue;
            }

            // Apply cutoff: stop if weight drops too much below previous
            if let Some(prev) = prev_weight {
                let diff = prev - line.weight;
                if diff > threshold {
                    break;
                }
                threshold *= 1.0 - 1.0 / max_sentences as f64;
            }
            prev_weight = Some(line.weight);

            sentences.push_back(sentence);
        }

        sentences
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syllable_id::Code;

    fn make_entry(text: &str, weight: f64) -> Arc<DictEntry> {
        Arc::new(DictEntry::new(text, Code::default(), weight))
    }

    fn make_test_graph() -> WordGraph {
        // Graph for "wo shi zhong guo ren" (6 syllable positions)
        // Edges: 0→1 "我", 0→2 "我是", 1→2 "是", 2→4 "中国", 2→3 "中",
        //        3→4 "国", 4→5 "人", 4→6 "人民", 5→6 "人"
        let mut graph: WordGraph = HashMap::new();

        graph
            .entry(0)
            .or_default()
            .insert(1, vec![make_entry("我", 5.0)]);
        graph
            .entry(0)
            .or_default()
            .insert(2, vec![make_entry("我是", 4.0)]);
        graph
            .entry(1)
            .or_default()
            .insert(2, vec![make_entry("是", 4.5)]);
        graph
            .entry(2)
            .or_default()
            .insert(4, vec![make_entry("中国", 6.0)]);
        graph
            .entry(2)
            .or_default()
            .insert(3, vec![make_entry("中", 3.0)]);
        graph
            .entry(3)
            .or_default()
            .insert(4, vec![make_entry("国", 3.5)]);
        graph
            .entry(4)
            .or_default()
            .insert(5, vec![make_entry("人", 4.0)]);
        graph
            .entry(4)
            .or_default()
            .insert(6, vec![make_entry("人民", 5.5)]);
        graph
            .entry(5)
            .or_default()
            .insert(6, vec![make_entry("人", 4.0)]);

        graph
    }

    #[test]
    fn test_make_sentence_basic() {
        let poet = Poet::new(Poet::compare_weight);
        let graph = make_test_graph();

        let sentence = poet.make_sentence(&graph, 6, "");
        assert!(sentence.is_some(), "should produce a sentence");

        let s = sentence.unwrap();
        // Best path should use high-weight entries
        assert!(!s.phrase.candidate.text.is_empty());
        assert!(s.phrase.candidate.text.contains("我"));
    }

    #[test]
    fn word_penalty_decides_between_fewer_and_more_words() {
        // The same input covered by two words (`甲乙` + `丙`) or three (`甲` +
        // `乙` + `丙`), all equally frequent. Summing `ln(weight)` prefers the
        // three-word split (one more term); the per-word cost is what makes
        // the composer keep the longer phrase.
        let mut graph: WordGraph = HashMap::new();
        graph
            .entry(0)
            .or_default()
            .insert(2, vec![make_entry("甲乙", 1e6)]);
        graph
            .entry(0)
            .or_default()
            .insert(1, vec![make_entry("甲", 1e6)]);
        graph
            .entry(1)
            .or_default()
            .insert(2, vec![make_entry("乙", 1e6)]);
        graph
            .entry(2)
            .or_default()
            .insert(3, vec![make_entry("丙", 1e6)]);

        let cheap = Poet::new(Poet::compare_weight).with_penalty(0.0);
        let sentences = cheap.make_sentences(&graph, 3, "", 1, f64::MAX);
        let texts: Vec<&str> = sentences[0]
            .components
            .iter()
            .map(|phrase| phrase.candidate.text.as_str())
            .collect();
        assert_eq!(texts, vec!["甲", "乙", "丙"], "no penalty: three words");

        let expensive = Poet::new(Poet::compare_weight).with_penalty(50.0);
        let sentences = expensive.make_sentences(&graph, 3, "", 1, f64::MAX);
        let texts: Vec<&str> = sentences[0]
            .components
            .iter()
            .map(|phrase| phrase.candidate.text.as_str())
            .collect();
        assert_eq!(texts, vec!["甲乙", "丙"], "penalty: two words");
    }

    #[test]
    fn test_make_sentence_empty_graph() {
        let poet = Poet::new(Poet::compare_weight);
        let graph: WordGraph = HashMap::new();

        assert!(poet.make_sentence(&graph, 5, "").is_none());
    }

    #[test]
    fn test_make_sentences_multiple() {
        let poet = Poet::new(Poet::compare_weight);
        let graph = make_test_graph();

        let sentences = poet.make_sentences(&graph, 6, "", 3, 10.0);
        assert!(
            !sentences.is_empty(),
            "should produce at least one sentence"
        );
        assert!(sentences.len() <= 3, "should not exceed max_sentences");
    }

    #[test]
    fn test_left_associate_compare() {
        let line_a = Line::empty().extend(make_entry("你好", 5.0), 2, 5.0);
        let line_b = Line::empty().extend(make_entry("你", 3.0), 1, 3.0).extend(
            make_entry("好", 3.0),
            2,
            6.0,
        );

        // line_b has higher weight (6.0 > 5.0)
        assert!(Poet::left_associate_compare(&line_b, &line_a));

        // Same weight: fewer words wins
        let line_c = Line::empty().extend(make_entry("你好", 5.0), 2, 5.0);
        let line_d = Line::empty().extend(make_entry("你", 2.5), 1, 2.5).extend(
            make_entry("好", 2.5),
            2,
            5.0,
        );

        // Same weight (5.0), line_c has 1 word, line_d has 2 words
        assert!(Poet::left_associate_compare(&line_c, &line_d));
    }

    #[test]
    fn test_line_components() {
        let line = Line::empty()
            .extend(make_entry("我", 5.0), 1, 5.0)
            .extend(make_entry("是", 4.0), 2, 9.0)
            .extend(make_entry("人", 3.0), 3, 12.0);

        let components = line.components();
        assert_eq!(components.len(), 3);
        assert_eq!(components[0].text, "我");
        assert_eq!(components[1].text, "是");
        assert_eq!(components[2].text, "人");
        assert_eq!(line.word_count(), 3);
    }

    #[test]
    fn test_sentence_dedup() {
        let poet = Poet::new(Poet::compare_weight);

        // Graph with duplicate paths producing same text
        let mut graph: WordGraph = HashMap::new();
        graph.entry(0).or_default().insert(
            1,
            vec![
                make_entry("你", 5.0),
                make_entry("你", 4.0), // duplicate
            ],
        );
        graph
            .entry(1)
            .or_default()
            .insert(2, vec![make_entry("好", 5.0)]);

        let sentences = poet.make_sentences(&graph, 2, "", 5, 100.0);
        // Should deduplicate "你好"
        let texts: Vec<&str> = sentences
            .iter()
            .map(|s| s.phrase.candidate.text.as_str())
            .collect();
        let unique_count = texts.iter().collect::<std::collections::HashSet<_>>().len();
        assert_eq!(
            texts.len(),
            unique_count,
            "sentences should be deduplicated"
        );
    }
}
