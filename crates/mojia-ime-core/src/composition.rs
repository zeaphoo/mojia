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

    pub fn get_preedit(&self, full_input: &str, caret_pos: usize, caret: &str) -> Preedit {
        let mut text = String::new();
        let mut sel_start = 0;
        let mut sel_end = 0;
        // (input_start, input_end, text_start, text_end) per segment, so the
        // caret can follow when the displayed text is longer than the input
        // (`ni hao` for the input `nihao`).
        let mut spans: Vec<(usize, usize, usize, usize)> = Vec::new();

        // Punctuation hugs the text around it: `ni hao，ma`, not `ni hao ， ma`.
        let mut previous_is_mark = false;
        for seg in self.segments.segments() {
            let is_mark = seg.has_tag("punct");
            if !text.is_empty() && !is_mark && !previous_is_mark {
                text.push(' ');
            }
            let seg_text_start = text.len();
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
                // A segment being composed. The segment's own preedit
                // (`ni hao`) wins, then the selected candidate's, then the
                // raw input. `Void` segments are still composing: the abc
                // segment keeps that status until a candidate is chosen.
                SegmentStatus::Selected | SegmentStatus::Guess | SegmentStatus::Void => {
                    // A literal segment is still the text the user typed. Its
                    // first candidate may be just the prefix (`40` in `40ge`),
                    // so showing the highlighted candidate's preedit would hide
                    // the `ge` that is still part of the input.
                    if seg.has_tag("raw") {
                        text.push_str(raw);
                    } else {
                        // A candidate that knows its own spelling wins (`hello`
                        // from the English table, translated punctuation); the
                        // syllable-by-syllable preedit the engine computed comes
                        // next (`ni hao`, `ni h`), then the raw input.
                        // The echo candidate carries the raw code as its
                        // preedit, which would hide the syllable separators.
                        let echo = seg
                            .get_selected_candidate()
                            .map(|cand| cand.r#type == "echo")
                            .unwrap_or(false);
                        if let Some(cand) = seg.get_selected_candidate() {
                            if !echo && !cand.preedit.is_empty() {
                                text.push_str(&cand.preedit);
                            } else if !seg.preedit.is_empty() {
                                text.push_str(&seg.preedit);
                            } else {
                                text.push_str(raw);
                            }
                        } else if !seg.preedit.is_empty() {
                            text.push_str(&seg.preedit);
                        } else {
                            text.push_str(raw);
                        }
                    }
                    sel_start = seg_start;
                    sel_end = text.len();
                }
            }
            spans.push((seg.start, seg.end, seg_text_start, text.len()));
            previous_is_mark = is_mark;
        }

        // The engine keeps the caret at the end of the input, so a caret that
        // sits after a segment maps to the end of that segment's display text.
        let input_caret = caret_pos.min(full_input.len());
        let mut caret_pos = input_caret;
        for (input_start, input_end, text_start, text_end) in &spans {
            if input_caret >= *input_end {
                caret_pos = text_end + (input_caret - input_end);
            } else if input_caret > *input_start {
                caret_pos = text_start + (input_caret - input_start);
            }
            if input_caret <= *input_end {
                break;
            }
        }
        let caret_pos = caret_pos.min(text.len());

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
        // Follow librime's `Context::GetCommitText`: confirmed/selected
        // segments commit their candidate text, every other segment commits
        // the raw input it covers. Pressing Return after a partial selection
        // (`ceshipush` → `测试`) therefore keeps the unselected remainder
        // (`push`) instead of silently dropping it.
        let input = self.segments.input();
        let mut result = String::new();
        let mut pos = 0;
        for seg in self.segments.segments() {
            let start = seg.start.min(input.len());
            let end = seg.end.min(input.len()).max(start);
            // Segments can be truncated (editors pop the last one before
            // committing): keep whatever lies before this segment too.
            if start > pos {
                result.push_str(input.get(pos..start).unwrap_or(""));
            }
            let candidate = match seg.status {
                SegmentStatus::Confirmed | SegmentStatus::Selected => seg.get_selected_candidate(),
                _ => None,
            };
            if let Some(cand) = candidate {
                result.push_str(&cand.text);
            } else {
                result.push_str(input.get(start..end).unwrap_or(""));
            }
            pos = pos.max(end);
        }
        // Text after the last segment (or after the last segment was removed
        // by `clear_previous_segment`) still belongs to the composition.
        if pos < input.len() {
            result.push_str(input.get(pos..).unwrap_or(""));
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
                result.push_str(self.segments.input().get(seg.start..seg.end).unwrap_or(""));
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
