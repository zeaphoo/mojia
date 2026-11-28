//! Bigram language model for sentence composition.
//!
//! The composer scores a sentence as a sum of per-word terms. With the
//! dictionary alone those terms are `ln(weight)`, which is not a probability:
//! splitting a sentence into more (frequent) words raises the sum, and a large
//! per-word penalty has to compensate (see `Poet`). A language model replaces
//! that with real conditional probabilities, so the phrase that a speaker
//! would actually say wins on evidence instead of on word count.
//!
//! The model is trained offline from a word-frequency list in rime's
//! `essay.txt` format (`word<TAB>count`). It needs no prose corpus: every
//! multi-character word is split at each point where both halves are words of
//! the list, which is how `一起去` contributes evidence for `去 | 一起` and
//! `在一起` for `一起 | 在`.
//!
//! File layout (`grammar.bin`, little endian):
//!
//! ```text
//! "GRAM" | u8 version | u8 pad[3] | u32 unigram_count | u32 bigram_count | f64 unknown_logprob
//! unigrams: [u64 hash_a, u64 hash_b, f32 logprob] * unigram_count   (sorted)
//! bigrams : [u64 hash_a, u64 hash_b, f32 logprob] * bigram_count    (sorted)
//! ```
//!
//! Both tables are sorted by the 128-bit hash, so lookups are a binary search
//! over an mmap'd file and nothing is allocated per keystroke.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use crate::gear::grammar::Grammar;

const MAGIC: &[u8; 4] = b"GRAM";
const VERSION: u8 = 1;
const HEADER_LEN: usize = 4 + 4 + 4 + 4 + 8;
const ENTRY_LEN: usize = 8 + 8 + 4;

/// A word-frequency list: `word<TAB>count`.
#[derive(Debug, Clone)]
pub struct WordList {
    pub words: Vec<(String, f64)>,
}

impl WordList {
    /// Read rime's `essay.txt` format.
    pub fn load(path: &Path) -> std::io::Result<Self> {
        let text = std::fs::read_to_string(path)?;
        let mut words = Vec::new();
        for line in text.lines() {
            let line = line.trim_end();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((word, count)) = line.split_once('\t') else {
                continue;
            };
            let word = word.trim();
            if word.is_empty() {
                continue;
            }
            let count: f64 = count.trim().parse().unwrap_or(0.0);
            words.push((word.to_string(), count));
        }
        Ok(WordList { words })
    }
}

/// How strongly the bigram evidence weighs against the dictionary score.
///
/// The dictionary's `ln(weight)` already carries the unigram frequency (and
/// the human curation of rime-ice), so the model adds context on top instead
/// of replacing it; otherwise words that the corpus simply never mentions
/// (most of the 1.8M dictionary entries) lose their evidence. Calibrated
/// against 49 sentences: at 2.0 the model cannot overrule the dictionary
/// (`请问洗手间在那` stays wrong), at 6.0 it fixes that row and leaves the
/// other 48 untouched.
const BIGRAM_WEIGHT: f64 = 6.0;

/// The loaded model, backed by an mmap of `grammar.bin`.
#[derive(Debug)]
pub struct BigramModel {
    bytes: memmap2::Mmap,
    unigram_count: usize,
    bigram_count: usize,
    unigram_offset: usize,
    bigram_offset: usize,
    /// Log probability of a word the corpus never saw.
    unknown_logprob: f64,
}

