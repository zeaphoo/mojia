use std::collections::HashMap;
use std::sync::Arc;

use crate::candidate::Candidate;
use crate::commit_history::{CommitHistory, CommitRecord};
use crate::composition::Composition;
use crate::segmentation::SegmentStatus;

/// Notifier type (simple callback).
pub type Notifier = Vec<Box<dyn Fn(&Context) + Send + Sync>>;

/// Context: the mutable state of the current input session.
pub struct Context {
    pub input: String,
    pub caret_pos: usize,
    pub composition: Composition,
    pub commit_history: CommitHistory,
    options: HashMap<String, bool>,
    properties: HashMap<String, String>,
    // Notifiers
    pub commit_notifier: Notifier,
    pub select_notifier: Notifier,
    pub update_notifier: Notifier,
    pub delete_notifier: Notifier,
    pub abort_notifier: Notifier,
    // Tracks whether raw input has been consumed by confirmation
    raw_input_consumed: bool,
    /// Commit text produced by processors since the last `take_commit_text`.
    last_commit_text: String,
}

impl std::fmt::Debug for Context {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Context")
            .field("input", &self.input)
            .field("caret_pos", &self.caret_pos)
            .field("composition", &self.composition)
            .field("commit_history", &self.commit_history)
            .field("options", &self.options)
            .field("properties", &self.properties)
            .finish()
    }
}

impl Context {
    pub fn new() -> Self {
        Context {
            input: String::new(),
            caret_pos: 0,
            composition: Composition::new(),
            commit_history: CommitHistory::new(),
            options: HashMap::new(),
            properties: HashMap::new(),
            commit_notifier: Vec::new(),
            select_notifier: Vec::new(),
            update_notifier: Vec::new(),
            delete_notifier: Vec::new(),
            abort_notifier: Vec::new(),
            raw_input_consumed: false,
            last_commit_text: String::new(),
        }
    }

    // ── Input management ───────────────────────────────────────────────

    /// The caret as a byte offset that is also a character boundary.
    ///
    /// `input` is not always ASCII: the frontend appends punctuation to the
    /// composition (`ni，hao`, `sp【`), and those code points are up to three
    /// bytes wide. Every edit below is expressed in *characters* and converted
    /// to byte offsets here, because a byte count is only equal to a character
    /// count while the input stays ASCII — and `str::insert`/`drain` panic on
    /// an offset in the middle of a code point.
    fn caret_boundary(&self) -> usize {
        let mut pos = self.caret_pos.min(self.input.len());
        while pos > 0 && !self.input.is_char_boundary(pos) {
            pos -= 1;
        }
        pos
    }

    pub fn push_input(&mut self, ch: char) -> bool {
        let pos = self.caret_boundary();
        self.input.insert(pos, ch);
        self.caret_pos = pos + ch.len_utf8();
        self.notify_update();
        true
    }

    pub fn push_input_str(&mut self, s: &str) -> bool {
        let pos = self.caret_boundary();
        self.input.insert_str(pos, s);
        self.caret_pos = pos + s.len();
        self.notify_update();
        true
    }

    /// Remove `len` characters before the caret (Backspace).
    pub fn pop_input(&mut self, len: usize) -> bool {
        let caret = self.caret_boundary();
        let mut start = caret;
        for _ in 0..len {
            match self.input[..start].chars().next_back() {
                Some(ch) => start -= ch.len_utf8(),
                None => return false,
            }
        }
        if start == caret {
            return false;
        }
        self.input.drain(start..caret);
        self.caret_pos = start;
        self.notify_update();
        true
    }

    /// Remove `len` characters after the caret (Delete).
    pub fn delete_input(&mut self, len: usize) -> bool {
        let caret = self.caret_boundary();
        let mut end = caret;
        for _ in 0..len {
            match self.input[end..].chars().next() {
                Some(ch) => end += ch.len_utf8(),
                None => break,
            }
        }
        if end <= caret {
            return false;
        }
        self.input.drain(caret..end);
        self.caret_pos = caret;
        self.notify_update();
        true
    }

    pub fn clear_non_confirmed_composition(&mut self) {
        let segments = self.composition.segments_mut();
        let mut kept = Vec::new();
        for seg in segments.segments_mut() {
            if seg.status == crate::segmentation::SegmentStatus::Confirmed {
                kept.push(seg.clone());
            }
        }
        // Rebuild
        segments.clear();
        for seg in kept {
            segments.add_segment(seg);
        }
    }

