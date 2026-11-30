use std::collections::HashSet;
use std::sync::Arc;

use crate::candidate::Candidate;

/// Forward-declared Menu type (populated in menu.rs).
pub type MenuRef = std::sync::Arc<parking_lot::RwLock<crate::menu::Menu>>;

/// A segment in the input, with associated candidates and metadata.
#[derive(Debug, Clone)]
pub struct Segment {
    pub status: SegmentStatus,
    pub start: usize,
    pub end: usize,
    pub length: usize,
    pub tags: HashSet<String>,
    pub menu: Option<MenuRef>,
    pub selected_index: usize,
    pub prompt: String,
    /// Display text while the segment is being composed: the input with a
    /// delimiter between recognised syllables (`ni hao`), or the raw text when
    /// the segment is not syllable based. Empty means "show the raw input".
    pub preedit: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SegmentStatus {
    Void,
    Guess,
    Selected,
    Confirmed,
}

impl Segment {
    pub fn new(start: usize, end: usize) -> Self {
        Segment {
            status: SegmentStatus::Void,
            start,
            end,
            length: end - start,
            tags: HashSet::new(),
            menu: None,
            selected_index: 0,
            prompt: String::new(),
            preedit: String::new(),
        }
    }

    pub fn clear(&mut self) {
        self.status = SegmentStatus::Void;
        self.tags.clear();
        self.menu = None;
        self.selected_index = 0;
        self.prompt.clear();
    }

    pub fn close(&mut self) {
        self.status = SegmentStatus::Selected;
    }

    pub fn reopen(&mut self, caret_pos: usize) -> bool {
        if self.status == SegmentStatus::Confirmed {
            return false;
        }
        if caret_pos > self.start && caret_pos < self.end {
            self.end = caret_pos;
            self.length = self.end - self.start;
            self.status = SegmentStatus::Void;
            self.menu = None;
            true
        } else {
            false
        }
    }

    pub fn has_tag(&self, tag: &str) -> bool {
        self.tags.contains(tag)
    }

    pub fn has_any_tag_in(&self, tags: &[String]) -> bool {
        tags.iter().any(|t| self.tags.contains(t))
    }

    /// Whether this segment covers only ASCII digits. Used to keep number
    /// entry (`400`) literal while allowing digit selection in mixed literal
    /// segments (`40ge`).
    pub fn is_pure_digit_text(&self, input: &str) -> bool {
        input
            .get(self.start..self.end)
            .map(|text| !text.is_empty() && text.chars().all(|ch| ch.is_ascii_digit()))
            .unwrap_or(false)
    }

    pub fn get_candidate_at(&self, index: usize) -> Option<Arc<Candidate>> {
        self.menu.as_ref().and_then(|m| {
            let menu = m.read();
            menu.get_candidate_at(index)
        })
    }

    pub fn get_selected_candidate(&self) -> Option<Arc<Candidate>> {
        self.get_candidate_at(self.selected_index)
    }
}

/// Segmentation: a list of Segments covering the input.
#[derive(Debug, Clone)]
pub struct Segmentation {
    segments: Vec<Segment>,
    input: String,
}

impl Segmentation {
    pub fn new() -> Self {
        Segmentation {
            segments: Vec::new(),
            input: String::new(),
        }
    }

    pub fn reset(&mut self, input: &str) {
        self.segments.clear();
        self.input = input.to_string();
    }

    pub fn reset_to(&mut self, num_segments: usize) {
        self.segments.truncate(num_segments);
    }

    pub fn add_segment(&mut self, segment: Segment) -> bool {
        if segment.end > self.input.len() {
            return false;
        }
        // During segmentation the last segment is a placeholder at the current
        // start position (see `PinyinEngine::compose_pipeline`). Replace it
        // with the first real segment instead of keeping an empty one around.
        if let Some(last) = self.segments.last_mut() {
            if last.start == last.end && last.end == segment.start {
                *last = segment;
                return true;
            }
        }
        // Don't add overlapping segments
        if let Some(last) = self.segments.last() {
            if segment.start < last.end {
                return false;
            }
        }
        self.segments.push(segment);
        true
    }

