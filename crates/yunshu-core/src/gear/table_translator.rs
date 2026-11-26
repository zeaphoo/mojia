//! TableTranslator: table-based translation for shape input methods.
//!
//! Mirrors librime's `rime/gear/table_translator.h` and `table_translator.cc`.
//!
//! Translates input by looking up entries in a code table (cangjie, wubi, etc.).
//! Supports prefix search, user dictionary merge, and lazy expansion.

use std::cmp::Ordering;
use std::sync::Arc;

use crate::candidate::Candidate;
use crate::dict_entry::DictEntry;
use crate::dict_loader::Dictionary;
use crate::dict::user_dictionary::{UserDictEntryIterator, UserDictionary};
use crate::gear::translator_commons::TranslatorOptions;
use crate::processor::Translator;
use crate::segmentation::Segment;
use crate::syllable_id::Code;
use crate::ticket::Ticket;
use crate::translation::Translation;

// ── Constants ──────────────────────────────────────────────────────────────

/// Symbol marking a constructed (encoder-generated) entry.
const UNITY_SYMBOL: &str = " \u{262f} ";

// ── TableTranslation ──────────────────────────────────────────────────────

/// Translation that interleaves user phrases with system dictionary entries.
///
/// User phrases are preferred over system entries of the same code length,
/// unless the system entry is a completion (shorter code match).
pub struct TableTranslation {
    options: TranslatorOptions,
    input: String,
    start: usize,
    end: usize,
    preedit: String,
    iter: UserDictEntryIterator,
    uter: UserDictEntryIterator,
    exhausted: bool,
}

impl TableTranslation {
    pub fn new(
        options: TranslatorOptions,
        input: &str,
        start: usize,
        end: usize,
        preedit: &str,
        iter: UserDictEntryIterator,
        uter: UserDictEntryIterator,
    ) -> Self {
        let mut tt = TableTranslation {
            options,
            input: input.to_string(),
            start,
            end,
            preedit: preedit.to_string(),
            iter,
            uter,
            exhausted: false,
        };
        tt.check_empty();
        tt
    }

    fn check_empty(&mut self) {
        self.exhausted = self.iter.exhausted() && self.uter.exhausted();
    }

    /// Whether to prefer a user phrase over the next system entry.
    fn prefer_user_phrase(&self) -> bool {
        if self.uter.exhausted() {
            return false;
        }
        if self.iter.exhausted() {
            return true;
        }
        let sys_entry = match self.iter.peek() {
            Some(e) => e,
            None => return true,
        };
        let usr_entry = match self.uter.peek() {
            Some(e) => e,
            None => return false,
        };
        if sys_entry.remaining_code_length == 0
            && (usr_entry.remaining_code_length != 0
                || usr_entry.custom_code.starts_with(' '))
        {
            false
        } else {
            true
        }
    }

    fn preferred_entry(&self) -> Option<Arc<DictEntry>> {
        if self.prefer_user_phrase() {
            self.uter.peek()
        } else {
            self.iter.peek()
        }
    }

    fn current_candidate(&self) -> Option<Arc<Candidate>> {
        let entry = self.preferred_entry()?;
        let is_user_phrase = self.prefer_user_phrase();
        let incomplete = entry.remaining_code_length != 0;
        let is_constructed = entry.custom_code.starts_with(' ');

        let comment = if is_constructed {
            UNITY_SYMBOL.to_string()
        } else {
            entry.comment.clone()
        };

        let r#type = if incomplete {
            "completion"
        } else if is_user_phrase {
            "user_table"
        } else {
            "table"
        };

        let quality = (entry.weight as f64).exp()
            + if incomplete { -1.0 } else { 0.0 }
            + if is_user_phrase { 0.5 } else { 0.0 };

        Some(Arc::new(Candidate {
            r#type: r#type.to_string(),
            start: self.start,
            end: self.end,
            quality,
            text: entry.text.clone(),
            comment,
            preedit: self.preedit.clone(),
        }))
    }
}

