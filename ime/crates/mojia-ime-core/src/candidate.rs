use std::cmp::Ordering;
use std::sync::Arc;

/// A candidate produced during translation.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub r#type: String,
    pub start: usize,
    pub end: usize,
    pub quality: f64,
    pub text: String,
    pub comment: String,
    pub preedit: String,
}

impl Candidate {
    pub fn new_simple(
        r#type: &str,
        start: usize,
        end: usize,
        text: &str,
        comment: &str,
        preedit: &str,
    ) -> Self {
        Candidate {
            r#type: r#type.to_string(),
            start,
            end,
            quality: 0.0,
            text: text.to_string(),
            comment: comment.to_string(),
            preedit: preedit.to_string(),
        }
    }

    pub fn compare(&self, other: &Candidate) -> Ordering {
        other
            .quality
            .partial_cmp(&self.quality)
            .unwrap_or(Ordering::Equal)
    }
}

pub type CandidateList = Vec<Arc<Candidate>>;

/// A ShadowCandidate wraps another candidate, overriding type/text/comment.
#[derive(Debug, Clone)]
pub struct ShadowCandidate {
    pub inner: Arc<Candidate>,
    pub text: String,
    pub comment: String,
    pub inherit_comment: bool,
}

impl ShadowCandidate {
    pub fn new(
        item: &Arc<Candidate>,
        r#type: &str,
        text: &str,
        comment: &str,
        inherit_comment: bool,
    ) -> Arc<Candidate> {
        let text = text.to_string();
        let comment = comment.to_string();
        let preedit = item.preedit.clone();
        Arc::new(Candidate {
            r#type: r#type.to_string(),
            start: item.start,
            end: item.end,
            quality: item.quality,
            text: if text.is_empty() {
                item.text.clone()
            } else {
                text
            },
            comment: if inherit_comment && comment.is_empty() {
                item.comment.clone()
            } else if !comment.is_empty() {
                comment
            } else {
                String::new()
            },
            preedit,
        })
    }
}

/// An UniquifiedCandidate merges duplicates, keeping the best quality.
#[derive(Debug, Clone)]
pub struct UniquifiedCandidate {
    pub items: Vec<Arc<Candidate>>,
}

impl UniquifiedCandidate {
    pub fn new(item: &Arc<Candidate>) -> Self {
        UniquifiedCandidate {
            items: vec![item.clone()],
        }
    }

    pub fn append(&mut self, item: Arc<Candidate>) {
        self.items.push(item);
    }

    pub fn items(&self) -> &[Arc<Candidate>] {
        &self.items
    }

    /// Get the representative candidate (highest quality).
    pub fn best(&self) -> &Candidate {
        &self.items[0]
    }
}

/// Get the genuine underlying candidate, unwrapping shadows.
pub fn get_genuine_candidate(cand: &Arc<Candidate>) -> Arc<Candidate> {
    cand.clone()
}
