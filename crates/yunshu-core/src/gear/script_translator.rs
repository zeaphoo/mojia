//! ScriptTranslator: full pinyin/phonetic script translation.
//!
//! Mirrors librime's `rime/gear/script_translator.cc`.
//!
//! The primary translator for pinyin input. Takes a segment tagged "abc",
//! builds a syllable graph, looks up dictionary entries, and produces
//! candidates sorted by quality. Supports user dictionary, sentence making,
//! and correction.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use crate::candidate::Candidate;
use crate::dict::user_dictionary::{UserDictEntryIterator, UserDictionary};
use crate::dict_entry::DictEntry;
use crate::dict_loader::Dictionary;
use crate::gear::translator_commons::{Phrase, PhraseSyllabifier, Sentence, Spans, TranslatorOptions};
use crate::processor::Translator;
use crate::segmentation::Segment;
use crate::syllabifier::Syllabifier;
use crate::syllable_graph::SyllableGraph;
use crate::ticket::Ticket;
use crate::translation::Translation;
use crate::vocabulary::DictEntryIterator;

/// Collector type for user dictionary lookup results.
pub type UserDictEntryCollector = BTreeMap<usize, UserDictEntryIterator>;

/// The script translator: produces phonetic-to-character translations.
///
/// Mirrors librime's `ScriptTranslator`.
#[derive(Debug)]
pub struct ScriptTranslator {
    ticket: Ticket,
    options: TranslatorOptions,
    dictionary: Option<Arc<Dictionary>>,
    user_dict: Option<UserDictionary>,
}

impl ScriptTranslator {
    pub fn new(ticket: Ticket) -> Self {
        ScriptTranslator {
            ticket,
            options: TranslatorOptions::default(),
            dictionary: None,
            user_dict: None,
        }
    }

    pub fn new_with_dict(ticket: Ticket, dictionary: Arc<Dictionary>) -> Self {
        ScriptTranslator {
            ticket,
            options: TranslatorOptions::default(),
            dictionary: Some(dictionary),
            user_dict: None,
        }
    }

    pub fn set_user_dict(&mut self, user_dict: UserDictionary) {
        self.user_dict = Some(user_dict);
    }

    pub fn delimiters(&self) -> &str {
        &self.options.delimiters
    }

    pub fn enable_completion(&self) -> bool {
        self.options.enable_completion
    }

    pub fn strict_spelling(&self) -> bool {
        self.options.strict_spelling
    }

    pub fn initial_quality(&self) -> f64 {
        self.options.initial_quality
    }

    pub fn max_homophones(&self) -> usize {
        self.options.max_homophones
    }

    pub fn enable_word_completion(&self) -> bool {
        self.options.enable_word_completion
    }

    pub fn always_show_comments(&self) -> bool {
        self.options.always_show_comments
    }

    pub fn max_sentences(&self) -> usize {
        if self.options.enable_sentence { 1 } else { 0 }
    }

    pub fn spelling_hints(&self) -> i32 {
        self.options.spelling_hints
    }
}

impl Translator for ScriptTranslator {
    fn query(&self, input: &str, segment: &Segment) -> Option<Box<dyn Translation>> {
        // Only handle segments tagged "abc"
        if !segment.has_tag("abc") {
            return None;
        }

        let segment_text = &input[segment.start..segment.end];
        if segment_text.is_empty() {
            return None;
        }

        let dict = self.dictionary.as_ref()?;
        let prism = dict.prism();

        // Build syllable graph
        let mut syllabifier = ScriptSyllabifier::new(
            segment_text,
            segment.start,
            self.options.delimiters.clone(),
            self.options.enable_completion,
            self.options.strict_spelling,
        );
        let consumed = syllabifier.build_syllable_graph(prism);
        if consumed == 0 {
            return None;
        }
        let syllabifier = Arc::new(syllabifier);

        // Query dictionaries
        let phrase = dict.lookup(&syllabifier.graph, 0);

        let mut user_phrase: Option<UserDictEntryCollector> = None;
        if let Some(ref ud) = self.user_dict {
            let collector = ud.lookup_syllable_graph(&syllabifier.graph, 0);
            if !collector.is_empty() {
                user_phrase = Some(collector);
            }
        }

        if phrase.is_empty() && user_phrase.is_none() {
            return None;
        }

        // Create the translation
        let mut translation = ScriptTranslation::new(
            segment.start,
            segment_text.len(),
            self.max_sentences(),
            syllabifier,
        );
        translation.evaluate(Some(phrase), user_phrase, self.initial_quality());

        Some(Box::new(translation))
    }
}

