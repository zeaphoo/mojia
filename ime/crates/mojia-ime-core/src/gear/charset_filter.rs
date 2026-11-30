//! CharsetFilter: filters candidates by character set.
//!
//! Mirrors librime's `rime/gear/charset_filter.h`

use std::collections::HashSet;
use std::sync::Arc;

use crate::candidate::{Candidate, CandidateList};
use crate::filter::Filter;
use crate::segmentation::Segment;
use crate::ticket::Ticket;
use crate::translation::{FifoTranslation, Translation};

/// Filters candidates based on character set constraints.
/// E.g., only allow CJK characters, ASCII, etc.
#[derive(Debug)]
pub struct CharsetFilter {
    ticket: Ticket,
    charset: HashSet<char>,
}

impl CharsetFilter {
    pub fn new(ticket: Ticket) -> Self {
        // Default: allow all characters (empty set = no filtering)
        CharsetFilter {
            ticket,
            charset: HashSet::new(),
        }
    }

    pub fn new_with_charset(ticket: Ticket, allowed_chars: &str) -> Self {
        CharsetFilter {
            ticket,
            charset: allowed_chars.chars().collect(),
        }
    }

    /// Create a filter that only allows CJK Unified Ideographs (U+4E00–U+9FFF).
    pub fn new_cjk(ticket: Ticket) -> Self {
        let mut charset = HashSet::new();
        for cp in 0x4E00u32..=0x9FFF {
            if let Some(ch) = char::from_u32(cp) {
                charset.insert(ch);
            }
        }
        // Also include CJK Extension A (U+3400–U+4DBF)
        for cp in 0x3400u32..=0x4DBF {
            if let Some(ch) = char::from_u32(cp) {
                charset.insert(ch);
            }
        }
        CharsetFilter { ticket, charset }
    }

    /// Create a filter that only allows ASCII printable characters.
    pub fn new_ascii(ticket: Ticket) -> Self {
        let mut charset = HashSet::new();
        for cp in 0x20u32..=0x7E {
            if let Some(ch) = char::from_u32(cp) {
                charset.insert(ch);
            }
        }
        charset.insert('\n');
        charset.insert('\t');
        CharsetFilter { ticket, charset }
    }

    /// Set the allowed character set.
    pub fn set_charset(&mut self, allowed: &str) {
        self.charset = allowed.chars().collect();
    }

    /// Check if a character is allowed.
    pub fn allows(&self, ch: char) -> bool {
        self.charset.is_empty() || self.charset.contains(&ch)
    }
}

impl Filter for CharsetFilter {
    fn apply(
        &self,
        translation: Box<dyn Translation>,
        candidates: &CandidateList,
    ) -> Box<dyn Translation> {
        if self.charset.is_empty() {
            return translation; // allow all
        }

        // Filter candidates
        let mut filtered = FifoTranslation::new();
        for cand in candidates {
            let text = &cand.text;
            if text.chars().all(|ch| self.allows(ch)) {
                filtered.append(cand.clone());
            }
        }
        Box::new(filtered)
    }
}

fn get_candidate_text(cand: &Arc<Candidate>) -> String {
    cand.text.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_allow_all() {
        let ticket = Ticket::null();
        let filter = CharsetFilter::new(ticket);
        assert!(filter.allows('a'));
        assert!(filter.allows('你'));
        assert!(filter.allows('1'));
    }

    #[test]
    fn test_cjk_filter() {
        let ticket = Ticket::null();
        let filter = CharsetFilter::new_cjk(ticket);
        assert!(filter.allows('你'));
        assert!(filter.allows('好'));
        assert!(!filter.allows('a'));
        assert!(!filter.allows('1'));
    }

    #[test]
    fn test_ascii_filter() {
        let ticket = Ticket::null();
        let filter = CharsetFilter::new_ascii(ticket);
        assert!(filter.allows('a'));
        assert!(filter.allows('Z'));
        assert!(!filter.allows('你'));
    }

    #[test]
    fn test_custom_charset() {
        let ticket = Ticket::null();
        let filter = CharsetFilter::new_with_charset(ticket, "ABC123");
        assert!(filter.allows('A'));
        assert!(filter.allows('3'));
        assert!(!filter.allows('D'));
    }
}