    pub fn clear_input(&mut self) {
        self.input.clear();
        self.caret_pos = 0;
        self.notify_update();
    }

    pub fn abort_composition(&mut self) {
        self.clear_input();
        self.composition.clear();
        for f in &self.abort_notifier {
            f(self);
        }
    }

    // ── Candidate selection ────────────────────────────────────────────

    pub fn select(&mut self, index: usize) -> bool {
        // Find the first non-confirmed segment and select from it
        let seg_idx = self
            .composition
            .segments_mut()
            .segments()
            .iter()
            .position(|s| s.status != SegmentStatus::Confirmed);

        match seg_idx {
            Some(idx) => {
                // Check if the candidate exists in a separate scope to avoid borrow conflicts
                let has_candidate = {
                    let seg = &self.composition.segments_mut().segments_mut()[idx];
                    seg.menu
                        .as_ref()
                        .map_or(false, |m| index < m.read().candidate_count())
                };
                if has_candidate {
                    let segment = &mut self.composition.segments_mut().segments_mut()[idx];
                    segment.selected_index = index;
                    segment.status = SegmentStatus::Selected;
                    for f in &self.select_notifier {
                        f(self);
                    }
                    return true;
                }
                false
            }
            None => false,
        }
    }

    pub fn highlight(&mut self, index: usize) -> bool {
        let seg_idx = self
            .composition
            .segments_mut()
            .segments()
            .iter()
            .position(|s| s.status != SegmentStatus::Confirmed);

        match seg_idx {
            Some(idx) => {
                let has_candidate = {
                    let seg = &self.composition.segments_mut().segments_mut()[idx];
                    seg.menu.as_ref().map_or(false, |m| {
                        index < m.read().candidate_count() && seg.selected_index != index
                    })
                };
                if has_candidate {
                    let segment = &mut self.composition.segments_mut().segments_mut()[idx];
                    segment.selected_index = index;
                    return true;
                }
                false
            }
            None => false,
        }
    }

    pub fn confirm_current_selection(&mut self) -> bool {
        let seg_idx = self
            .composition
            .segments_mut()
            .segments()
            .iter()
            .position(|s| s.status == SegmentStatus::Selected);

        match seg_idx {
            Some(idx) => {
                let segment = &mut self.composition.segments_mut().segments_mut()[idx];
                segment.status = SegmentStatus::Confirmed;
                // Remove consumed input
                let start = segment.start;
                let end = segment.end;
                if !self.raw_input_consumed {
                    if end <= self.input.len() {
                        self.input.drain(start..end);
                        self.caret_pos = self.caret_pos.saturating_sub(end - start);
                        self.raw_input_consumed = true;
                    }
                }
                true
            }
            None => false,
        }
    }

    pub fn delete_candidate(&mut self, index: usize) -> bool {
        let seg_idx = self
            .composition
            .segments_mut()
            .segments()
            .iter()
            .position(|s| s.status != SegmentStatus::Confirmed);

        match seg_idx {
            Some(idx) => {
                let _segment = &self.composition.segments_mut().segments_mut()[idx];
                // We don't actually delete candidates in this simplified model,
                // but we can mark them as removed
                for f in &self.delete_notifier {
                    f(self);
                }
                let _ = index;
                true
            }
            None => false,
        }
    }

    pub fn begin_editing(&mut self) {
        self.raw_input_consumed = false;
    }

    pub fn reopen_previous_segment(&mut self) -> bool {
        self.composition
            .segments_mut()
            .reopen_previous_segment(self.caret_pos)
    }

    pub fn clear_previous_segment(&mut self) -> bool {
        let len = self.composition.segments().len();
        if len < 1 {
            return false;
        }
        self.composition.segments_mut().reset_to(len - 1);
        true
    }

    // ── Commit ─────────────────────────────────────────────────────────

    pub fn commit(&mut self) -> bool {
        let text = self.get_commit_text();
        if text.is_empty() {
            return false;
        }
        self.commit_text(&text);
        true
    }

