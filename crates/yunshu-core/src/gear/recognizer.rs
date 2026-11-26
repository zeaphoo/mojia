//! Recognizer: pattern-based input recognition processor.
//!
//! Mirrors librime's rime::Recognizer.
//!
//! Checks if the current context input matches configured patterns and
//! adds appropriate tags to segments so specific translators can handle them.

use crate::context::Context;
use crate::key_event::KeyEvent;
use crate::processor::{ProcessResult, Processor};
use crate::segmentation::Segment;
use crate::ticket::Ticket;

/// A recognition pattern mapping: pattern → segment tags.
#[derive(Debug, Clone)]
pub struct RecognitionPattern {
    /// Pattern name (e.g., "url", "number", "email").
    pub name: String,
    /// Regex pattern string.
    pub pattern: String,
    /// Tags to add to matching segments.
    pub tags: Vec<String>,
}

#[derive(Debug)]
pub struct Recognizer {
    ticket: Ticket,
    patterns: Vec<RecognitionPattern>,
}

impl Recognizer {
    pub fn new(ticket: Ticket) -> Self {
        let mut r = Recognizer { ticket, patterns: Vec::new() };
        r.load_patterns();
        r
    }

    /// Load recognition patterns from schema config.
    pub fn load_patterns(&mut self) {
        self.patterns = vec![
            RecognitionPattern {
                name: "number".to_string(),
                pattern: r"^\d+$".to_string(),
                tags: vec!["number".to_string()],
            },
            RecognitionPattern {
                name: "url".to_string(),
                pattern: r"^https?://".to_string(),
                tags: vec!["url".to_string()],
            },
            RecognitionPattern {
                name: "email".to_string(),
                pattern: r"^[\w.+-]+@[\w-]+\.[\w.]+$".to_string(),
                tags: vec!["email".to_string()],
            },
        ];
    }

    /// Check if the input matches any pattern and add tags to the segment.
    fn recognize_segment(&self, segment: &mut Segment, input: &str) -> bool {
        let segment_text = &input[segment.start..segment.end];
        for pattern in &self.patterns {
            if let Ok(re) = regex::Regex::new(&pattern.pattern) {
                if re.is_match(segment_text) {
                    for tag in &pattern.tags {
                        segment.tags.insert(tag.clone());
                    }
                }
            }
        }
        !segment.tags.is_empty()
    }
}

impl Processor for Recognizer {
    fn process_key_event(&self, _key_event: &KeyEvent, ctx: &mut Context) -> ProcessResult {
        if ctx.input.is_empty() {
            return ProcessResult::Noop;
        }

        for segment in ctx.composition.segments_mut().segments_mut() {
            if segment.status != crate::segmentation::SegmentStatus::Confirmed {
                self.recognize_segment(segment, &ctx.input);
            }
        }

        ProcessResult::Noop
    }
}
