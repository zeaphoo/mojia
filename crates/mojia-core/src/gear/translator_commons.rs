//! TranslatorCommons: shared types for translators.
//!
//! Mirrors librime's `rime/gear/translator_commons.h`.
//!
//! Provides Phrase, Sentence, Spans, TranslatorOptions, and CommitEntry types
//! used by ScriptTranslator, TableTranslator, and other translators.

use std::sync::Arc;

use crate::candidate::{Candidate, ShadowCandidate};
use crate::dict_entry::DictEntry;
use crate::syllable_id::Code;
use crate::translation::Translation;

/// A Phrase is a Candidate wrapping a DictEntry.
///
/// Mirrors librime's `Phrase` — inherits from Candidate, adds entry() and code().
#[derive(Debug, Clone)]
pub struct Phrase {
    pub candidate: Arc<Candidate>,
    pub entry: Arc<DictEntry>,
}

impl Phrase {
    pub fn new(r#type: &str, start: usize, end: usize, entry: Arc<DictEntry>) -> Self {
        let candidate = Arc::new(Candidate {
            r#type: r#type.to_string(),
            start,
            end,
            quality: 0.0,
            text: entry.text.clone(),
            comment: String::new(),
            preedit: String::new(),
        });
        Phrase { candidate, entry }
    }

    /// The dict entry this phrase represents.
    pub fn entry(&self) -> &Arc<DictEntry> {
        &self.entry
    }

    /// The full code of the entry.
    pub fn code(&self) -> &Code {
        &self.entry.code
    }

    /// The full code of the entry (owned).
    pub fn code_owned(&self) -> Code {
        self.entry.code.clone()
    }

    /// Start position in the input.
    pub fn start(&self) -> usize {
        self.candidate.start
    }

    /// End position in the input.
    pub fn end(&self) -> usize {
        self.candidate.end
    }

    /// Set the quality score.
    pub fn set_quality(&mut self, quality: f64) {
        Arc::make_mut(&mut self.candidate).quality = quality;
    }

    /// Set the preedit string.
    pub fn set_preedit(&mut self, preedit: &str) {
        Arc::make_mut(&mut self.candidate).preedit = preedit.to_string();
    }

    /// Set the comment.
    pub fn set_comment(&mut self, comment: &str) {
        Arc::make_mut(&mut self.candidate).comment = comment.to_string();
    }

    /// Get the candidate type.
    pub fn r#type(&self) -> &str {
        &self.candidate.r#type
    }

    /// Create a ShadowCandidate from this phrase.
    pub fn shadow(
        &self,
        r#type: &str,
        text: &str,
        comment: &str,
        inherit_comment: bool,
    ) -> Arc<Candidate> {
        ShadowCandidate::new(&self.candidate, r#type, text, comment, inherit_comment)
    }
}

/// A Sentence is a phrase composed of sub-phrases.
///
/// Mirrors librime's `Sentence`.
#[derive(Debug, Clone)]
pub struct Sentence {
    pub phrase: Phrase,
    pub components: Vec<Phrase>,
    /// Optional syllabifier for preedit computation.
    pub syllabifier: Option<Arc<dyn PhraseSyllabifier>>,
}

impl Sentence {
    pub fn new(entry: Arc<DictEntry>, components: Vec<Phrase>) -> Self {
        let text = components
            .iter()
            .map(|p| p.candidate.text.as_str())
            .collect::<Vec<_>>()
            .join("");
        let start = components.first().map(|p| p.start()).unwrap_or(0);
        let end = components.last().map(|p| p.end()).unwrap_or(0);

        let phrase = Phrase {
            candidate: Arc::new(Candidate {
                r#type: "sentence".to_string(),
                start,
                end,
                quality: 0.0,
                text,
                comment: String::new(),
                preedit: String::new(),
            }),
            entry,
        };

        Sentence {
            phrase,
            components,
            syllabifier: None,
        }
    }

    /// Offset all positions by a given amount.
    pub fn offset(&mut self, delta: usize) {
        Arc::make_mut(&mut self.phrase.candidate).start += delta;
        Arc::make_mut(&mut self.phrase.candidate).end += delta;
        for comp in &mut self.components {
            Arc::make_mut(&mut comp.candidate).start += delta;
            Arc::make_mut(&mut comp.candidate).end += delta;
        }
    }

