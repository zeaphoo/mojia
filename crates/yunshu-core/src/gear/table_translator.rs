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

/// Score penalty for a completion (`melt` → `melts`) in the log-weight scale.
const COMPLETION_PENALTY: f64 = 2.5;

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

        // Same scale as the script translator (`ln(weight)`), so candidates
        // from different dictionaries can be merged: the per-instance
        // `initial_quality` is what puts English below pinyin and custom
        // phrases above both.
        //
        // librime penalises a completion by 1.0, but its table weights are on a
        // different scale; here a 1.0 penalty would let `ma` → `made`, `many`…
        // outrank rare characters such as 杩/孖, which rime does not do. The
        // penalty is therefore larger, and `melt_eng`'s `initial_quality`
        // (3.0) is calibrated so exact English words surface first while
        // completions stay behind the common Chinese candidates.
        let quality = entry.weight.max(1.0).ln()
            + self.options.initial_quality
            + if incomplete {
                -COMPLETION_PENALTY
            } else {
                0.0
            }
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
        a.quality.partial_cmp(&b.quality).map_or(0, |o| match o {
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
}

impl TableTranslator {
    pub fn new(ticket: Ticket) -> Self {
        TableTranslator {
            ticket,
            options: TranslatorOptions::default(),
            dictionary: None,
            user_dict: None,
        }
    }

    pub fn new_with_dict(ticket: Ticket, dictionary: Arc<Dictionary>) -> Self {
        TableTranslator {
            ticket,
            options: TranslatorOptions::default(),
            dictionary: Some(dictionary),
            user_dict: None,
        }
    }

    /// Bind a dictionary and the options of this translator instance.
    ///
    /// rime-ice's `table_translator` instances differ only in these two things:
    /// `melt_eng` reads the English word list with `initial_quality: 1.1`,
    /// `custom_phrase` reads the phrase table with `99` and no completion.
    pub fn new_with_options(
        ticket: Ticket,
        dictionary: Option<Arc<Dictionary>>,
        options: TranslatorOptions,
    ) -> Self {
        TableTranslator {
            ticket,
            options,
            dictionary,
            user_dict: None,
        }
    }

    pub fn set_user_dict(&mut self, user_dict: UserDictionary) {
        if !self.options.enable_user_dict {
            return;
        }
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
        let entries = if self.options.enable_completion {
            dict.lookup_words_with_completion(code)
        } else {
            dict.lookup_words(code)
        };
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
    fn instance_options_rank_and_limit_candidates() {
        // One dictionary with two codes; a phrase table (99) must outrank the
        // same entries bound with a small quality, and no-completion keeps
        // `a` from matching `ab`.
        let dict = Arc::new(make_test_dict());

        let mut phrase_options = TranslatorOptions::default();
        phrase_options.initial_quality = 99.0;
        phrase_options.enable_completion = false;
        let phrase = TableTranslator::new_with_options(
            Ticket::null(),
            Some(Arc::clone(&dict)),
            phrase_options,
        );
        let segment = make_segment(0, 1);
        let candidate = phrase.query("a", &segment).unwrap().peek().unwrap();
        assert_eq!(candidate.text, "日");
        assert!((candidate.quality - (500.0f64).ln() - 99.0).abs() < 1e-6);

        // Completion is opt-in: with it on, the code `a` also matches `ab`.
        let mut with_completion = TranslatorOptions::default();
        with_completion.enable_completion = true;
        let translator = TableTranslator::new_with_options(
            Ticket::null(),
            Some(Arc::clone(&dict)),
            with_completion,
        );
        let mut translation = translator.query("a", &segment).unwrap();
        let mut texts = Vec::new();
        while let Some(candidate) = translation.take() {
            texts.push(candidate.text.clone());
        }
        assert!(texts.contains(&"日".to_string()));
        assert!(texts.contains(&"明".to_string()), "completion is enabled: {texts:?}");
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