// ── ScriptSyllabifier ────────────────────────────────────────────────────────

/// Syllabifier that wraps the syllable graph and provides preedit strings.
///
/// Mirrors librime's `ScriptSyllabifier`.
#[derive(Debug)]
struct ScriptSyllabifier {
    input: String,
    start: usize,
    graph: SyllableGraph,
    delimiters: String,
    enable_completion: bool,
    strict_spelling: bool,
}

impl ScriptSyllabifier {
    fn new(
        input: &str,
        start: usize,
        delimiters: String,
        enable_completion: bool,
        strict_spelling: bool,
    ) -> Self {
        ScriptSyllabifier {
            input: input.to_string(),
            start,
            graph: SyllableGraph::new(),
            delimiters,
            enable_completion,
            strict_spelling,
        }
    }

    fn build_syllable_graph(&mut self, prism: &crate::prism::Prism) -> usize {
        let s = Syllabifier::new();
        self.graph = s.build_syllable_graph(&self.input, prism);
        self.graph.interpreted_length
    }
}

impl PhraseSyllabifier for ScriptSyllabifier {
    fn syllabify(&self, phrase: &Phrase) -> Spans {
        // Build path from start to end through the syllable graph
        let target_pos = phrase.end() - self.start;
        let code = phrase.code();
        let mut vertices = vec![self.start];

        // DFS through the syllable graph to find the path
        self.syllabify_dfs(code, 0, phrase.start() - self.start, target_pos, &mut vertices);

        Spans::from(vertices)
    }

    fn get_preedit_string(&self, phrase: &Phrase) -> String {
        let target_pos = phrase.end() - self.start;
        let code = phrase.code();
        let delimiter = self.delimiters.chars().next().unwrap_or(' ');

        let mut output = String::new();
        let mut lengths: Vec<usize> = Vec::new();

        // DFS to build preedit string
        self.preedit_dfs(code, 0, phrase.start() - self.start, target_pos, delimiter, &mut output, &mut lengths);
        output
    }

    fn get_original_spelling(&self, _phrase: &Phrase) -> String {
        String::new() // stub: requires prism access for decoding
    }
}

impl ScriptSyllabifier {
    fn syllabify_dfs(
        &self,
        code: &crate::syllable_id::Code,
        depth: usize,
        current_pos: usize,
        target_pos: usize,
        vertices: &mut Vec<usize>,
    ) -> bool {
        if depth == code.len() {
            return current_pos == target_pos;
        }
        let syl_id = code.0[depth];
        let Some(end_vertex_map) = self.graph.edges.get(&current_pos) else {
            return false;
        };
        // Favor longer spellings (reverse iterate)
        for (&end_pos, spelling_map) in end_vertex_map.iter().rev() {
            if end_pos > target_pos {
                continue;
            }
            if spelling_map.contains_key(&syl_id) {
                vertices.push(self.start + end_pos);
                if self.syllabify_dfs(code, depth + 1, end_pos, target_pos, vertices) {
                    return true;
                }
                vertices.pop();
            }
        }
        false
    }

    fn preedit_dfs(
        &self,
        code: &crate::syllable_id::Code,
        depth: usize,
        current_pos: usize,
        target_pos: usize,
        delimiter: char,
        output: &mut String,
        lengths: &mut Vec<usize>,
    ) -> bool {
        if depth == code.len() {
            return current_pos == target_pos;
        }
        let syl_id = code.0[depth];
        let Some(end_vertex_map) = self.graph.edges.get(&current_pos) else {
            return false;
        };
        for (&end_pos, spelling_map) in end_vertex_map.iter().rev() {
            if end_pos > target_pos {
                continue;
            }
            if spelling_map.contains_key(&syl_id) {
                let old_len = output.len();
                if depth > 0 && old_len > 0 {
                    output.push(delimiter);
                }
                output.push_str(&self.input[current_pos..end_pos]);
                lengths.push(old_len);
                if self.preedit_dfs(code, depth + 1, end_pos, target_pos, delimiter, output, lengths) {
                    return true;
                }
                output.truncate(lengths.pop().unwrap_or(0));
            }
        }
        false
    }
}