    /// Set the syllabifier for preedit computation.
    pub fn set_syllabifier(&mut self, syllabifier: Arc<dyn PhraseSyllabifier>) {
        self.syllabifier = Some(syllabifier);
    }

    /// Create a sentence from a list of dict entries.
    pub fn from_entries(entries: &[Arc<DictEntry>]) -> Self {
        let text = entries
            .iter()
            .map(|e| e.text.as_str())
            .collect::<Vec<_>>()
            .join("");
        let dummy_entry = entries
            .first()
            .cloned()
            .unwrap_or_else(|| Arc::new(DictEntry::new("", Code::new(), 0.0)));
        let components: Vec<Phrase> = entries
            .iter()
            .map(|e| Phrase::new("phrase", 0, 0, e.clone()))
            .collect();

        let phrase = Phrase {
            candidate: Arc::new(Candidate {
                r#type: "sentence".to_string(),
                start: 0,
                end: text.len(),
                quality: 0.0,
                text,
                comment: String::new(),
                preedit: String::new(),
            }),
            entry: dummy_entry,
        };

        Sentence {
            phrase,
            components,
            syllabifier: None,
        }
    }
}

/// Syllable boundary information for a candidate.
#[derive(Debug, Clone, Default)]
pub struct Spans {
    pub spans: Vec<usize>,
}

impl Spans {
    pub fn new() -> Self {
        Spans { spans: Vec::new() }
    }

    pub fn from(spans: Vec<usize>) -> Self {
        Spans { spans }
    }

    pub fn len(&self) -> usize {
        self.spans.len()
    }

    pub fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }

    pub fn add(&mut self, pos: usize) {
        self.spans.push(pos);
    }

    pub fn set_vertices(&mut self, vertices: Vec<usize>) {
        self.spans = vertices;
    }

    pub fn add_span(&mut self, start: usize, end: usize) {
        if !self.spans.contains(&start) {
            self.spans.push(start);
            self.spans.sort();
        }
        if !self.spans.contains(&end) {
            self.spans.push(end);
            self.spans.sort();
        }
    }

    pub fn add_spans(&mut self, other: &Spans) {
        for &pos in &other.spans {
            if !self.spans.contains(&pos) {
                self.spans.push(pos);
            }
        }
        self.spans.sort();
    }

    pub fn end(&self) -> usize {
        self.spans.last().copied().unwrap_or(0)
    }

    pub fn count(&self, from: usize, to: usize) -> usize {
        self.spans.iter().filter(|&&p| p >= from && p < to).count()
    }

    pub fn has_vertex(&self, pos: usize) -> bool {
        self.spans.contains(&pos)
    }

    pub fn previous_stop(&self, pos: usize) -> usize {
        self.spans
            .iter()
            .rev()
            .find(|&&p| p < pos)
            .copied()
            .unwrap_or(0)
    }

    pub fn next_stop(&self, pos: usize) -> usize {
        self.spans
            .iter()
            .find(|&&p| p > pos)
            .copied()
            .unwrap_or(pos)
    }

    pub fn clear(&mut self) {
        self.spans.clear();
    }
}

/// Options controlling translator behavior.
#[derive(Debug, Clone)]
pub struct TranslatorOptions {
    pub max_phrase_length: usize,
    pub max_homophones: usize,
    pub max_homographs: usize,
    pub enable_completion: bool,
    pub enable_sentence: bool,
    pub enable_user_dict: bool,
    pub enable_correction: bool,
    pub initial_quality: f64,
    /// Cost of one more word when composing a sentence.
    ///
    /// Sentence scores sum `ln(weight)` per word, which is not a probability:
    /// splitting a sentence into more (frequent) words raises the sum, so each
    /// word has to pay for itself. The penalty also absorbs the constant
    /// `ln(total weight)` a proper unigram model would subtract, which is why
    /// it is in the tens rather than around zero. Lowering it makes the
    /// composer split more aggressively (measured: 14 produces 「你哈哦在上还」
    /// for nihaozaishanghai, 50 gives 「你好在上海」).
    pub word_penalty: f64,
    pub user_dict_quality: f64,
    /// Delimiter characters between syllables.
    pub delimiters: String,
    /// Strict spelling mode: no fuzzy matching.
    pub strict_spelling: bool,
    /// Maximum word length for learning.
    pub max_word_length: i32,
    /// Core word length for concatenation learning.
    pub core_word_length: i32,
    /// Number of spelling hints to show.
    pub spelling_hints: i32,
    /// Always show comments.
    pub always_show_comments: bool,
    /// Enable word completion.
    pub enable_word_completion: bool,
    /// Maximum number of homophones per word position.
    pub max_homophones_per_candidate: usize,
    /// Spelling transforms from `speller/algebra`.
    pub algebra: Vec<String>,
    /// Language model used to score sentences; `None` keeps the dictionary's
    /// `ln(weight)` scoring.
    pub grammar: Option<std::sync::Arc<dyn crate::gear::Grammar>>,
}