impl BigramModel {
    pub fn load(path: &Path) -> std::io::Result<Arc<Self>> {
        let file = std::fs::File::open(path)?;
        let bytes = unsafe { memmap2::Mmap::map(&file)? };
        if bytes.len() < HEADER_LEN || &bytes[0..4] != MAGIC {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "not a yunshu grammar file",
            ));
        }
        if bytes[4] != VERSION {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "unsupported grammar file version",
            ));
        }
        let unigram_count = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
        let bigram_count = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
        let unknown_logprob = f64::from_le_bytes(bytes[16..24].try_into().unwrap());
        let unigram_offset = HEADER_LEN;
        let bigram_offset = unigram_offset + unigram_count * ENTRY_LEN;
        let expected = bigram_offset + bigram_count * ENTRY_LEN;
        if bytes.len() < expected {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "truncated grammar file",
            ));
        }
        Ok(Arc::new(BigramModel {
            bytes,
            unigram_count,
            bigram_count,
            unigram_offset,
            bigram_offset,
            unknown_logprob,
        }))
    }

    pub fn unigrams(&self) -> usize {
        self.unigram_count
    }

    pub fn bigrams(&self) -> usize {
        self.bigram_count
    }

    /// log P(word) from the corpus.
    pub fn unigram(&self, word: &str) -> Option<f64> {
        if self.unigram_count == 0 {
            return None;
        }
        let key = hash128(word);
        self.search(self.unigram_offset, self.unigram_count, key)
    }

    /// log P(word | previous word).
    pub fn bigram(&self, previous: &str, word: &str) -> Option<f64> {
        if self.bigram_count == 0 {
            return None;
        }
        let key = hash128_pair(previous, word);
        self.search(self.bigram_offset, self.bigram_count, key)
    }

    /// log P(word | previous), backing off to the unigram when the pair was
    /// never seen. `previous` is empty at the start of a sentence.
    pub fn conditional(&self, previous: &str, word: &str) -> f64 {
        if !previous.is_empty() {
            if let Some(p) = self.bigram(previous, word) {
                return p;
            }
        }
        self.unigram(word).unwrap_or(self.unknown_logprob)
    }

    fn search(&self, offset: usize, count: usize, key: (u64, u64)) -> Option<f64> {
        let entry = |index: usize| -> ((u64, u64), f64) {
            let at = offset + index * ENTRY_LEN;
            let a = u64::from_le_bytes(self.bytes[at..at + 8].try_into().unwrap());
            let b = u64::from_le_bytes(self.bytes[at + 8..at + 16].try_into().unwrap());
            let lnp = f32::from_le_bytes(self.bytes[at + 16..at + 20].try_into().unwrap());
            ((a, b), lnp as f64)
        };

        let (mut low, mut high) = (0usize, count);
        while low < high {
            let mid = (low + high) / 2;
            let (found, lnp) = entry(mid);
            match found.cmp(&key) {
                std::cmp::Ordering::Less => low = mid + 1,
                std::cmp::Ordering::Greater => high = mid,
                std::cmp::Ordering::Equal => return Some(lnp),
            }
        }
        None
    }
}

impl Grammar for BigramModel {
    /// Add the conditional evidence for `word` after `context` (the word
    /// before it, see `Poet::make_sentences`) to the dictionary score.
    ///
    /// The poet also subtracts its per-word penalty, so the model never has to
    /// encode "prefer fewer words": it only decides which of two readings is
    /// the natural one.
    fn evaluate(&self, context: &str, word: &str, base_weight: f64, _is_rear: bool) -> f64 {
        base_weight + bigram_evidence(self, context, word)
    }
}

/// The corpus evidence for one word, in the composer's units.
///
/// Shared with the personal model so both add their evidence on the same
/// scale.
pub fn bigram_evidence(model: &BigramModel, context: &str, word: &str) -> f64 {
    BIGRAM_WEIGHT * model.conditional(context, word)
}

/// Build `grammar.bin` from a word-frequency list.
///
/// Every multi-character word is split at each point where both halves are
/// words of the list; the word's count is added to that pair. Conditional
/// probabilities are `count(left, right) / count(left, *)`.
pub fn build_model(
    words: &[(String, f64)],
    convert_to_simplified: Option<&crate::gear::Opencc>,
) -> Vec<u8> {
    let normalize = |word: &str| -> String {
        match convert_to_simplified {
            Some(opencc) => opencc.convert_text(word),
            None => word.to_string(),
        }
    };

    // Vocabulary with the corpus frequency the model needs.
    let mut counts: HashMap<String, f64> = HashMap::new();
    for (word, count) in words {
        let word = normalize(word);
        if word.chars().count() < 1 || !word.chars().any(|ch| ch as u32 > 0x2e80) {
            continue;
        }
        *counts.entry(word).or_insert(0.0) += count.max(0.0);
    }
    let total: f64 = counts.values().sum();
    if total <= 0.0 {
        return serialize(&[], &[], -18.0);
    }

    // Pairs from splitting each word where both halves are vocabulary.
    let mut pairs: HashMap<(String, String), f64> = HashMap::new();
    for (word, count) in &counts {
        let chars: Vec<char> = word.chars().collect();
        if chars.len() < 2 {
            continue;
        }
        for split in 1..chars.len() {
            let left: String = chars[..split].iter().collect();
            let right: String = chars[split..].iter().collect();
            if counts.contains_key(&left) && counts.contains_key(&right) {
                *pairs.entry((left, right)).or_insert(0.0) += count;
            }
        }
    }

    // Conditional probabilities.
    let mut left_totals: HashMap<&str, f64> = HashMap::new();
    for ((left, _), count) in &pairs {
        *left_totals.entry(left.as_str()).or_insert(0.0) += count;
    }

    let mut unigrams: Vec<((u64, u64), f64)> = counts
        .iter()
        .map(|(word, count)| (hash128(word), (count / total).ln()))
        .collect();
    unigrams.sort_by_key(|(key, _)| *key);

    let mut bigrams: Vec<((u64, u64), f64)> = pairs
        .iter()
        .filter_map(|((left, right), count)| {
            let left_total = left_totals.get(left.as_str()).copied().unwrap_or(0.0);
            if left_total <= 0.0 {
                return None;
            }
            Some((hash128_pair(left, right), (count / left_total).ln()))
        })
        .collect();
    bigrams.sort_by_key(|(key, _)| *key);

    // A word the corpus never saw: about half a count over the whole corpus.
    let unknown = (0.5 / total).ln();
    serialize(&unigrams, &bigrams, unknown)
}