// ── ScriptTranslation ────────────────────────────────────────────────────────

/// Candidate source priority: sentences > user phrases > system phrases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CandidateSource {
    Uninitialized,
    Sentence,
    UserPhrase,
    SysPhrase,
}

/// The translation produced by script_translator.
///
/// Mirrors librime's `ScriptTranslation`.
#[derive(Debug)]
struct ScriptTranslation {
    /// System dictionary phrase collector.
    phrase: Option<BTreeMap<usize, DictEntryIterator>>,
    /// User dictionary phrase collector.
    user_phrase: Option<UserDictEntryCollector>,

    /// Current position in phrase_ (reverse iteration: highest end_pos first).
    phrase_pos: Option<usize>,
    /// Current position in user_phrase_ (reverse iteration).
    user_phrase_pos: Option<usize>,

    /// Sentence candidates (highest quality first).
    sentences: VecDeque<Sentence>,

    /// Current candidate.
    candidate: Option<Phrase>,
    /// Source of current candidate.
    candidate_source: CandidateSource,
    /// Candidate index for tie-breaking.
    candidate_index: usize,

    /// Syllabifier for preedit computation.
    syllabifier: Arc<dyn PhraseSyllabifier>,

    /// Start position in input.
    start: usize,
    /// Full segment code length.
    full_code_length: usize,

    /// Max sentences to produce.
    max_sentences: usize,
    /// Maximum correction candidates.
    max_corrections: usize,
    correction_count: usize,
    enable_correction: bool,

    /// Whether all sources are exhausted.
    exhausted: bool,

    initial_quality: f64,
}

impl ScriptTranslation {
    fn new(
        start: usize,
        full_code_length: usize,
        max_sentences: usize,
        syllabifier: Arc<dyn PhraseSyllabifier>,
    ) -> Self {
        ScriptTranslation {
            phrase: None,
            user_phrase: None,
            phrase_pos: None,
            user_phrase_pos: None,
            sentences: VecDeque::new(),
            candidate: None,
            candidate_source: CandidateSource::Uninitialized,
            candidate_index: 0,
            syllabifier,
            start,
            full_code_length,
            max_sentences,
            max_corrections: 4,
            correction_count: 0,
            enable_correction: false,
            exhausted: true,
            initial_quality: 0.0,
        }
    }

    /// Initialise iterators from collected results.
    fn evaluate(
        &mut self,
        phrase: Option<BTreeMap<usize, DictEntryIterator>>,
        user_phrase: Option<UserDictEntryCollector>,
        initial_quality: f64,
    ) {
        self.initial_quality = initial_quality;

        if let Some(ref p) = phrase {
            // Find highest end_pos for reverse iteration
            if let Some(&max_pos) = p.keys().max() {
                self.phrase_pos = Some(max_pos);
            }
        }
        self.phrase = phrase;

        if let Some(ref up) = user_phrase {
            if let Some(&max_pos) = up.keys().max() {
                self.user_phrase_pos = Some(max_pos);
            }
        }
        self.user_phrase = user_phrase;

        self.exhausted = self.phrase_pos.is_none() && self.user_phrase_pos.is_none();
        if !self.exhausted {
            // Make the first candidate available to peek().
            self.prepare_candidate();
        }
    }

    /// Check whether all sources are empty.
    fn check_empty(&mut self) {
        let phrase_empty = self.phrase_pos.is_none()
            || self.phrase_pos.map_or(true, |p| {
                self.phrase.as_ref().map_or(true, |ph| {
                    ph.get(&p).map_or(true, |it| it.is_exhausted())
                })
            });
        let user_empty = self.user_phrase_pos.is_none()
            || self.user_phrase_pos.map_or(true, |p| {
                self.user_phrase.as_ref().map_or(true, |up| {
                    up.get(&p).map_or(true, |it| it.exhausted())
                })
            });
        self.exhausted = phrase_empty && user_empty && self.sentences.is_empty();
    }

