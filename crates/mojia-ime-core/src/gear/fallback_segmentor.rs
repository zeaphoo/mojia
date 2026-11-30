//! FallbackSegmentor: catches remaining unsegmented input.
//!
//! Mirrors librime's rime::FallbackSegmentor.
//!
//! Creates a single segment covering all remaining unsegmented input.
//! This is the last segmentor in the chain, ensuring all input is covered.

use crate::processor::Segmentor;
use crate::segmentation::{Segment, Segmentation};

#[derive(Debug)]
pub struct FallbackSegmentor;

impl FallbackSegmentor {
    pub fn new() -> Self {
        FallbackSegmentor
    }
}

impl Segmentor for FallbackSegmentor {
    fn proceed(&self, segmentation: &mut Segmentation) -> bool {
        let input = segmentation.input();
        if input.is_empty() {
            return false;
        }

        let start_pos = segmentation.get_current_start_position();
        if start_pos >= input.len() {
            return false;
        }

        // Create a single segment covering all remaining input. It is tagged
        // `raw` so that digit keys inside it stay literal text instead of
        // becoming candidate selectors; the menu gets raw fallback candidates
        // (see `PinyinEngine::raw_fallback_candidates`).
        let mut segment = Segment::new(start_pos, input.len());
        segment.tags.insert("raw".to_string());
        segmentation.add_segment(segment);
        true
    }
}

impl Default for FallbackSegmentor {
    fn default() -> Self {
        Self::new()
    }
}
