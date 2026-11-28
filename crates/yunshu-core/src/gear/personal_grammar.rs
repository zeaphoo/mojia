//! Personal n-gram: the word pairs a user actually types.
//!
//! The static bigram model (`grammar.bin`) comes from a corpus; it cannot know
//! that this user writes 「明天再一起去」. Every time a candidate is committed
//! the engine records the pair (previous committed word, committed word), and
//! the composer scores sentences with those counts as well.
//!
//! The store is a small TSV (`previous<TAB>word<TAB>count`) so it stays
//! inspectable and cheap to rewrite; it lives next to the user dictionary and
//! is flushed by the same background thread.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Weight of one personal observation, in the same unit as `ln(weight)`:
/// a pair seen once adds `ln(2) * 12 ≈ 8.3`, twice `≈ 13`.
///
/// The static model's evidence differs by roughly 10–20 between competing
/// readings, so one or two repetitions of the user's own phrasing can win
/// without a single typo-like commit overruling the dictionary for good.
const PERSONAL_WEIGHT: f64 = 12.0;

/// Longest word kept as a context key; longer commits are not words.
const MAX_WORD_CHARS: usize = 12;

#[derive(Debug, Default)]
pub struct PersonalGrammar {
    /// (previous word, word) → times the user committed the pair.
    pairs: HashMap<(String, String), u32>,
    path: Option<PathBuf>,
    dirty: bool,
}

impl PersonalGrammar {
    pub fn in_memory() -> Self {
        Self::default()
    }

    /// Load the pairs from `path` (missing file → empty model).
    pub fn load(path: &Path) -> Self {
        let mut model = PersonalGrammar {
            pairs: HashMap::new(),
            path: Some(path.to_path_buf()),
            dirty: false,
        };
        let Ok(text) = std::fs::read_to_string(path) else {
            return model;
        };
        for line in text.lines() {
            let line = line.trim_end();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut fields = line.split('\t');
            let (Some(previous), Some(word), Some(count)) =
                (fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            let Ok(count) = count.trim().parse::<u32>() else {
                continue;
            };
            if previous.is_empty() || word.is_empty() || count == 0 {
                continue;
            }
            model
                .pairs
                .insert((previous.to_string(), word.to_string()), count);
        }
        model
    }

    pub fn len(&self) -> usize {
        self.pairs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty()
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Record that `word` was committed right after `previous`.
    ///
    /// Only word-like text is kept: punctuation, raw code and very long
    /// strings would pollute the context without ever matching a candidate.
    pub fn record(&mut self, previous: &str, word: &str) {
        if !Self::is_word(previous) || !Self::is_word(word) {
            return;
        }
        let entry = self
            .pairs
            .entry((previous.to_string(), word.to_string()))
            .or_insert(0);
        *entry = entry.saturating_add(1);
        self.dirty = true;
    }

    /// Score of `word` after `previous`, in the composer's units.
    pub fn score(&self, previous: &str, word: &str) -> f64 {
        if previous.is_empty() {
            return 0.0;
        }
        match self.pairs.get(&(previous.to_string(), word.to_string())) {
            Some(count) => PERSONAL_WEIGHT * (1.0 + *count as f64).ln(),
            None => 0.0,
        }
    }

    /// Write the pairs back to disk (atomic rename).
    pub fn save(&mut self) -> bool {
        let Some(path) = self.path.clone() else {
            return false;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let mut lines: Vec<(&String, &String, &u32)> = self
            .pairs
            .iter()
            .map(|((previous, word), count)| (previous, word, count))
            .collect();
        lines.sort();
        let mut body = String::from("# previous\tword\tcount\n");
        for (previous, word, count) in lines {
            body.push_str(previous);
            body.push('\t');
            body.push_str(word);
            body.push('\t');
            body.push_str(&count.to_string());
            body.push('\n');
        }
        let tmp = path.with_extension("tmp");
        if std::fs::write(&tmp, body).is_err() || std::fs::rename(&tmp, &path).is_err() {
            return false;
        }
        self.dirty = false;
        true
    }

    /// Whether this text is a word the model can use as context.
    pub fn is_word(text: &str) -> bool {
        let mut chars = text.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        // A word starts with a CJK character and contains only them; this
        // keeps `hello`, `，` and raw pinyin out of the model.
        let cjk =
            |ch: char| matches!(ch as u32, 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff);
        cjk(first) && text.chars().count() <= MAX_WORD_CHARS && text.chars().all(cjk)
    }
}

/// A process-wide handle shared by every input context.
pub type SharedPersonalGrammar = Arc<Mutex<PersonalGrammar>>;

/// Grammar used by the composer: the corpus model plus the user's own pairs.
#[derive(Debug)]
pub struct PersonalAndCorpusGrammar {
    corpus: Option<Arc<super::BigramModel>>,
    personal: SharedPersonalGrammar,
}

impl PersonalAndCorpusGrammar {
    pub fn new(corpus: Option<Arc<super::BigramModel>>, personal: SharedPersonalGrammar) -> Self {
        PersonalAndCorpusGrammar { corpus, personal }
    }
}

impl super::Grammar for PersonalAndCorpusGrammar {
    fn evaluate(&self, context: &str, word: &str, base_weight: f64, _is_rear: bool) -> f64 {
        let mut score = base_weight;
        if let Some(corpus) = &self.corpus {
            // Same scale as `BigramModel` uses on its own.
            score += super::bigram_evidence(corpus, context, word);
        }
        if let Ok(personal) = self.personal.lock() {
            score += personal.score(context, word);
        }
        score
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("yunshu-personal-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn records_only_word_like_text() {
        let mut model = PersonalGrammar::in_memory();
        model.record("明天", "再");
        model.record("明天", "，");
        model.record("hello", "world");
        model.record("明天", "一起去吃饭吧");
        model.record("", "明天");
        assert_eq!(model.len(), 2, "明朝 + 再 and 明天 + 一起去吃饭吧");

        assert!(model.score("明天", "再") > 0.0);
        assert_eq!(model.score("明天", "那"), 0.0);
        assert_eq!(model.score("", "再"), 0.0, "no context, no evidence");
    }

    #[test]
    fn repeats_increase_the_score() {
        let mut model = PersonalGrammar::in_memory();
        model.record("明天", "再");
        let once = model.score("明天", "再");
        model.record("明天", "再");
        let twice = model.score("明天", "再");
        assert!(twice > once);
    }

    #[test]
    fn saves_and_loads() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("user_grammar.tsv");
        let mut model = PersonalGrammar::load(&path);
        assert!(model.is_empty());
        model.record("明天", "再");
        model.record("明天", "再");
        model.record("再", "一起");
        assert!(model.save());

        let loaded = PersonalGrammar::load(&path);
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded.score("明天", "再"), model.score("明天", "再"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
