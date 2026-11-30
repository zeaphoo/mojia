//! AffixSegmentor: segments input by affix patterns (prefix, suffix, infix).
//!
//! Mirrors librime's `rime/gear/affix_segmentor.h`

use crate::context::Context;
use crate::processor::Segmentor;
use crate::segmentation::{Segment, Segmentation};
use crate::ticket::Ticket;

/// Segments input by affix (prefix/infix/suffix) patterns.
#[derive(Debug)]
pub struct AffixSegmentor {
    ticket: Ticket,
    tag: String,
    prefix: String,
    suffix: String,
    extra_tags: Vec<String>,
}

impl AffixSegmentor {
    pub fn new(ticket: Ticket) -> Self {
        AffixSegmentor {
            ticket,
            tag: String::new(),
            prefix: String::new(),
            suffix: String::new(),
            extra_tags: Vec::new(),
        }
    }

    pub fn new_with_config(
        ticket: Ticket,
        tag: &str,
        prefix: &str,
        suffix: &str,
        extra_tags: Vec<String>,
    ) -> Self {
        AffixSegmentor {
            ticket,
            tag: tag.to_string(),
            prefix: prefix.to_string(),
            suffix: suffix.to_string(),
            extra_tags,
        }
    }

    /// Check if the segmentor has a specific tag.
    pub fn has_tag(&self, tag: &str) -> bool {
        self.tag == tag || self.extra_tags.iter().any(|t| t == tag)
    }
}

impl Segmentor for AffixSegmentor {
    fn proceed(&self, segmentation: &mut Segmentation) -> bool {
        let input = segmentation.input();
        let start = segmentation.get_current_start_position();
        if start >= input.len() {
            return false;
        }

        let remaining = &input[start..];

        // Check for prefix
        if !self.prefix.is_empty() && remaining.starts_with(&self.prefix) {
            let end = start + self.prefix.len();
            let mut segment = Segment::new(start, end);
            segment.tags.insert(self.tag.clone());
            for t in &self.extra_tags {
                segment.tags.insert(t.clone());
            }
            segmentation.add_segment(segment);
            return true;
        }

        false
    }
}
