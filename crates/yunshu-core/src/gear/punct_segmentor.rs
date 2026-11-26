//! PunctSegmentor: punctuation segmentor.
//!
//! Mirrors librime's rime::PunctSegmentor.
//!
//! Segments punctuation characters into "punct" tagged segments
//! for the Punctuator processor to handle.

use crate::processor::Segmentor;
use crate::segmentation::{Segment, Segmentation};

/// Characters considered as punctuation.
const PUNCT_CHARS: &[char] = &[
    ',', '.', '/', ';', '\'', '[', ']', '\\', '`',
    '!', '@', '#', '$', '%', '^', '&', '*', '(', ')',
    '-', '=', '_', '+', '{', '}', '|', ':', '"', '<', '>', '?', '~',
];

#[derive(Debug)]
pub struct PunctSegmentor;

impl PunctSegmentor {
    pub fn new() -> Self {
        PunctSegmentor
    }

    fn is_punct(ch: char) -> bool {
        PUNCT_CHARS.contains(&ch)
    }
}

impl Segmentor for PunctSegmentor {
    fn proceed(&self, segmentation: &mut Segmentation) -> bool {
        let input = segmentation.input();
        if input.is_empty() {
            return false;
        }

        let start_pos = segmentation.get_current_start_position();
        if start_pos >= input.len() {
            return false;
        }

        let chars: Vec<char> = input[start_pos..].chars().collect();
        if chars.is_empty() || !Self::is_punct(chars[0]) {
            return false;
        }

        let end = start_pos + chars[0].len_utf8();
        let mut segment = Segment::new(start_pos, end);
        segment.tags.insert("punct".to_string());
        segmentation.add_segment(segment);
        true
    }
}

impl Default for PunctSegmentor {
    fn default() -> Self {
        Self::new()
    }
}