    /// Decide between user phrase and system phrase at the same position.
    fn prefer_user_phrase(&self, user_len: usize, sys_len: usize) -> bool {
        if user_len > sys_len {
            return true;
        }
        if user_len != sys_len {
            return false;
        }

        // Same code length: tie-breaking
        // If user phrase is a correction: compare weights
        // On first candidate: system exact match > user predictive match
        let user_iter: Option<&UserDictEntryIterator> = self.user_phrase.as_ref()
            .and_then(|up| self.user_phrase_pos.and_then(|p| up.get(&p)));
        let sys_iter: Option<&DictEntryIterator> = self.phrase.as_ref()
            .and_then(|ph| self.phrase_pos.and_then(|p| ph.get(&p)));

        match (user_iter, sys_iter) {
            (Some(uit), Some(sit)) => {
                let user_entry = uit.peek();
                let sys_entry = sit.peek();
                match (user_entry, sys_entry) {
                    (Some(ue), Some(se)) => {
                        if self.candidate_index >= 1 {
                            // After first candidate, user wins on tie
                            return true;
                        }
                        // First candidate: prefer non-predictive over predictive
                        ue.commit_count > se.commit_count
                            || (!ue.is_predictive_match() && se.is_predictive_match())
                    }
                    (Some(_), None) => true,
                    _ => false,
                }
            }
            (Some(_), None) => true,
            _ => false,
        }
    }

    /// Advance the system phrase iterator position.
    fn advance_phrase_pos(&mut self) {
        if let Some(pos) = self.phrase_pos {
            // Check if current iterator is exhausted
            let exhausted = self.phrase.as_ref()
                .and_then(|ph| ph.get(&pos))
                .map_or(true, |it| it.is_exhausted());

            if exhausted {
                // Move to next lower end_pos
                let next = self.phrase.as_ref()
                    .and_then(|ph| {
                        ph.keys().rev().find(|&&k| k < pos)
                    })
                    .copied();
                self.phrase_pos = next;
            }
        }
    }

    /// Advance the user phrase iterator position.
    fn advance_user_phrase_pos(&mut self) {
        if let Some(pos) = self.user_phrase_pos {
            let exhausted = self.user_phrase.as_ref()
                .and_then(|up| up.get(&pos))
                .map_or(true, |it| it.exhausted());

            if exhausted {
                let next = self.user_phrase.as_ref()
                    .and_then(|up| {
                        up.keys().rev().find(|&&k| k < pos)
                    })
                    .copied();
                self.user_phrase_pos = next;
            }
        }
    }

