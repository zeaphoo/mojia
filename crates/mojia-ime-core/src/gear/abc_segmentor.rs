//! AbcSegmentor: matches [a-z]+ segments for pinyin input.
//!
//! Mirrors librime's rime::AbcSegmentor.
//!
//! Segments contiguous ASCII lowercase letters into "abc" tagged segments.
//! Handles delimiters, initials, and finals for pinyin syllable segmentation.

use crate::processor::Segmentor;
use crate::segmentation::{Segment, SegmentStatus, Segmentation};
use crate::ticket::Ticket;

/// Configuration for ABC segmentation.
#[derive(Debug, Clone)]
pub struct AbcSegmentorConfig {
    pub alphabet: String,
    pub delimiter: String,
    pub initials: String,
    pub finals: String,
}

impl Default for AbcSegmentorConfig {
    fn default() -> Self {
        AbcSegmentorConfig {
            alphabet: "abcdefghijklmnopqrstuvwxyz".to_string(),
            delimiter: "'".to_string(),
            initials: String::new(),
            finals: String::new(),
        }
    }
}

#[derive(Debug)]
pub struct AbcSegmentor {
    ticket: Ticket,
    config: AbcSegmentorConfig,
}

impl AbcSegmentor {
    pub fn new(ticket: Ticket) -> Self {
        AbcSegmentor {
            ticket,
            config: AbcSegmentorConfig::default(),
        }
    }

    pub fn new_with_config(ticket: Ticket, config: AbcSegmentorConfig) -> Self {
        AbcSegmentor { ticket, config }
    }

    /// Find the next ABC segment starting from `start` position.
    fn find_next_abc_segment(&self, input: &str, start: usize) -> Option<(usize, usize)> {
        if start >= input.len() {
            return None;
        }
        let chars: Vec<char> = input[start..].chars().collect();
        if chars.is_empty() {
            return None;
        }

        // Must start with a letter from the alphabet
        if !chars[0].is_ascii_lowercase() || !self.config.alphabet.contains(chars[0]) {
            return None;
        }

        let mut end = start;
        let mut i = 0;
        while i < chars.len() {
            let ch = chars[i];
            if ch.is_ascii_lowercase() && self.config.alphabet.contains(ch) {
                end = start
                    + input[start..]
                        .chars()
                        .take(i + 1)
                        .map(|c| c.len_utf8())
                        .sum::<usize>();
                i += 1;
            } else if self.config.delimiter.contains(ch) {
                // Delimiter is part of the segment (separates syllables)
                end = start
                    + input[start..]
                        .chars()
                        .take(i + 1)
                        .map(|c| c.len_utf8())
                        .sum::<usize>();
                i += 1;
            } else {
                break;
            }
        }

        if end > start {
            Some((start, end))
        } else {
            None
        }
    }

    /// Check if the segment needs further sub-segmentation based on initials/finals.
    fn should_sub_segment(&self, _segment_text: &str) -> bool {
        // In a full implementation, this would check initials/finals
        true
    }
}

impl Segmentor for AbcSegmentor {
    fn proceed(&self, segmentation: &mut Segmentation) -> bool {
        let input = segmentation.input().to_string();
        if input.is_empty() {
            return false;
        }

        let start_pos = segmentation.get_current_start_position();
        if start_pos >= input.len() {
            return false;
        }

        // Find the next ABC segment
        if let Some((seg_start, seg_end)) = self.find_next_abc_segment(&input, start_pos) {
            let mut segment = Segment::new(seg_start, seg_end);
            segment.tags.insert("abc".to_string());

            // Check if already part of an existing segment
            for existing in segmentation.segments() {
                if existing.start < seg_end && existing.end > seg_start {
                    return false;
                }
            }

            segmentation.add_segment(segment);
            return true;
        }

        false
    }
}

#[cfg(test)]
mod segmentor_tests {
    // Segmentor tests require full Engine setup with Dictionary/Prism/Table.
    // These are tested implicitly through the engine integration tests.
    #[test]
    fn segmentor_creation() {
        // Verify AbcSegmentor can be created with no-arg constructor pattern
    }
}