    /// Commit explicit text (used by `ascii_composer` switch styles, where the
    /// committed string is not necessarily the confirmed composition).
    pub fn commit_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.last_commit_text.push_str(text);
        self.commit_history.push(CommitRecord::new("commit", text));
        self.clear_input();
        self.composition.clear();
        self.raw_input_consumed = false;
        for f in &self.commit_notifier {
            f(self);
        }
    }

    /// Take commit text produced by processors since the last call.
    pub fn take_commit_text(&mut self) -> String {
        std::mem::take(&mut self.last_commit_text)
    }

    pub fn get_commit_text(&self) -> String {
        // If input is not empty and there are confirmed segments, commit those
        // Otherwise commit the raw input
        if !self.composition.is_empty() {
            let text = self.composition.get_commit_text();
            if !text.is_empty() {
                return text;
            }
        }
        self.input.clone()
    }

    pub fn get_script_text(&self) -> String {
        self.composition.get_script_text(true)
    }

    pub fn get_preedit(&self) -> crate::composition::Preedit {
        self.composition
            .get_preedit(&self.input, self.caret_pos, "|")
    }

    pub fn is_composing(&self) -> bool {
        !self.input.is_empty() || !self.composition.is_empty()
    }

    pub fn has_menu(&self) -> bool {
        self.composition
            .segments()
            .segments()
            .iter()
            .any(|s| s.menu.is_some() && !s.menu.as_ref().unwrap().read().is_empty())
    }

    pub fn get_selected_candidate(&self) -> Option<Arc<Candidate>> {
        self.composition
            .segments()
            .segments()
            .iter()
            .find(|s| s.status == SegmentStatus::Selected)
            .and_then(|s| s.get_selected_candidate())
    }

    // ── Options ────────────────────────────────────────────────────────

    pub fn set_option(&mut self, name: &str, value: bool) {
        self.options.insert(name.to_string(), value);
    }

    pub fn get_option(&self, name: &str) -> bool {
        self.options.get(name).copied().unwrap_or(false)
    }

    pub fn set_property(&mut self, name: &str, value: &str) {
        self.properties.insert(name.to_string(), value.to_string());
    }

    pub fn get_property(&self, name: &str) -> Option<&str> {
        self.properties.get(name).map(|s| s.as_str())
    }

    pub fn clear_transient_options(&mut self) {
        self.options.retain(|k, _| k.starts_with('_'));
    }

    pub fn options(&self) -> &HashMap<String, bool> {
        &self.options
    }

    pub fn properties(&self) -> &HashMap<String, String> {
        &self.properties
    }

    // ── Composition management ─────────────────────────────────────────

    pub fn set_composition(&mut self, comp: Composition) {
        self.composition = comp;
    }

    // ── Notifiers ──────────────────────────────────────────────────────

    fn notify_update(&self) {
        for f in &self.update_notifier {
            f(self);
        }
    }
}

impl Default for Context {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The composition is not always ASCII: the frontend appends punctuation
    /// (`sp【`, `ni，hao`). Editing by bytes panicked on those code points and
    /// killed the D-Bus task handling the key, freezing the frontend.
    #[test]
    fn editing_counts_characters_not_bytes() {
        let mut ctx = Context::new();
        ctx.push_input_str("sp【");
        assert_eq!(ctx.caret_pos, 5, "caret is a byte offset");
        assert!(ctx.pop_input(1));
        assert_eq!(ctx.input, "sp");
        assert_eq!(ctx.caret_pos, 2);

        ctx.push_input('【');
        assert_eq!(ctx.input, "sp【");
        assert_eq!(ctx.caret_pos, 5);
        assert!(ctx.pop_input(2));
        assert_eq!(ctx.input, "s");
        assert_eq!(ctx.caret_pos, 1);

        // Not enough characters left: nothing is deleted.
        assert!(!ctx.pop_input(5));
        assert_eq!(ctx.input, "s");
    }

    #[test]
    fn delete_forward_counts_characters() {
        let mut ctx = Context::new();
        ctx.push_input_str("ab【cd");
        ctx.caret_pos = 1;
        assert!(ctx.delete_input(1));
        assert_eq!(ctx.input, "a【cd");
        assert!(ctx.delete_input(1));
        assert_eq!(ctx.input, "acd", "the whole mark is removed");
        assert_eq!(ctx.caret_pos, 1);
    }

    #[test]
    fn push_input_keeps_the_caret_on_a_character_boundary() {
        let mut ctx = Context::new();
        ctx.push_input('【');
        ctx.push_input('a');
        assert_eq!(ctx.input, "【a");
        assert_eq!(ctx.caret_pos, 4);
        assert!(ctx.input.is_char_boundary(ctx.caret_pos));
    }
}