fn serialize(
    unigrams: &[((u64, u64), f64)],
    bigrams: &[((u64, u64), f64)],
    unknown: f64,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_LEN + (unigrams.len() + bigrams.len()) * ENTRY_LEN);
    out.extend_from_slice(MAGIC);
    out.push(VERSION);
    out.extend_from_slice(&[0, 0, 0]);
    out.extend_from_slice(&(unigrams.len() as u32).to_le_bytes());
    out.extend_from_slice(&(bigrams.len() as u32).to_le_bytes());
    out.extend_from_slice(&unknown.to_le_bytes());
    for (key, lnp) in unigrams.iter().chain(bigrams) {
        out.extend_from_slice(&key.0.to_le_bytes());
        out.extend_from_slice(&key.1.to_le_bytes());
        out.extend_from_slice(&(*lnp as f32).to_le_bytes());
    }
    out
}

/// 128-bit hash of one string (two independent FNV-1a variants).
fn hash128(text: &str) -> (u64, u64) {
    let mut a: u64 = 0xcbf2_9ce4_8422_2325;
    let mut b: u64 = 0x9e37_79b9_7f4a_7c15;
    for byte in text.as_bytes() {
        a ^= *byte as u64;
        a = a.wrapping_mul(0x0000_0100_0000_01b3);
        b = b.rotate_left(5) ^ (*byte as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
    (a, b)
}

/// 128-bit hash of the pair, with a separator byte between the words.
fn hash128_pair(previous: &str, word: &str) -> (u64, u64) {
    let mut a: u64 = 0xcbf2_9ce4_8422_2325;
    let mut b: u64 = 0x9e37_79b9_7f4a_7c15;
    for byte in previous
        .as_bytes()
        .iter()
        .chain(b"\x1f".iter())
        .chain(word.as_bytes())
    {
        a ^= *byte as u64;
        a = a.wrapping_mul(0x0000_0100_0000_01b3);
        b = b.rotate_left(5) ^ (*byte as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
    (a, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_words() -> Vec<(String, f64)> {
        [
            ("我", 100.0),
            ("我们", 50.0),
            ("一起", 40.0),
            ("一起去", 30.0),
            ("去", 80.0),
            ("明天", 60.0),
            ("天气", 20.0),
            ("很好", 10.0),
        ]
        .iter()
        .map(|(word, count)| (word.to_string(), *count))
        .collect()
    }

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("yunshu-grammar-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn unigram_and_bigram_probabilities() {
        let dir = temp_dir("probs");
        let path = dir.join("grammar.bin");
        std::fs::write(&path, build_model(&sample_words(), None)).unwrap();

        let model = BigramModel::load(&path).unwrap();
        assert!(model.unigrams() >= 8);
        assert!(model.bigrams() >= 1);

        // `一起去` is a word, so `去 | 一起` must have evidence.
        let pair = model.bigram("一起", "去").expect("一起去 split");
        let unigram = model.unigram("去").unwrap();
        assert!(
            pair > unigram,
            "the pair must beat the unigram: {pair} vs {unigram}"
        );

        // Backoff for an unseen pair.
        assert_eq!(
            model.conditional("天气", "去"),
            model.unigram("去").unwrap()
        );
        // Unknown words fall back to the corpus floor.
        let unknown = model.conditional("", "不存在");
        assert!(unknown < model.unigram("去").unwrap());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn conditional_scores_can_be_compared() {
        // The model must be able to say that `去` follows `一起` better than
        // `明天` does.
        let dir = temp_dir("compare");
        let path = dir.join("grammar.bin");
        std::fs::write(&path, build_model(&sample_words(), None)).unwrap();
        let model = BigramModel::load(&path).unwrap();

        let after_yiqi = model.conditional("一起", "去");
        let after_mingtian = model.conditional("明天", "去");
        assert!(after_yiqi > after_mingtian);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn word_list_parsing() {
        let dir = temp_dir("wordlist");
        let path = dir.join("essay.txt");
        std::fs::write(&path, "你好\t981\n# comment\n一起\t500\n坏行\n").unwrap();
        let list = WordList::load(&path).unwrap();
        assert_eq!(list.words.len(), 2);
        assert_eq!(list.words[0], ("你好".to_string(), 981.0));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