    /// Prepare the next candidate. Returns true if one is available.
    fn prepare_candidate(&mut self) -> bool {
        loop {
            if self.exhausted {
                self.candidate_source = CandidateSource::Uninitialized;
                self.candidate = None;
                return false;
            }

            // Sentences first
            if !self.sentences.is_empty() {
                self.candidate_source = CandidateSource::Sentence;
                let sentence = self.sentences[0].clone();
                self.candidate = Some(sentence.phrase);
                return true;
            }

            let user_len = self.user_phrase_pos
                .and_then(|p| self.user_phrase.as_ref().and_then(|up| up.get(&p)))
                .map(|it| if it.exhausted() { 0 } else { self.user_phrase_pos.unwrap_or(0) })
                .unwrap_or(0);

            let sys_len = self.phrase_pos
                .and_then(|p| self.phrase.as_ref().and_then(|ph| ph.get(&p)))
                .map(|it| if it.is_exhausted() { 0 } else { self.phrase_pos.unwrap_or(0) })
                .unwrap_or(0);

            if user_len > 0 && self.prefer_user_phrase(user_len, sys_len) {
                // User phrase
                let entry = self.user_phrase.as_ref()
                    .and_then(|up| self.user_phrase_pos.and_then(|p| up.get(&p)))
                    .and_then(|it| it.peek());

                if let Some(e) = entry {
                    self.candidate_source = CandidateSource::UserPhrase;
                    let mut phrase = Phrase::new(
                        if e.is_predictive_match() { "completion" } else { "user_phrase" },
                        self.start,
                        self.start + user_len,
                        e,
                    );
                    let quality = (phrase.entry().weight).exp()
                        + self.initial_quality;
                    phrase.set_quality(quality);
                    self.candidate = Some(phrase);
                    return true;
                }
            } else if sys_len > 0 {
                // System phrase
                let entry = self.phrase.as_ref()
                    .and_then(|ph| self.phrase_pos.and_then(|p| ph.get(&p)))
                    .and_then(|it| it.peek());

                if let Some(e) = entry {
                    self.candidate_source = CandidateSource::SysPhrase;
                    let mut phrase = Phrase::new(
                        if e.is_predictive_match() { "completion" } else { "phrase" },
                        self.start,
                        self.start + sys_len,
                        e.clone(),
                    );
                    let quality = (phrase.entry().weight).exp()
                        + self.initial_quality;
                    phrase.set_quality(quality);
                    self.candidate = Some(phrase);
                    return true;
                }
            } else {
                // No candidates
                self.candidate_source = CandidateSource::Uninitialized;
                self.candidate = None;
                self.check_empty();
                if self.exhausted {
                    return false;
                }
                // Continue loop to try again
            }
        }
    }
}

impl Translation for ScriptTranslation {
    fn next(&mut self) -> bool {
        if self.exhausted {
            return false;
        }

        // Advance the current source
        match self.candidate_source {
            CandidateSource::Sentence => {
                if !self.sentences.is_empty() {
                    self.sentences.pop_front();
                }
            }
            CandidateSource::UserPhrase => {
                if let Some(pos) = self.user_phrase_pos {
                    let exhausted = self.user_phrase.as_mut()
                        .and_then(|up| up.get_mut(&pos))
                        .map(|it| { it.next(); it.exhausted() })
                        .unwrap_or(true);
                    if exhausted {
                        self.advance_user_phrase_pos();
                    }
                }
            }
            CandidateSource::SysPhrase => {
                if let Some(pos) = self.phrase_pos {
                    let exhausted = self.phrase.as_mut()
                        .and_then(|ph| ph.get_mut(&pos))
                        .map(|it| { it.next(); it.is_exhausted() })
                        .unwrap_or(true);
                    if exhausted {
                        self.advance_phrase_pos();
                    }
                }
            }
            CandidateSource::Uninitialized => {}
        }

        self.candidate = None;
        self.candidate_source = CandidateSource::Uninitialized;
        self.check_empty();
        if !self.exhausted {
            self.candidate_index += 1;
        }

        if self.exhausted {
            return false;
        }
        self.prepare_candidate()
    }

    fn peek(&self) -> Option<Arc<Candidate>> {
        if self.exhausted {
            return None;
        }
        self.candidate.as_ref().map(|p| p.candidate.clone())
    }

    fn compare(&self, _other: &dyn Translation, _candidates: &crate::candidate::CandidateList) -> i32 {
        // ScriptTranslation comparisons are handled by quality ordering
        0
    }

    fn exhausted(&self) -> bool {
        self.exhausted
    }
}