impl Translation for TableTranslation {
    fn peek(&self) -> Option<Arc<Candidate>> {
        self.current_candidate()
    }

    fn next(&mut self) -> bool {
        if self.exhausted {
            return false;
        }
        if self.prefer_user_phrase() {
            self.uter.next();
        } else {
            self.iter.next();
        }
        self.check_empty();
        !self.exhausted
    }

    fn exhausted(&self) -> bool {
        self.exhausted
    }

    fn compare(&self, other: &dyn Translation, _candidates: &crate::candidate::CandidateList) -> i32 {
        let a = match self.peek() {
            Some(c) => c,
            None => return 1,
        };
        let b = match other.peek() {
            Some(c) => c,
            None => return -1,
        };
        b.quality.partial_cmp(&a.quality).map_or(0, |o| match o {
            Ordering::Less => 1,
            Ordering::Greater => -1,
            Ordering::Equal => 0,
        })
    }
}

impl std::fmt::Debug for TableTranslation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TableTranslation")
            .field("input", &self.input)
            .field("start", &self.start)
            .field("end", &self.end)
            .field("exhausted", &self.exhausted)
            .finish()
    }
}

// ── TableTranslator ───────────────────────────────────────────────────────

#[derive(Debug)]
pub struct TableTranslator {
    ticket: Ticket,
    options: TranslatorOptions,
    dictionary: Option<Arc<Dictionary>>,
    user_dict: Option<UserDictionary>,
    enable_sentence: bool,
    enable_completion: bool,
    max_homographs: usize,
    initial_quality: f64,
}

impl TableTranslator {
    pub fn new(ticket: Ticket) -> Self {
        TableTranslator {
            ticket,
            options: TranslatorOptions::default(),
            dictionary: None,
            user_dict: None,
            enable_sentence: true,
            enable_completion: true,
            max_homographs: 1,
            initial_quality: 0.0,
        }
    }

    pub fn new_with_dict(ticket: Ticket, dictionary: Arc<Dictionary>) -> Self {
        TableTranslator {
            ticket,
            options: TranslatorOptions::default(),
            dictionary: Some(dictionary),
            user_dict: None,
            enable_sentence: true,
            enable_completion: true,
            max_homographs: 1,
            initial_quality: 0.0,
        }
    }

    pub fn set_user_dict(&mut self, user_dict: UserDictionary) {
        self.user_dict = Some(user_dict);
    }

    /// Translate a code prefix into candidates.
    fn translate_code(
        &self,
        code: &str,
        segment: &Segment,
    ) -> Option<Box<dyn Translation>> {
        let dict = self.dictionary.as_ref()?;

        // Query system dictionary
        let mut sys_iter = UserDictEntryIterator::new();
        let entries = dict.lookup_words(code);
        for e in entries {
            sys_iter.add(e);
        }
        sys_iter.sort();

        // Query user dictionary
        let mut usr_iter = UserDictEntryIterator::new();
        if let Some(ref ud) = self.user_dict {
            ud.lookup_words(&mut usr_iter, code, false, 10, None);
        }

        let translation = TableTranslation::new(
            self.options.clone(),
            code,
            segment.start,
            segment.end,
            code,
            sys_iter,
            usr_iter,
        );

        if translation.exhausted {
            None
        } else {
            Some(Box::new(translation))
        }
    }
}

impl Translator for TableTranslator {
    fn query(&self, input: &str, segment: &Segment) -> Option<Box<dyn Translation>> {
        let code = &input[segment.start..segment.end];
        if code.is_empty() {
            return None;
        }

        let code = code.trim_end_matches(|c| c == '\'' || c == ' ');
        if code.is_empty() {
            return None;
        }

        self.translate_code(code, segment)
    }
}

