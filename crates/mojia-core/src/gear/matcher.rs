//! Matcher: regex-pattern based segmentor.
//!
//! Mirrors librime's rime::Matcher.
//!
//! Uses regex patterns to identify segments matching patterns
//! like URLs, numbers, emails, or custom patterns from config.

use crate::processor::Segmentor;
use crate::segmentation::{Segment, Segmentation};

/// A matcher pattern: tag + regex.
#[derive(Debug, Clone)]
pub struct MatcherPattern {
    pub name: String,
    pub pattern: String,
    pub tag: String,
}

#[derive(Debug)]
pub struct Matcher {
    patterns: Vec<MatcherPattern>,
}

impl Matcher {
    pub fn new(patterns: Vec<MatcherPattern>) -> Self {
        Matcher { patterns }
    }

    pub fn empty() -> Self {
        Matcher {
            patterns: Vec::new(),
        }
    }
}

impl Segmentor for Matcher {
    fn proceed(&self, segmentation: &mut Segmentation) -> bool {
        let input = segmentation.input().to_string();
        if input.is_empty() {
            return false;
        }

        let start_pos = segmentation.get_current_start_position();
        if start_pos >= input.len() {
            return false;
        }

        let remaining = &input[start_pos..];

        for pattern in &self.patterns {
            if let Ok(re) = regex::Regex::new(&pattern.pattern) {
                if let Some(m) = re.find(remaining) {
                    if m.start() == 0 {
                        // Match starts at current position
                        let end = start_pos + m.end();
                        let mut segment = Segment::new(start_pos, end);
                        segment.tags.insert(pattern.tag.clone());
                        if segmentation.add_segment(segment) {
                            return true;
                        }
                    }
                }
            }
        }

        false
    }
}