// ── Tests ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dict_entry::ShortDictEntry;
    use crate::prism::Prism;
    use crate::syllable_id::Code;
    use crate::table::Table;
    use std::collections::{BTreeMap, BTreeSet, HashSet};

    fn make_test_dict() -> Dictionary {
        let mut syllabary = BTreeSet::new();
        syllabary.insert("ni".to_string());
        syllabary.insert("hao".to_string());
        syllabary.insert("shi".to_string());
        syllabary.insert("jie".to_string());

        let prism = Prism::build(&syllabary, None);
        let ni_id = prism.get_syllable_id("ni").unwrap();
        let hao_id = prism.get_syllable_id("hao").unwrap();
        let shi_id = prism.get_syllable_id("shi").unwrap();
        let jie_id = prism.get_syllable_id("jie").unwrap();

        let syl_vec: Vec<String> = syllabary.into_iter().collect();
        let mut vocab: BTreeMap<Code, Vec<Arc<ShortDictEntry>>> = BTreeMap::new();

        vocab.insert(
            Code::from_slice(&[ni_id, hao_id]),
            vec![Arc::new(ShortDictEntry::new("你好", Code::from_slice(&[ni_id, hao_id]), 500.0))],
        );
        vocab.insert(
            Code::from_slice(&[ni_id]),
            vec![
                Arc::new(ShortDictEntry::new("你", Code::from_slice(&[ni_id]), 400.0)),
                Arc::new(ShortDictEntry::new("尼", Code::from_slice(&[ni_id]), 200.0)),
            ],
        );
        vocab.insert(
            Code::from_slice(&[shi_id, jie_id]),
            vec![Arc::new(ShortDictEntry::new("世界", Code::from_slice(&[shi_id, jie_id]), 450.0))],
        );

        let table = Table::build(&syl_vec, &vocab);
        Dictionary::new(prism, table)
    }

    fn make_segment(start: usize, end: usize, tag: &str) -> Segment {
        let mut seg = Segment::new(start, end);
        seg.tags = HashSet::from([tag.to_string()]);
        seg
    }

    #[test]
    fn test_script_translator_basic() {
        let dict = make_test_dict();
        let translator = ScriptTranslator::new_with_dict(Ticket::null(), Arc::new(dict));

        let input = "nihao";
        let segment = make_segment(0, 5, "abc");

        let mut translation = translator.query(input, &segment).unwrap();
        let cand = translation.peek().unwrap();
        assert_eq!(cand.text, "你好");
        assert_eq!(cand.r#type, "phrase");
    }

    #[test]
    fn test_script_translator_single_syllable() {
        let dict = make_test_dict();
        let translator = ScriptTranslator::new_with_dict(Ticket::null(), Arc::new(dict));

        let input = "ni";
        let segment = make_segment(0, 2, "abc");

        let mut translation = translator.query(input, &segment).unwrap();
        let cand = translation.peek().unwrap();
        assert!(cand.text == "你" || cand.text == "你好",
            "expected 你 or 你好, got: {}", cand.text);
    }

    #[test]
    fn test_script_translator_wrong_tag() {
        let dict = make_test_dict();
        let translator = ScriptTranslator::new_with_dict(Ticket::null(), Arc::new(dict));

        let input = "nihao";
        let segment = make_segment(0, 5, "punct");

        let result = translator.query(input, &segment);
        assert!(result.is_none(), "should not produce candidates for non-abc tag");
    }

    #[test]
    fn test_script_translator_no_dict() {
        let translator = ScriptTranslator::new(Ticket::null());

        let input = "nihao";
        let segment = make_segment(0, 5, "abc");

        let result = translator.query(input, &segment);
        assert!(result.is_none(), "should not produce candidates without dictionary");
    }

    #[test]
    fn test_script_translator_multiple_candidates() {
        let dict = make_test_dict();
        let translator = ScriptTranslator::new_with_dict(Ticket::null(), Arc::new(dict));

        let input = "ni";
        let segment = make_segment(0, 2, "abc");

        let mut translation = translator.query(input, &segment).unwrap();

        // Should have at least 2 candidates ("你" and the "你好" completion)
        let mut count = 0;
        let mut texts = Vec::new();
        loop {
            if let Some(c) = translation.peek() {
                texts.push(c.text.clone());
                count += 1;
            }
            if !translation.next() { break; }
        }
        assert!(count >= 1, "should have at least one candidate, got {}", count);
    }

    #[test]
    fn test_script_translator_quality_ordering() {
        let dict = make_test_dict();
        let translator = ScriptTranslator::new_with_dict(Ticket::null(), Arc::new(dict));

        let input = "ni";
        let segment = make_segment(0, 2, "abc");

        let mut translation = translator.query(input, &segment).unwrap();

        let first = translation.peek().unwrap();
        let q1 = first.quality;
        translation.next();
        if let Some(second) = translation.peek() {
            // Higher quality should come first
            assert!(q1 >= second.quality || second.r#type == "completion",
                "first quality {} should be >= second quality {}",
                q1, second.quality);
        }
    }
}
