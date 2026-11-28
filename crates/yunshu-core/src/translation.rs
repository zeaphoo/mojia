use std::sync::Arc;

use crate::candidate::{Candidate, CandidateList};

/// A Translation provides a lazy sequence of candidates.
pub trait Translation: std::fmt::Debug + Send + Sync {
    /// Advance to the next candidate.
    fn next(&mut self) -> bool;
    /// Peek at the current candidate.
    fn peek(&self) -> Option<Arc<Candidate>>;
    /// Compare with another translation for merge ordering.
    /// Returns negative if this translation should go first,
    /// positive if other should go first, zero if equal.
    fn compare(&self, other: &dyn Translation, candidates: &CandidateList) -> i32;
    /// Whether this translation is exhausted.
    fn exhausted(&self) -> bool;
    /// The current candidate, consuming it (advance after).
    fn take(&mut self) -> Option<Arc<Candidate>> {
        let result = self.peek()?;
        self.next();
        Some(result)
    }
}

/// A translation containing exactly one candidate.
#[derive(Debug)]
pub struct UniqueTranslation {
    candidate: Option<Arc<Candidate>>,
}

impl UniqueTranslation {
    pub fn new(candidate: Arc<Candidate>) -> Self {
        UniqueTranslation {
            candidate: Some(candidate),
        }
    }
}

impl Translation for UniqueTranslation {
    fn next(&mut self) -> bool {
        let _ = self.candidate.take();
        false
    }

    fn peek(&self) -> Option<Arc<Candidate>> {
        self.candidate.clone()
    }

    fn compare(&self, other: &dyn Translation, _candidates: &CandidateList) -> i32 {
        if let (Some(a), Some(b)) = (self.peek(), other.peek()) {
            match a.quality.partial_cmp(&b.quality) {
                Some(std::cmp::Ordering::Less) => 1,
                Some(std::cmp::Ordering::Greater) => -1,
                _ => 0,
            }
        } else if self.peek().is_some() {
            -1
        } else {
            1
        }
    }

    fn exhausted(&self) -> bool {
        self.candidate.is_none()
    }
}

/// A FIFO translation containing a pre-built list of candidates.
#[derive(Debug)]
pub struct FifoTranslation {
    candidates: CandidateList,
    cursor: usize,
}

impl FifoTranslation {
    pub fn new() -> Self {
        FifoTranslation {
            candidates: Vec::new(),
            cursor: 0,
        }
    }

    pub fn append(&mut self, candidate: Arc<Candidate>) {
        self.candidates.push(candidate);
    }

    pub fn is_empty(&self) -> bool {
        self.candidates.is_empty()
    }

    pub fn size(&self) -> usize {
        self.candidates.len().saturating_sub(self.cursor)
    }
}

impl Default for FifoTranslation {
    fn default() -> Self {
        Self::new()
    }
}

impl Translation for FifoTranslation {
    fn next(&mut self) -> bool {
        if self.cursor < self.candidates.len() {
            self.cursor += 1;
        }
        self.cursor < self.candidates.len()
    }

    fn peek(&self) -> Option<Arc<Candidate>> {
        if self.cursor < self.candidates.len() {
            Some(self.candidates[self.cursor].clone())
        } else {
            None
        }
    }

    fn compare(&self, other: &dyn Translation, _candidates: &CandidateList) -> i32 {
        if let (Some(a), Some(b)) = (self.peek(), other.peek()) {
            match a.quality.partial_cmp(&b.quality) {
                Some(std::cmp::Ordering::Less) => 1,
                Some(std::cmp::Ordering::Greater) => -1,
                _ => 0,
            }
        } else if self.peek().is_some() {
            -1
        } else {
            1
        }
    }

    fn exhausted(&self) -> bool {
        self.cursor >= self.candidates.len()
    }
}

/// A UnionTranslation concatenates multiple translations (A then B then C).
#[derive(Debug)]
pub struct UnionTranslation {
    translations: Vec<Box<dyn Translation>>,
    current: usize,
}

