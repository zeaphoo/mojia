use std::collections::VecDeque;
use std::sync::Arc;

use crate::candidate::{Candidate, CandidateList};
use crate::translation::{MergedTranslation, Translation};

/// A page of candidates for display.
#[derive(Debug, Clone)]
pub struct Page {
    pub page_size: usize,
    pub page_no: usize,
    pub is_last_page: bool,
    pub candidates: CandidateList,
}

/// A Menu holds the merged translation results and accumulated candidates for a segment.
#[derive(Debug)]
pub struct Menu {
    merged: Option<MergedTranslation>,
    result: Option<Box<dyn Translation>>,
    candidates: CandidateList,
    filters: Vec<std::sync::Arc<dyn crate::filter::Filter>>,
    /// The merged translation after all filters have been applied.
    filtered: Option<Box<dyn Translation>>,
    /// Per-keystroke state handed to filters (input code + option switches).
    env: crate::filter::FilterEnv,
    /// Last-resort candidates that bypass the filters.
    ///
    /// A literal/raw segment must always offer its own text, even when no
    /// translator knows the input. These are appended after every translated
    /// candidate, so they never outrank a real translation.
    fallbacks: VecDeque<Arc<Candidate>>,
}

impl Menu {
    pub fn new() -> Self {
        Menu {
            merged: None,
            result: None,
            candidates: Vec::new(),
            filters: Vec::new(),
            filtered: None,
            env: crate::filter::FilterEnv::default(),
            fallbacks: VecDeque::new(),
        }
    }

    pub fn add_translation(&mut self, translation: Box<dyn Translation>) {
        if translation.exhausted() {
            return;
        }
        match &mut self.merged {
            Some(merged) => {
                merged.add(translation);
            }
            None => {
                let mut merged = MergedTranslation::new(&self.candidates);
                merged.add(translation);
                self.merged = Some(merged);
            }
        }
    }

    pub fn add_filter(&mut self, filter: std::sync::Arc<dyn crate::filter::Filter>) {
        self.filters.push(filter);
    }

    /// Append a last-resort candidate (raw input) after the translated ones.
    ///
    /// Fallbacks skip the filters: a simplifier or a single-character filter
    /// must not rewrite the text the user actually typed.
    pub fn append_fallback(&mut self, candidate: Arc<Candidate>) {
        self.fallbacks.push_back(candidate);
    }

    /// Set the input code used by input-dependent filters.
    pub fn set_input(&mut self, input: &str) {
        self.env.input = input.to_string();
    }

    /// Set the option switches visible to filters.
    ///
    /// Called once per keystroke by the engine, which owns the context these
    /// options live in. The menu cannot borrow the context because it is
    /// itself stored inside it.
    pub fn set_options(&mut self, options: std::collections::HashMap<String, bool>) {
        self.env.options = options;
    }

    /// Tell filters what the user committed last (personal n-gram context).
    pub fn set_last_commit(&mut self, last_commit: &str) {
        self.env.last_commit = last_commit.to_string();
    }

    /// Prepare at least `candidate_count` candidates.
    pub fn prepare(&mut self, candidate_count: usize) -> usize {
        // Apply filters lazily, once, before pulling the first candidate.
        if self.filtered.is_none() && !self.filters.is_empty() {
            let source: Option<Box<dyn Translation>> = if let Some(result) = self.result.take() {
                Some(result)
            } else {
                self.merged
                    .take()
                    .map(|merged| Box::new(merged) as Box<dyn Translation>)
            };
            if let Some(mut current) = source {
                for filter in &self.filters {
                    current = filter.apply_with_env(current, &self.candidates, &self.env);
                }
                self.filtered = Some(current);
            }
        }

        if self.candidates.len() >= candidate_count {
            return self.candidates.len();
        }
        if self.merged.is_none()
            && self.result.is_none()
            && self.filtered.is_none()
            && self.fallbacks.is_empty()
        {
            return self.candidates.len();
        }

        // Ensure we have enough candidates
        while self.candidates.len() < candidate_count {
            let next = if let Some(filtered) = &mut self.filtered {
                filtered.take()
            } else if let Some(result) = &mut self.result {
                result.take()
            } else if let Some(merged) = &mut self.merged {
                merged.take()
            } else {
                None
            };
            // Only once every translated candidate is exhausted do the raw
            // fallbacks appear.
            let next = next.or_else(|| self.fallbacks.pop_front());

            match next {
                Some(candidate) => {
                    self.candidates.push(candidate);
                }
                None => break,
            }
        }

        self.candidates.len()
    }

