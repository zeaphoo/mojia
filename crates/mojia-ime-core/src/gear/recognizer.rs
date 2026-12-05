//! Recognizer: pattern-based input recognition processor.
//!
//! Mirrors librime's rime::Recognizer.
//!
//! Checks if the current context input matches configured patterns and
//! adds appropriate tags to segments so specific translators can handle them.

use crate::context::Context;
use crate::key_event::KeyEvent;
use crate::processor::{ProcessResult, Processor, Segmentor};
use crate::segmentation::{Segment, Segmentation};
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
    /// The same patterns, compiled once per process: matching runs on every
    /// keystroke and an engine is built per input context.
    compiled: std::sync::Arc<Vec<regex::Regex>>,
}

impl Recognizer {
    pub fn new(ticket: Ticket) -> Self {
        let mut r = Recognizer {
            ticket,
            patterns: Vec::new(),
            compiled: std::sync::Arc::new(Vec::new()),
        };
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
            // rime-ice's v-mode: `vfh`, `vbd`, `v1`, … select symbols from
            // `symbols_v.yaml` through the punct translator.
            RecognitionPattern {
                name: "punct".to_string(),
                pattern: r"^v([0-9]|10|[A-Za-z]+)$".to_string(),
                tags: vec!["punct".to_string()],
            },
        ];
        self.compiled = compiled_patterns(&self.patterns);
    }

    /// Whether any pattern matches the whole input.
    fn matches_any(&self, input: &str) -> bool {
        self.compiled.iter().any(|re| re.is_match(input))
    }

    /// Check the input against every pattern and tag the segment.
    ///
    /// rime matches the patterns against the whole input and applies the tags
    /// to the segment it is looking at, which is what makes `vfh` (a `punct`
    /// segment spread over several letters and digits) work.
    fn recognize_segment(&self, segment: &mut Segment, input: &str) -> bool {
        let mut tagged = false;
        for (pattern, re) in self.patterns.iter().zip(self.compiled.iter()) {
            if re.is_match(input) {
                for tag in &pattern.tags {
                    segment.tags.insert(tag.clone());
                    tagged = true;
                }
            }
        }
        tagged
    }
}

impl Segmentor for Recognizer {
    /// Tag the segments a segmentor just produced.
    ///
    /// The processor role can only tag the previous composition (Compose
    /// rebuilds the segments afterwards), so the real work happens here.
    fn proceed(&self, segmentation: &mut Segmentation) -> bool {
        let input = segmentation.input().to_string();
        let mut tagged = false;
        for segment in segmentation.segments_mut() {
            if segment.status == crate::segmentation::SegmentStatus::Confirmed {
                continue;
            }
            tagged |= self.recognize_segment(segment, &input);
        }
        tagged
    }
}

/// Compile the built-in patterns once; every engine shares them.
fn compiled_patterns(patterns: &[RecognitionPattern]) -> std::sync::Arc<Vec<regex::Regex>> {
    use std::sync::OnceLock;
    static CACHE: OnceLock<std::sync::Arc<Vec<regex::Regex>>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            std::sync::Arc::new(
                patterns
                    .iter()
                    .filter_map(|pattern| regex::Regex::new(&pattern.pattern).ok())
                    .collect(),
            )
        })
        .clone()
}

impl Recognizer {
    /// Key value of a printable character without modifiers.
    fn typed_char(key_event: &KeyEvent) -> Option<char> {
        if key_event.release()
            || key_event.ctrl()
            || key_event.alt()
            || key_event.super_()
            || !key_event.modifier.is_empty()
        {
            return None;
        }
        let ch = char::from_u32(key_event.keycode)?;
        (0x20..0x7f).contains(&(ch as u32)).then_some(ch)
    }
}

impl Processor for Recognizer {
    fn process_key_event(&self, key_event: &KeyEvent, ctx: &mut Context) -> ProcessResult {
        // Accept the key when the input *plus* this key matches a pattern, so
        // `v1`, `a@b.c` and friends reach the composition even though the
        // speller's alphabet has no digits or `@`. Mirrors librime's
        // `Recognizer`, which pushes the key itself and returns kAccepted.
        if let Some(ch) = Self::typed_char(key_event) {
            // Nothing is composing: a digit belongs to the application, it
            // must not open a panel (`1` in `1password` is typed in the app).
            // Digits only join a composition that is already there (`40ge`)
            // or select a candidate.
            if ctx.input.is_empty() && ch.is_ascii_digit() {
                return ProcessResult::Noop;
            }
            let mut extended = ctx.input.clone();
            extended.push(ch);
            // A pure-number literal segment keeps digits as text, so `400`
            // can be typed. Once the segment is mixed (`40ge`), digits get the
            // normal candidate-selection meaning and must reach Selector.
            let raw_numeric = ctx
                .composition
                .segments()
                .segments()
                .iter()
                .find(|segment| segment.status != crate::segmentation::SegmentStatus::Confirmed)
                .map_or(false, |segment| {
                    segment.has_tag("raw") && segment.is_pure_digit_text(&ctx.input)
                });
            if self.matches_any(&extended) || (raw_numeric && ch.is_ascii_digit()) {
                ctx.push_input(ch);
                return ProcessResult::Accepted;
            }
        }

        if ctx.input.is_empty() {
            return ProcessResult::Noop;
        }

        // Tag the segments of the composition that is on screen; the compose
        // pipeline tags the fresh ones through the `Segmentor` impl below.
        for segment in ctx.composition.segments_mut().segments_mut() {
            if segment.status != crate::segmentation::SegmentStatus::Confirmed {
                self.recognize_segment(segment, &ctx.input);
            }
        }

        ProcessResult::Noop
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ticket::Ticket;

    fn recognizer() -> Recognizer {
        Recognizer::new(Ticket::null())
    }

    #[test]
    fn accepts_keys_that_complete_a_pattern() {
        let recognizer = recognizer();
        let mut ctx = crate::context::Context::new();

        // `v` alone is ordinary input; `v1` completes the symbol trigger and
        // the recognizer itself pushes the digit (the speller would reject it).
        let mut key = KeyEvent::new(b'v' as u32, crate::key_event::Modifier::empty());
        assert!(matches!(
            recognizer.process_key_event(&key, &mut ctx),
            ProcessResult::Noop
        ));
        ctx.push_input('v');
        key = KeyEvent::new(b'1' as u32, crate::key_event::Modifier::empty());
        assert!(matches!(
            recognizer.process_key_event(&key, &mut ctx),
            ProcessResult::Accepted
        ));
        assert_eq!(ctx.input, "v1");
    }

    #[test]
    fn tags_a_symbol_trigger_segment() {
        let recognizer = recognizer();
        let mut segmentation = Segmentation::new();
        segmentation.reset("vfh");
        let mut segment = Segment::new(0, 3);
        segment.tags.insert("abc".to_string());
        segmentation.add_segment(segment);

        assert!(recognizer.proceed(&mut segmentation));
        assert!(segmentation.segments()[0].has_tag("punct"));
    }
}