impl UnionTranslation {
    pub fn new() -> Self {
        UnionTranslation {
            translations: Vec::new(),
            current: 0,
        }
    }

    pub fn add(&mut self, translation: Box<dyn Translation>) {
        self.translations.push(translation);
    }
}

impl Default for UnionTranslation {
    fn default() -> Self {
        Self::new()
    }
}

impl Translation for UnionTranslation {
    fn next(&mut self) -> bool {
        loop {
            if self.current >= self.translations.len() {
                return false;
            }
            if self.translations[self.current].next() {
                return true;
            }
            self.current += 1;
        }
    }

    fn peek(&self) -> Option<Arc<Candidate>> {
        if self.current < self.translations.len() {
            self.translations[self.current].peek()
        } else {
            None
        }
    }

    fn compare(&self, other: &dyn Translation, candidates: &CandidateList) -> i32 {
        if let (Some(a), Some(b)) = (self.peek(), other.peek()) {
            match a.quality.partial_cmp(&b.quality) {
                Some(std::cmp::Ordering::Less) => 1,
                Some(std::cmp::Ordering::Greater) => -1,
                _ => 0,
            }
        } else if self.peek().is_some() {
            -1
        } else {
            1
        }
    }

    fn exhausted(&self) -> bool {
        self.current >= self.translations.len()
    }
}

/// A MergedTranslation merges multiple translations by quality.
/// At each step, it elects the best candidate across all translations.
#[derive(Debug)]
pub struct MergedTranslation {
    translations: Vec<Box<dyn Translation>>,
    elected: usize,
    previous_candidates: CandidateList,
    /// rime's EchoTranslation retires itself as soon as another translation
    /// has something to offer. Remember that decision: `elect()` runs
    /// repeatedly while a filter drains the candidates, and the echo must not
    /// reappear once the real translation is exhausted.
    echo_suppressed: std::sync::atomic::AtomicBool,
}

impl MergedTranslation {
    pub fn new(previous_candidates: &CandidateList) -> Self {
        MergedTranslation {
            translations: Vec::new(),
            elected: 0,
            previous_candidates: previous_candidates.clone(),
            echo_suppressed: std::sync::atomic::AtomicBool::new(false),
        }
    }

    pub fn add(&mut self, translation: Box<dyn Translation>) {
        self.translations.push(translation);
    }

    pub fn size(&self) -> usize {
        self.translations.len()
    }

    fn elect(&self) -> Option<(usize, Arc<Candidate>)> {
        let has_real_candidate = self.translations.iter().any(|translation| {
            translation.peek().map_or(false, |candidate| {
                candidate.r#type != "echo" && candidate.r#type != "raw"
            })
        });
        if has_real_candidate || !self.previous_candidates.is_empty() {
            self.echo_suppressed
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }

        let mut best: Option<(usize, Arc<Candidate>)> = None;
        for (i, t) in self.translations.iter().enumerate() {
            if let Some(cand) = t.peek() {
                // rime's EchoTranslation drops itself as soon as any other
                // translation has a candidate. Keeping it made the raw input
                // outrank real candidates and confused the single-character
                // filter.
                if (cand.r#type == "echo" || cand.r#type == "raw")
                    && self
                        .echo_suppressed
                        .load(std::sync::atomic::Ordering::Relaxed)
                {
                    continue;
                }
                match &best {
                    Some((best_index, _)) => {
                        if t.compare(
                            &*self.translations[*best_index],
                            &self.previous_candidates,
                        ) < 0
                        {
                            best = Some((i, cand));
                        }
                    }
                    None => {
                        best = Some((i, cand));
                    }
                }
            }
        }
        best
    }
}

impl Translation for MergedTranslation {
    fn next(&mut self) -> bool {
        if self.exhausted() {
            return false;
        }
        // Advance the translation that is currently elected.
        if let Some((elected, _)) = self.elect() {
            self.elected = elected;
            self.translations[elected].next();
        }
        self.elect().is_some()
    }

