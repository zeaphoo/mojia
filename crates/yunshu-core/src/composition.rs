use crate::segmentation::{Segment, SegmentStatus, Segmentation};

/// Preedit display information.
#[derive(Debug, Clone)]
pub struct Preedit {
    pub text: String,
    pub caret_pos: usize,
    pub sel_start: usize,
    pub sel_end: usize,
}

/// Composition extends Segmentation with commit/preedit formatting.
#[derive(Debug, Clone)]
pub struct Composition {
    segments: Segmentation,
}

impl Composition {
    pub fn new() -> Self {
        Composition {
            segments: Segmentation::new(),
        }
    }

    pub fn has_finished_composition(&self) -> bool {
        if self.segments.is_empty() {
            return false;
        }
        // All segments must be confirmed or selected
        self.segments
            .segments()
            .iter()
            .all(|s| matches!(s.status, SegmentStatus::Confirmed | SegmentStatus::Selected))
    }

    pub fn get_preedit(
        &self,
        full_input: &str,
        caret_pos: usize,
        caret: &str,
    ) -> Preedit {
        let mut text = String::new();
        let mut sel_start = 0;
        let mut sel_end = 0;

        for seg in self.segments.segments() {
            if !text.is_empty() {
                text.push(' ');
            }
            let seg_start = text.len();
            // Segments and input can briefly disagree (a processor may have
            // edited one but not the other); never panic on that, just show
            // what is there.
            let raw = full_input.get(seg.start..seg.end).unwrap_or("");

            match seg.status {
                SegmentStatus::Confirmed => {
                    // Show committed text
                    if let Some(cand) = seg.get_selected_candidate() {
                        text.push_str(&cand.text);
                    } else {
                        text.push_str(raw);
                    }
                }
                SegmentStatus::Selected | SegmentStatus::Guess => {
                    // Show candidate preedit or raw input
                    if let Some(cand) = seg.get_selected_candidate() {
                        if !cand.preedit.is_empty() {
                            text.push_str(&cand.preedit);
                        } else {
                            text.push_str(raw);
                        }
                    } else {
                        text.push_str(raw);
                    }
                    sel_start = seg_start;
                    sel_end = text.len();
                }
                SegmentStatus::Void => {
                    text.push_str(raw);
                }
            }
        }

        Preedit {
            text,
            caret_pos,
            sel_start,
            sel_end,
        }
    }

    pub fn get_prompt(&self) -> String {
        self.segments
            .segments()
            .iter()
            .find_map(|s| {
                if !s.prompt.is_empty() {
                    Some(s.prompt.clone())
                } else {
                    None
                }
            })
            .unwrap_or_default()
    }

    pub fn get_commit_text(&self) -> String {
        let mut result = String::new();
        for seg in self.segments.segments() {
            if seg.status == SegmentStatus::Confirmed
                || seg.status == SegmentStatus::Selected
            {
                if let Some(cand) = seg.get_selected_candidate() {
                    if !result.is_empty() {
                        result.push(' ');
                    }
                    result.push_str(&cand.text);
                }
            }
        }
        result
    }

    /// Get the script text (the raw input, optionally keeping selection).
    pub fn get_script_text(&self, _keep_selection: bool) -> String {
        let mut result = String::new();
        for seg in self.segments.segments() {
            if let Some(cand) = seg.get_selected_candidate() {
                if !result.is_empty() {
                    result.push(' ');
                }
                result.push_str(&cand.preedit);
            }
        }
        result
    }

    /// Get text before the given position.
    pub fn get_text_before(&self, pos: usize) -> String {
        let mut result = String::new();
        for seg in self.segments.segments() {
            if seg.start >= pos {
                break;
            }
            if let Some(cand) = seg.get_selected_candidate() {
                result.push_str(&cand.text);
            } else {
                result.push_str(
                    self.segments
                        .input()
                        .get(seg.start..seg.end)
                        .unwrap_or(""),
                );
            }
        }
        result
    }

    pub fn segments(&self) -> &Segmentation {
        &self.segments
    }

    pub fn segments_mut(&mut self) -> &mut Segmentation {
        &mut self.segments
    }

    /// Access the underlying segmentation for reading.
    pub fn segmentation(&self) -> &Segmentation {
        &self.segments
    }

    /// Access the underlying segmentation for mutation.
    pub fn segmentation_mut(&mut self) -> &mut Segmentation {
        &mut self.segments
    }

    /// Set the segmentation from a builder.
    pub fn set_segmentation(&mut self, segmentation: Segmentation) {
        self.segments = segmentation;
    }

    /// Check if the composition is empty.
    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }

    /// Get the current start position (where translation should continue).
    pub fn get_current_start_position(&self) -> usize {
        self.segments.get_current_start_position()
    }

    /// Get the current end position (end of last non-confirmed segment).
    pub fn get_current_end_position(&self) -> usize {
        self.segments.get_current_end_position()
    }

    /// Get the length of the current segment's text.
    pub fn get_current_segment_length(&self) -> usize {
        self.segments.get_current_segment_length()
    }

    /// Get the confirmed position (end of last confirmed segment).
    pub fn get_confirmed_position(&self) -> usize {
        self.segments.get_confirmed_position()
    }

    /// Iterate over segments.
    pub fn iter(&self) -> std::slice::Iter<'_, Segment> {
        self.segments.segments().iter()
    }

    /// Get last segment.
    pub fn back(&self) -> Option<&Segment> {
        self.segments.segments().last()
    }

    /// Pop the last segment.
    pub fn pop_back(&mut self) {
        self.segments.pop_back();
    }

    /// Push a segment.
    pub fn push_back(&mut self, seg: Segment) {
        self.segments.push_back(seg);
    }

    /// Clear the composition.
    pub fn clear(&mut self) {
        self.segments.clear();
    }
}

impl Default for Composition {
    fn default() -> Self {
        Self::new()
    }
}
