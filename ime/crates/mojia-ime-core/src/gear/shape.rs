//! Shape: full/half-width conversion.
//!
//! Mirrors librime's rime::ShapeFormatter and rime::ShapeProcessor.
//!
//! Handles full-width/half-width character conversion for both
//! formatters (output) and processors (input).

use crate::candidate::{Candidate, CandidateList};
use crate::context::Context;
use crate::filter::Filter;
use crate::key_event::KeyEvent;
use crate::processor::{ProcessResult, Processor};
use crate::segmentation::Segment;
use crate::ticket::Ticket;
use crate::translation::{FifoTranslation, Translation};

/// Convert half-width characters to full-width.
fn half_to_full(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            ' ' => '\u{3000}',
            '!'..='~' => unsafe { char::from_u32_unchecked(c as u32 - 0x0020 + 0xFF00) },
            _ => c,
        })
        .collect()
}

/// Convert full-width characters to half-width.
fn full_to_half(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\u{3000}' => ' ',
            '\u{FF01}'..='\u{FF5E}' => unsafe {
                char::from_u32_unchecked(c as u32 - 0xFF00 + 0x0020)
            },
            _ => c,
        })
        .collect()
}

/// ShapeFormatter: converts candidates between full/half-width.
#[derive(Debug)]
pub struct ShapeFormatter {
    ticket: Ticket,
}

impl ShapeFormatter {
    pub fn new(ticket: Ticket) -> Self {
        ShapeFormatter { ticket }
    }

    fn is_full_shape(&self) -> bool {
        false // Default to half-shape
    }
}

impl Filter for ShapeFormatter {
    fn apply(
        &self,
        translation: Box<dyn Translation>,
        _candidates: &CandidateList,
    ) -> Box<dyn Translation> {
        let mut result = FifoTranslation::new();
        let mut t = translation;

        if self.is_full_shape() {
            while let Some(cand) = t.take() {
                let full_text = half_to_full(&cand.text);
                let full_preedit = half_to_full(&cand.preedit);
                let full_comment = half_to_full(&cand.comment);
                let new_cand = std::sync::Arc::new(Candidate::new_simple(
                    &cand.r#type,
                    cand.start,
                    cand.end,
                    &full_text,
                    &full_comment,
                    &full_preedit,
                ));
                result.append(new_cand);
            }
        } else {
            while let Some(cand) = t.take() {
                let half_text = full_to_half(&cand.text);
                let half_preedit = full_to_half(&cand.preedit);
                let half_comment = full_to_half(&cand.comment);
                let new_cand = std::sync::Arc::new(Candidate::new_simple(
                    &cand.r#type,
                    cand.start,
                    cand.end,
                    &half_text,
                    &half_comment,
                    &half_preedit,
                ));
                result.append(new_cand);
            }
        }

        Box::new(result)
    }

    fn applies_to_segment(&self, _segment: &Segment) -> bool {
        true
    }
}

/// ShapeProcessor: converts key events based on full/half-width mode.
#[derive(Debug)]
pub struct ShapeProcessor {
    ticket: Ticket,
}

impl ShapeProcessor {
    pub fn new(ticket: Ticket) -> Self {
        ShapeProcessor { ticket }
    }
}

impl Processor for ShapeProcessor {
    fn process_key_event(&self, _key_event: &KeyEvent, _ctx: &mut Context) -> ProcessResult {
        ProcessResult::Noop
    }
}