    fn peek(&self) -> Option<Arc<Candidate>> {
        self.elect().map(|(_, candidate)| candidate)
    }

    fn compare(&self, other: &dyn Translation, _candidates: &CandidateList) -> i32 {
        // For merged translation, we compare against the currently elected
        if let (Some(a), Some(b)) = (self.peek(), other.peek()) {
            match a.quality.partial_cmp(&b.quality) {
                Some(std::cmp::Ordering::Less) => 1,
                Some(std::cmp::Ordering::Greater) => -1,
                _ => 0,
            }
        } else if self.peek().is_some() {
            -1
        } else {
            1
        }
    }

    fn exhausted(&self) -> bool {
        self.translations.is_empty()
            || self.translations.iter().all(|t| t.exhausted())
    }
}

/// A CacheTranslation wraps another translation, caching one candidate ahead.
#[derive(Debug)]
pub struct CacheTranslation {
    translation: Box<dyn Translation>,
    cache: Option<Arc<Candidate>>,
}

impl CacheTranslation {
    pub fn new(translation: Box<dyn Translation>) -> Self {
        let mut ct = CacheTranslation {
            translation,
            cache: None,
        };
        // Prime the cache
        ct.fill_cache();
        ct
    }

    fn fill_cache(&mut self) {
        if self.cache.is_none() {
            self.cache = self.translation.take();
        }
    }
}

impl Translation for CacheTranslation {
    fn next(&mut self) -> bool {
        if self.cache.is_some() {
            self.cache = self.translation.take();
        }
        self.fill_cache();
        self.cache.is_some()
    }

    fn peek(&self) -> Option<Arc<Candidate>> {
        self.cache.clone()
    }

    fn compare(&self, other: &dyn Translation, candidates: &CandidateList) -> i32 {
        if let (Some(a), Some(b)) = (self.peek(), other.peek()) {
            match a.quality.partial_cmp(&b.quality) {
                Some(std::cmp::Ordering::Less) => 1,
                Some(std::cmp::Ordering::Greater) => -1,
                _ => 0,
            }
        } else if self.peek().is_some() {
            -1
        } else {
            1
        }
    }

    fn exhausted(&self) -> bool {
        self.cache.is_none()
    }
}

/// A DistinctTranslation deduplicates by candidate text.
#[derive(Debug)]
pub struct DistinctTranslation {
    inner: CacheTranslation,
    seen: std::collections::HashSet<String>,
}

impl DistinctTranslation {
    pub fn new(translation: Box<dyn Translation>) -> Self {
        let inner = CacheTranslation::new(translation);
        let mut seen = std::collections::HashSet::new();
        // The cache is already primed; remember the first candidate so that
        // a later duplicate is skipped.
        if let Some(candidate) = inner.peek() {
            seen.insert(candidate.text.clone());
        }
        DistinctTranslation { inner, seen }
    }
}

impl Translation for DistinctTranslation {
    fn next(&mut self) -> bool {
        loop {
            if !self.inner.next() {
                return false;
            }
            let Some(candidate) = self.inner.peek() else {
                return false;
            };
            if self.seen.insert(candidate.text.clone()) {
                return true;
            }
        }
    }

    fn peek(&self) -> Option<Arc<Candidate>> {
        self.inner.peek()
    }

    fn compare(&self, other: &dyn Translation, candidates: &CandidateList) -> i32 {
        self.inner.compare(other, candidates)
    }

    fn exhausted(&self) -> bool {
        self.inner.exhausted()
    }
}

/// Create a unique translation wrapping a single candidate.
pub fn unique_translation(candidate: Arc<Candidate>) -> Box<dyn Translation> {
    Box::new(UniqueTranslation::new(candidate))
}

/// Create an empty FIFO translation for collecting candidates.
pub fn fifo_translation() -> Box<dyn Translation> {
    Box::new(FifoTranslation::new())
}