impl Default for TranslatorOptions {
    fn default() -> Self {
        TranslatorOptions {
            max_phrase_length: 5,
            max_homophones: 10,
            max_homographs: 5,
            enable_completion: false,
            enable_sentence: true,
            enable_user_dict: true,
            enable_correction: false,
            initial_quality: 0.0,
            word_penalty: 50.0,
            user_dict_quality: 10.0,
            delimiters: String::from("' "),
            strict_spelling: false,
            max_word_length: 5,
            core_word_length: 2,
            spelling_hints: 0,
            always_show_comments: false,
            enable_word_completion: false,
            max_homophones_per_candidate: 10,
            algebra: Vec::new(),
            grammar: None,
        }
    }
}

/// Syllabify a phrase into its component syllables (trait).
///
/// Mirrors librime's `PhraseSyllabifier`.
pub trait PhraseSyllabifier: std::fmt::Debug + Send + Sync {
    /// Syllabify a phrase into spans.
    fn syllabify(&self, phrase: &Phrase) -> Spans;
    /// Get the preedit string for a phrase.
    fn get_preedit_string(&self, phrase: &Phrase) -> String;
    /// Get the original spelling for a phrase's code.
    fn get_original_spelling(&self, phrase: &Phrase) -> String;
}

/// A default pass-through PhraseSyllabifier.
#[derive(Debug, Clone)]
pub struct SimpleSyllabifier;

impl PhraseSyllabifier for SimpleSyllabifier {
    fn syllabify(&self, _phrase: &Phrase) -> Spans {
        Spans::new()
    }

    fn get_preedit_string(&self, phrase: &Phrase) -> String {
        phrase.candidate.preedit.clone()
    }

    fn get_original_spelling(&self, _phrase: &Phrase) -> String {
        String::new()
    }
}

/// A CommitEntry collects a group of related entries for learning.
///
/// Mirrors librime's `CommitEntry`.
#[derive(Debug, Clone, Default)]
pub struct CommitEntry {
    pub elements: Vec<Arc<DictEntry>>,
}

impl CommitEntry {
    pub fn new() -> Self {
        CommitEntry {
            elements: Vec::new(),
        }
    }

    pub fn clear(&mut self) {
        self.elements.clear();
    }

    pub fn append_phrase(&mut self, phrase: &Phrase) {
        self.elements.push(phrase.entry.clone());
    }

    pub fn save(&self) {
        // stub: actual saving is handled by Memory trait
    }

    pub fn length(&self) -> usize {
        self.elements.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_phrase_basic() {
        let entry = Arc::new(DictEntry::new("你", Code::new(), 1.0));
        let phrase = Phrase::new("user_phrase", 0, 1, entry);
        assert_eq!(phrase.candidate.text, "你");
        assert_eq!(phrase.start(), 0);
        assert_eq!(phrase.end(), 1);
    }

    #[test]
    fn test_sentence_from_entries() {
        let e1 = Arc::new(DictEntry::new("我", Code::new(), 1.0));
        let e2 = Arc::new(DictEntry::new("是", Code::new(), 1.0));
        let sentence = Sentence::from_entries(&[e1, e2]);
        assert_eq!(sentence.phrase.candidate.text, "我是");
        assert_eq!(sentence.components.len(), 2);
    }

    #[test]
    fn test_sentence_offset() {
        let e1 = Arc::new(DictEntry::new("你", Code::new(), 1.0));
        let mut sentence = Sentence::from_entries(&[e1]);
        sentence.offset(3);
        assert_eq!(sentence.phrase.candidate.start, 3);
    }

    #[test]
    fn test_spans() {
        let mut spans = Spans::new();
        spans.add(0);
        spans.add(2);
        spans.add(5);
        assert_eq!(spans.end(), 5);
        assert_eq!(spans.count(0, 5), 2); // 0 and 2 are in [0, 5)
    }
}