// ── Tests ──────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dict_entry::ShortDictEntry;
    use crate::prism::Prism;
    use crate::table::Table;
    use std::collections::{BTreeMap, BTreeSet, HashSet};

    fn make_test_dict() -> Dictionary {
        let mut syllabary = BTreeSet::new();
        syllabary.insert("a".to_string());
        syllabary.insert("ab".to_string());
        syllabary.insert("abc".to_string());

        let prism = Prism::build(&syllabary, None);
        let a_id = prism.get_syllable_id("a").unwrap();
        let ab_id = prism.get_syllable_id("ab").unwrap();

        let syl_vec: Vec<String> = syllabary.into_iter().collect();
        let mut vocab: BTreeMap<Code, Vec<Arc<ShortDictEntry>>> = BTreeMap::new();

        vocab.insert(
            Code::from_slice(&[a_id]),
            vec![Arc::new(ShortDictEntry::new(
                "日",
                Code::from_slice(&[a_id]),
                500.0,
            ))],
        );
        vocab.insert(
            Code::from_slice(&[ab_id]),
            vec![Arc::new(ShortDictEntry::new(
                "明",
                Code::from_slice(&[ab_id]),
                400.0,
            ))],
        );

        let table = Table::build(&syl_vec, &vocab);
        Dictionary::new(prism, table)
    }

    fn make_segment(start: usize, end: usize) -> Segment {
        let mut seg = Segment::new(start, end);
        seg.tags = HashSet::from(["abc".to_string()]);
        seg
    }

    #[test]
    fn test_table_translator_basic() {
        let dict = make_test_dict();
        let translator = TableTranslator::new_with_dict(Ticket::null(), Arc::new(dict));

        let input = "a";
        let segment = make_segment(0, 1);

        let result = translator.query(input, &segment);
        assert!(result.is_some(), "should produce candidates for code 'a'");

        let translation = result.unwrap();
        let cand = translation.peek().unwrap();
        assert_eq!(cand.text, "日");
        assert_eq!(cand.r#type, "table");
    }

    #[test]
    fn test_table_translator_with_user_dict() {
        let dict = make_test_dict();
        let mut translator = TableTranslator::new_with_dict(Ticket::null(), Arc::new(dict));

        let mut user_dict = UserDictionary::in_memory();
        user_dict.update_entry("曰", "a", 1);
        translator.set_user_dict(user_dict);

        let input = "a";
        let segment = make_segment(0, 1);

        let result = translator.query(input, &segment);
        assert!(result.is_some());

        let translation = result.unwrap();
        let cand = translation.peek().unwrap();
        // User entry should come first
        assert_eq!(cand.text, "曰");
        assert_eq!(cand.r#type, "user_table");
    }

    #[test]
    fn test_table_translator_empty_input() {
        let dict = make_test_dict();
        let translator = TableTranslator::new_with_dict(Ticket::null(), Arc::new(dict));

        let segment = make_segment(0, 0);
        let result = translator.query("", &segment);
        assert!(result.is_none());
    }

    #[test]
    fn test_table_translation_prefer_user() {
        let opts = TranslatorOptions::default();

        let mut sys_iter = UserDictEntryIterator::new();
        sys_iter.add(Arc::new(DictEntry {
            text: "日".to_string(),
            comment: String::new(),
            preedit: String::new(),
            code: Code::new(),
            custom_code: String::new(),
            weight: 5.0,
            quality_len: 0.0,
            commit_count: 1,
            remaining_code_length: 0,
            matching_code_size: 0,
        }));

        let mut usr_iter = UserDictEntryIterator::new();
        usr_iter.add(Arc::new(DictEntry {
            text: "曰".to_string(),
            comment: String::new(),
            preedit: String::new(),
            code: Code::new(),
            custom_code: String::new(),
            weight: 3.0,
            quality_len: 0.0,
            commit_count: 1,
            remaining_code_length: 0,
            matching_code_size: 0,
        }));

        let tt = TableTranslation::new(opts, "a", 0, 1, "a", sys_iter, usr_iter);
        assert!(tt.prefer_user_phrase());
    }
}