    /// Create a page view of candidates.
    pub fn create_page(&self, page_size: usize, page_no: usize) -> Option<Page> {
        let start = page_no * page_size;
        if start >= self.candidates.len() {
            return None;
        }
        let end = (start + page_size).min(self.candidates.len());
        let page_candidates: CandidateList = self.candidates[start..end]
            .iter()
            .map(|c| c.clone())
            .collect();

        Some(Page {
            page_size,
            page_no,
            is_last_page: end >= self.candidates.len(),
            candidates: page_candidates,
        })
    }

    pub fn get_candidate_at(&self, index: usize) -> Option<Arc<Candidate>> {
        self.candidates.get(index).cloned()
    }

    pub fn candidate_count(&self) -> usize {
        self.candidates.len()
    }

    pub fn is_empty(&self) -> bool {
        self.candidates.is_empty() && self.fallbacks.is_empty()
    }

    pub fn candidates(&self) -> &CandidateList {
        &self.candidates
    }

    pub fn set_result(&mut self, result: Box<dyn Translation>) {
        self.result = Some(result);
    }
}

impl Default for Menu {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::candidate::Candidate;
    use std::fmt;
    use std::sync::Arc;

    struct TranslationAlpha {
        exhausted: bool,
    }
    impl TranslationAlpha {
        fn new() -> Self {
            TranslationAlpha { exhausted: false }
        }
    }
    impl fmt::Debug for TranslationAlpha {
        fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
            write!(f, "TranslationAlpha")
        }
    }
    impl Translation for TranslationAlpha {
        fn next(&mut self) -> bool {
            if self.exhausted {
                false
            } else {
                self.exhausted = true;
                true
            }
        }
        fn peek(&self) -> Option<Arc<Candidate>> {
            if self.exhausted {
                None
            } else {
                Some(Arc::new(Candidate::new_simple(
                    "alpha", 0, 5, "Alpha", "", "",
                )))
            }
        }
        fn compare(&self, _: &dyn Translation, _: &crate::candidate::CandidateList) -> i32 {
            0
        }
        fn exhausted(&self) -> bool {
            self.exhausted
        }
    }

    struct TranslationBeta {
        candidates: Vec<Arc<Candidate>>,
        cursor: usize,
        exhausted: bool,
    }
    impl TranslationBeta {
        fn new() -> Self {
            TranslationBeta {
                candidates: vec![
                    Arc::new(Candidate::new_simple("beta", 0, 4, "Beta-1", "", "")),
                    Arc::new(Candidate::new_simple("beta", 0, 4, "Beta-2", "", "")),
                    Arc::new(Candidate::new_simple("beta", 0, 4, "Beta-3", "", "")),
                ],
                cursor: 0,
                exhausted: false,
            }
        }
    }
    impl fmt::Debug for TranslationBeta {
        fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
            write!(f, "TranslationBeta")
        }
    }
    impl Translation for TranslationBeta {
        fn next(&mut self) -> bool {
            if self.exhausted {
                return false;
            }
            self.cursor += 1;
            if self.cursor >= self.candidates.len() {
                self.exhausted = true;
            }
            true
        }
        fn peek(&self) -> Option<Arc<Candidate>> {
            if self.exhausted {
                None
            } else {
                Some(self.candidates[self.cursor].clone())
            }
        }
        fn compare(&self, _: &dyn Translation, _: &crate::candidate::CandidateList) -> i32 {
            0
        }
        fn exhausted(&self) -> bool {
            self.exhausted
        }
    }

    #[test]
    fn recipe_alpha_beta() {
        let mut menu = Menu::new();
        menu.add_translation(Box::new(TranslationAlpha::new()));
        menu.add_translation(Box::new(TranslationBeta::new()));
        menu.prepare(5);
        let page = menu.create_page(5, 0);
        assert!(page.is_some());
        let page = page.unwrap();
        assert_eq!(5, page.page_size);
        assert_eq!(0, page.page_no);
        assert!(page.candidates.len() >= 3);
        assert_eq!("alpha", page.candidates[0].r#type);
        assert_eq!("Alpha", page.candidates[0].text);
    }
}