    pub fn forward(&mut self) -> bool {
        let current_end = self.get_current_end_position();
        if current_end >= self.input.len() {
            return false;
        }
        // Add a void segment starting at current_end
        self.segments
            .push(Segment::new(current_end, self.input.len()));
        true
    }

    pub fn trim(&mut self) -> bool {
        // Remove trailing segments that haven't been guessed
        while let Some(last) = self.segments.last() {
            if last.status == SegmentStatus::Void && last.menu.is_none() {
                self.segments.pop();
            } else {
                break;
            }
        }
        // If we removed all segments, add initial one
        if self.segments.is_empty() && !self.input.is_empty() {
            self.segments.push(Segment::new(0, self.input.len()));
            true
        } else {
            false
        }
    }

    pub fn has_finished_segmentation(&self) -> bool {
        if self.segments.is_empty() {
            return false;
        }
        self.get_current_end_position() >= self.input.len()
    }

    pub fn get_current_start_position(&self) -> usize {
        // The next segment starts where the previous one ended. During the
        // first pass the last segment is a zero-length placeholder, so both
        // `start` and `end` point at the same position.
        self.segments.last().map_or(0, |s| s.end)
    }

    pub fn get_current_end_position(&self) -> usize {
        self.segments.last().map_or(0, |s| s.end)
    }

    pub fn get_current_segment_length(&self) -> usize {
        self.segments.last().map_or(0, |s| s.length)
    }

    pub fn get_confirmed_position(&self) -> usize {
        let mut pos = 0;
        for seg in &self.segments {
            if seg.status == SegmentStatus::Confirmed {
                pos = seg.end;
            } else {
                break;
            }
        }
        pos
    }

    pub fn input(&self) -> &str {
        &self.input
    }

    pub fn segments(&self) -> &[Segment] {
        &self.segments
    }

    pub fn segments_mut(&mut self) -> &mut [Segment] {
        &mut self.segments
    }

    pub fn len(&self) -> usize {
        self.segments.len()
    }

    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }

    pub fn get(&self, index: usize) -> Option<&Segment> {
        self.segments.get(index)
    }

    pub fn get_mut(&mut self, index: usize) -> Option<&mut Segment> {
        self.segments.get_mut(index)
    }

    pub fn last(&self) -> Option<&Segment> {
        self.segments.last()
    }

    pub fn last_mut(&mut self) -> Option<&mut Segment> {
        self.segments.last_mut()
    }

    pub fn clear(&mut self) {
        self.segments.clear();
        self.input.clear();
    }

    pub fn set_input(&mut self, input: &str) {
        self.input = input.to_string();
    }

    pub fn add_segment_front(&mut self, segment: Segment) {
        self.segments.insert(0, segment);
    }

    /// Pop the last segment.
    pub fn pop_back(&mut self) {
        self.segments.pop();
    }

    /// Push a segment to the back.
    pub fn push_back(&mut self, seg: Segment) {
        self.segments.push(seg);
    }

    /// Reopen the previous segment for editing at the given caret position.
    pub fn reopen_previous_segment(&mut self, caret_pos: usize) -> bool {
        if self.segments.len() < 2 {
            return false;
        }
        let last_idx = self.segments.len() - 1;
        let prev_idx = last_idx - 1;
        if self.segments[prev_idx].reopen(caret_pos) {
            self.segments.truncate(last_idx);
            true
        } else {
            false
        }
    }
}

impl Default for Segmentation {
    fn default() -> Self {
        Self::new()
    }
}

impl IntoIterator for Segmentation {
    type Item = Segment;
    type IntoIter = std::vec::IntoIter<Segment>;

    fn into_iter(self) -> Self::IntoIter {
        self.segments.into_iter()
    }
}
