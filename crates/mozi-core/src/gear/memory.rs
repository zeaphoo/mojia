//! Memory: commit recorder with user dictionary integration.
//!
//! Mirrors librime's `rime/gear/memory.h` and `rime/gear/memory.cc`
//! Tracks committed text, updates user dictionary, handles delete/undo.

use std::sync::Arc;

use crate::candidate::Candidate;
use crate::context::Context;
use crate::dict::user_dictionary::UserDictionary;
use crate::dict_entry::DictEntry;
use crate::dict_loader::Dictionary;
use crate::segmentation::{Segment, SegmentStatus};
use crate::ticket::Ticket;

/// Commit entry records a sequence of committed phrases.
#[derive(Debug, Clone, Default)]
pub struct CommitEntry {
    pub text: String,
    pub code: String,
    pub elements: Vec<Arc<DictEntry>>,
}

impl CommitEntry {
    pub fn new() -> Self {
        CommitEntry {
            text: String::new(),
            code: String::new(),
            elements: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.code.clear();
        self.elements.clear();
    }

    /// Append a phrase (candidate text + code) to this commit entry.
    pub fn append(&mut self, text: &str, code: &str, entry: Option<Arc<DictEntry>>) {
        self.text.push_str(text);
        if !self.code.is_empty() && !code.is_empty() {
            self.code.push(' ');
        }
        self.code.push_str(code);
        if let Some(e) = entry {
            self.elements.push(e);
        }
    }

    pub fn length(&self) -> usize {
        self.elements.len()
    }
}

/// Memory: records commits and feeds user dictionary learning.
#[derive(Debug)]
pub struct Memory {
    ticket: Ticket,
    dictionary: Option<Dictionary>,
    user_dict: Option<UserDictionary>,
    max_phrase_length: usize,
}

impl Memory {
    pub fn new(ticket: Ticket) -> Self {
        Memory {
            ticket,
            dictionary: None,
            user_dict: None,
            max_phrase_length: 5,
        }
    }

    pub fn with_user_dict(ticket: Ticket, user_dict: UserDictionary) -> Self {
        Memory {
            ticket,
            dictionary: None,
            user_dict: Some(user_dict),
            max_phrase_length: 5,
        }
    }

    pub fn set_dictionary(&mut self, dict: Dictionary) {
        self.dictionary = Some(dict);
    }

    pub fn set_user_dict(&mut self, user_dict: UserDictionary) {
        self.user_dict = Some(user_dict);
    }

    /// Memorize a commit entry: update user dictionary with each element.
    pub fn memorize(&mut self, entry: &CommitEntry) -> bool {
        let user_dict = match &mut self.user_dict {
            Some(ud) => ud,
            None => return false,
        };

        if entry.is_empty() {
            return false;
        }

        // Update the full phrase
        if !entry.code.is_empty() {
            user_dict.update_entry(&entry.text, &entry.code, 1);
        }

        // For long phrases, also update individual elements
        if entry.elements.len() > 1 && entry.elements.len() <= self.max_phrase_length {
            for elem in &entry.elements {
                if !elem.text.is_empty() {
                    let elem_code = elem
                        .code
                        .iter()
                        .map(|id| id.to_string())
                        .collect::<Vec<_>>()
                        .join(" ");
                    if !elem_code.is_empty() {
                        user_dict.update_entry(&elem.text, &elem_code, 0);
                    }
                }
            }
        }

        true
    }

    /// Called when a commit happens. Extracts phrases from composition and memorizes.
    pub fn on_commit(&mut self, ctx: &Context) {
        if self.user_dict.is_none() {
            return;
        }

        self.start_session();

        let mut commit_entry = CommitEntry::new();
        let segments = ctx.composition.segments().segments();

        for seg in segments {
            self.process_segment_on_commit(&mut commit_entry, seg);
        }

        // Save any remaining entry
        if !commit_entry.is_empty() {
            self.memorize(&commit_entry);
            commit_entry.clear();
        }

        self.finish_session();
    }

    /// Process a segment during commit recording.
    fn process_segment_on_commit(&self, commit_entry: &mut CommitEntry, seg: &Segment) {
        let selected = match seg.get_selected_candidate() {
            Some(c) => c,
            None => return,
        };

        // Get the code for this segment from the input
        let code = String::new(); // In full impl, extract from syllable graph

        commit_entry.append(&selected.text, &code, None);

        // If segment is confirmed, save accumulated entry
        if seg.status == SegmentStatus::Confirmed {
            // Will be saved by caller
        }
    }

    /// Delete an entry from user dictionary.
    pub fn delete_entry(&mut self, text: &str, code: &str) -> bool {
        match &mut self.user_dict {
            Some(ud) => ud.update_entry(text, code, -1),
            None => false,
        }
    }

    // ── Session management ────────────────────────────────────────────

    /// Start a user dictionary session (transaction).
    pub fn start_session(&mut self) -> bool {
        match &mut self.user_dict {
            Some(ud) => ud.new_transaction(),
            None => false,
        }
    }

    /// Finish (commit) the user dictionary session.
    pub fn finish_session(&mut self) -> bool {
        match &mut self.user_dict {
            Some(ud) => ud.commit_pending_transaction(),
            None => false,
        }
    }

    /// Discard (revert) the user dictionary session.
    pub fn discard_session(&mut self) -> bool {
        match &mut self.user_dict {
            Some(ud) => ud.revert_transaction(),
            None => false,
        }
    }

    // ── Accessors ─────────────────────────────────────────────────────

    pub fn dictionary(&self) -> Option<&Dictionary> {
        self.dictionary.as_ref()
    }

    pub fn user_dict(&self) -> Option<&UserDictionary> {
        self.user_dict.as_ref()
    }

    pub fn user_dict_mut(&mut self) -> Option<&mut UserDictionary> {
        self.user_dict.as_mut()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_commit_entry_append() {
        let mut entry = CommitEntry::new();
        assert!(entry.is_empty());

        entry.append("你", "ni", None);
        entry.append("好", "hao", None);

        assert_eq!(entry.text, "你好");
        assert_eq!(entry.code, "ni hao");
        assert!(!entry.is_empty());
    }

    #[test]
    fn test_memory_memorize() {
        let user_dict = UserDictionary::in_memory();
        let mut memory = Memory::with_user_dict(Ticket::null(), user_dict);

        let mut entry = CommitEntry::new();
        entry.append("你好", "ni hao", None);

        assert!(memory.memorize(&entry));

        let ud = memory.user_dict().unwrap();
        assert!(ud.contains("你好", "ni hao"));
    }

    #[test]
    fn test_memory_delete_entry() {
        let user_dict = UserDictionary::in_memory();
        let mut memory = Memory::with_user_dict(Ticket::null(), user_dict);

        let mut entry = CommitEntry::new();
        entry.append("你好", "ni hao", None);
        memory.memorize(&entry);

        assert!(memory.user_dict().unwrap().contains("你好", "ni hao"));

        memory.delete_entry("你好", "ni hao");
        assert!(!memory.user_dict().unwrap().contains("你好", "ni hao"));
    }

    #[test]
    fn test_memory_session() {
        let user_dict = UserDictionary::in_memory();
        let mut memory = Memory::with_user_dict(Ticket::null(), user_dict);

        assert!(memory.start_session());
        assert!(memory.finish_session());
        assert!(memory.start_session());
        assert!(memory.discard_session());
    }
}
