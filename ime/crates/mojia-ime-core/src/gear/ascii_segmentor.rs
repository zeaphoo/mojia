//! AsciiSegmentor: ASCII mode segmentor.
//!
//! Mirrors librime's rime::AsciiSegmentor.
//!
//! When ascii_mode is on, creates a single segment covering the entire input
//! with an "ascii" tag, allowing ascii-mode processors to handle it directly.

use crate::context::Context;
use crate::processor::Segmentor;
use crate::segmentation::{Segment, Segmentation};

#[derive(Debug)]
pub struct AsciiSegmentor;

impl AsciiSegmentor {
    pub fn new() -> Self {
        AsciiSegmentor
    }

    /// Check if ascii_mode is active.
    fn is_ascii_mode(&self, segmentation: &Segmentation) -> bool {
        // In a real implementation, check context option
        let _ = segmentation;
        false
    }
}

impl Segmentor for AsciiSegmentor {
    fn proceed(&self, segmentation: &mut Segmentation) -> bool {
        if !self.is_ascii_mode(segmentation) {
            return false;
        }

        let input = segmentation.input();
        if input.is_empty() {
            return false;
        }

        let start_pos = segmentation.get_current_start_position();
        if start_pos >= input.len() {
            return false;
        }

        // Create a single segment covering all remaining input
        let mut segment = Segment::new(start_pos, input.len());
        segment.tags.insert("ascii".to_string());
        segment.status = crate::segmentation::SegmentStatus::Guess;

        segmentation.add_segment(segment);
        true
    }
}

impl Default for AsciiSegmentor {
    fn default() -> Self {
        Self::new()
    }
}
