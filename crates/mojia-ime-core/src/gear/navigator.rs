//! Navigator: cursor movement processor with syllable-span awareness.
//!
//! Mirrors librime's `rime/gear/navigator.h` and `rime/gear/navigator.cc`
//! Provides 12 actions: Rewind, Forward, Left/RightByChar, Left/RightBySyllable,
//! Home, End, plus no-loop variants.

use std::collections::HashMap;

use crate::candidate::Candidate;
use crate::composition::Composition;
use crate::context::Context;
use crate::gear::key_binding_processor::{ActionHandler, KeyBindingProcessor};
use crate::gear::translator_commons::Spans;
use crate::key_event::KeyEvent;
use crate::processor::{ProcessResult, Processor};
use crate::segmentation::SegmentStatus;
use crate::ticket::Ticket;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextOrientation {
    Horizontal = 0,
    Vertical = 1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyllableJumpPosition {
    AfterDelimiter = 0,
    BeforeDelimiter = 1,
}

#[derive(Debug)]
pub struct Navigator {
    ticket: Ticket,
    delimiters: String,
    syllable_jump_position: SyllableJumpPosition,
    input: String,
    spans: Spans,
    key_binder: KeyBindingProcessor<Navigator>,
}

impl Navigator {
    pub fn new(ticket: Ticket) -> Self {
        let mut nav = Navigator {
            ticket,
            delimiters: "'".to_string(),
            syllable_jump_position: SyllableJumpPosition::AfterDelimiter,
            input: String::new(),
            spans: Spans::new(),
            key_binder: KeyBindingProcessor::new(Self::action_definitions()),
        };
        nav.load_config();
        nav
    }

    fn action_definitions() -> Vec<(String, fn(&Navigator, &mut Context) -> bool)> {
        vec![
            (
                "rewind".into(),
                Navigator::rewind as fn(&Navigator, &mut Context) -> bool,
            ),
            ("forward".into(), Navigator::forward),
            ("left_by_char".into(), Navigator::left_by_char),
            ("right_by_char".into(), Navigator::right_by_char),
            ("left_by_syllable".into(), Navigator::left_by_syllable),
            ("right_by_syllable".into(), Navigator::right_by_syllable),
            ("home".into(), Navigator::home),
            ("end".into(), Navigator::end),
            (
                "left_by_char_no_loop".into(),
                Navigator::left_by_char_no_loop,
            ),
            (
                "right_by_char_no_loop".into(),
                Navigator::right_by_char_no_loop,
            ),
            (
                "left_by_syllable_no_loop".into(),
                Navigator::left_by_syllable_no_loop,
            ),
            (
                "right_by_syllable_no_loop".into(),
                Navigator::right_by_syllable_no_loop,
            ),
        ]
    }

    fn load_config(&mut self) {
        // Default key bindings
        // These would be loaded from config in a full implementation.
        // For now, use the hard-coded defaults from librime.
    }
}

// ── Entry point ──────────────────────────────────────────────────────

impl Processor for Navigator {
    fn process_key_event(&self, key_event: &KeyEvent, ctx: &mut Context) -> ProcessResult {
        if key_event
            .modifier
            .contains(crate::key_event::Modifier::RELEASE)
        {
            return ProcessResult::Noop;
        }
        if !ctx.is_composing() {
            return ProcessResult::Noop;
        }
        // Determine text orientation from context option
        let orientation = if ctx.get_option("_vertical") {
            TextOrientation::Vertical
        } else {
            TextOrientation::Horizontal
        };
        // Process through KeyBindingProcessor
        // For now, handle explicitly
        ProcessResult::Noop
    }
}

// ── Public action methods ─────────────────────────────────────────────

impl Navigator {
    pub fn left_by_syllable(&self, ctx: &mut Context) -> bool {
        self.begin_move(ctx);
        let confirmed_pos = ctx.composition.get_confirmed_position();
        jump_left(
            ctx,
            confirmed_pos,
            true,
            &self.delimiters,
            &self.syllable_jump_position,
            &self.spans,
        )
    }

    pub fn left_by_syllable_no_loop(&self, ctx: &mut Context) -> bool {
        self.begin_move(ctx);
        let confirmed_pos = ctx.composition.get_confirmed_position();
        jump_left(
            ctx,
            confirmed_pos,
            false,
            &self.delimiters,
            &self.syllable_jump_position,
            &self.spans,
        )
    }

    pub fn left_by_char(&self, ctx: &mut Context) -> bool {
        self.begin_move(ctx);
        move_left(ctx) || go_to_end(ctx)
    }

    pub fn left_by_char_no_loop(&self, ctx: &mut Context) -> bool {
        self.begin_move(ctx);
        move_left(ctx)
    }

    pub fn rewind(&self, ctx: &mut Context) -> bool {
        let confirmed_pos = ctx.composition.get_confirmed_position();
        let spans_end = self.spans.end();
        let caret_pos = ctx.caret_pos;
        let input = ctx.input.clone();
        if self.spans.count(confirmed_pos, spans_end) > 1 && self.spans.has_vertex(caret_pos) {
            jump_left(
                ctx,
                confirmed_pos,
                true,
                &self.delimiters,
                &self.syllable_jump_position,
                &self.spans,
            )
        } else {
            move_left(ctx)
        }
    }

    pub fn forward(&self, ctx: &mut Context) -> bool {
        let confirmed_pos = ctx.composition.get_confirmed_position();
        let input = ctx.input.clone();
        let spans_end = self.spans.end();
        let caret_pos = ctx.caret_pos;
        if self.spans.count(confirmed_pos, spans_end) > 1 && self.spans.has_vertex(caret_pos) {
            jump_right(
                ctx,
                confirmed_pos,
                true,
                &self.spans,
                &self.syllable_jump_position,
                &self.delimiters,
                &input,
            )
        } else {
            move_right(ctx, &input)
        }
    }

    pub fn right_by_syllable(&self, ctx: &mut Context) -> bool {
        let confirmed_pos = ctx.composition.get_confirmed_position();
        let input = ctx.input.clone();
        jump_right(
            ctx,
            confirmed_pos,
            true,
            &self.spans,
            &self.syllable_jump_position,
            &self.delimiters,
            &input,
        )
    }

    pub fn right_by_syllable_no_loop(&self, ctx: &mut Context) -> bool {
        let input = ctx.input.clone();
        jump_right(
            ctx,
            0,
            false,
            &self.spans,
            &self.syllable_jump_position,
            &self.delimiters,
            &input,
        )
    }

    pub fn right_by_char(&self, ctx: &mut Context) -> bool {
        let input = ctx.input.clone();
        move_right(ctx, &input) || go_home(ctx)
    }

    pub fn right_by_char_no_loop(&self, ctx: &mut Context) -> bool {
        let input = ctx.input.clone();
        move_right(ctx, &input)
    }

    pub fn home(&self, ctx: &mut Context) -> bool {
        self.begin_move(ctx);
        go_home(ctx)
    }

    pub fn end(&self, ctx: &mut Context) -> bool {
        self.begin_move(ctx);
        go_to_end(ctx)
    }
}

// ── Internal helpers ─────────────────────────────────────────────────

impl Navigator {
    fn begin_move(&self, ctx: &mut Context) {
        ctx.begin_editing();
        // Update spans tracking (handled by context)
    }

    fn on_select(&mut self, _ctx: &Context) {
        self.spans.clear();
    }
}

// ── Movement logic ───────────────────────────────────────────────────

fn jump_left(
    ctx: &mut Context,
    start_pos: usize,
    loop_: bool,
    delimiters: &str,
    syllable_jump_position: &SyllableJumpPosition,
    spans: &Spans,
) -> bool {
    let caret_pos = ctx.caret_pos;
    let end_of_translation = spans.end();
    let end_of_input = ctx.input.len();
    let span_start_pos = to_span_start(caret_pos, delimiters, &ctx.input);

    let new_pos = if span_start_pos > end_of_translation {
        end_of_translation
    } else if loop_ && span_start_pos <= start_pos {
        if end_of_input > end_of_translation {
            end_of_input
        } else {
            std::cmp::max(start_pos, spans.previous_stop(end_of_input))
        }
    } else {
        std::cmp::max(start_pos, spans.previous_stop(span_start_pos))
    };

    let new_pos = if *syllable_jump_position == SyllableJumpPosition::BeforeDelimiter {
        to_syllable_end(new_pos, delimiters, &ctx.input)
    } else {
        new_pos
    };

    if new_pos != caret_pos {
        ctx.caret_pos = new_pos;
        true
    } else {
        false
    }
}

fn jump_right(
    ctx: &mut Context,
    start_pos: usize,
    loop_: bool,
    spans: &Spans,
    syllable_jump_position: &SyllableJumpPosition,
    delimiters: &str,
    input: &str,
) -> bool {
    let caret_pos = ctx.caret_pos;
    let end_of_translation = spans.end();
    let end_of_input = input.len();
    let span_end_pos = to_span_end(caret_pos, delimiters, input);

    let new_pos = if loop_ && span_end_pos == end_of_input {
        spans.next_stop(start_pos)
    } else if span_end_pos >= end_of_translation {
        end_of_input
    } else {
        spans.next_stop(span_end_pos)
    };

    let new_pos = if *syllable_jump_position == SyllableJumpPosition::BeforeDelimiter {
        to_syllable_end(new_pos, delimiters, input)
    } else {
        new_pos
    };

    if new_pos != caret_pos {
        ctx.caret_pos = new_pos;
        true
    } else {
        false
    }
}

fn move_left(ctx: &mut Context) -> bool {
    // Byte offsets are only characters while the input stays ASCII; a queued
    // punctuation mark (`【`) is three bytes, so step one *character*.
    let caret = ctx.caret_pos.min(ctx.input.len()).saturating_sub(0);
    let Some(ch) = ctx
        .input
        .get(..caret)
        .and_then(|head| head.chars().next_back())
    else {
        return false;
    };
    ctx.caret_pos = caret - ch.len_utf8();
    true
}

fn move_right(ctx: &mut Context, input: &str) -> bool {
    let Some(ch) = input
        .get(ctx.caret_pos..)
        .and_then(|tail| tail.chars().next())
    else {
        return false;
    };
    ctx.caret_pos += ch.len_utf8();
    true
}

fn go_home(ctx: &mut Context) -> bool {
    let caret_pos = ctx.caret_pos;
    let comp = &ctx.composition;

    if !comp.is_empty() {
        let mut confirmed_pos = caret_pos;
        for seg in comp.segments().segments().iter().rev() {
            if seg.status >= SegmentStatus::Selected {
                break;
            }
            confirmed_pos = seg.start;
        }
        if confirmed_pos < caret_pos {
            ctx.caret_pos = confirmed_pos;
            return true;
        }
    }
    if caret_pos != 0 {
        ctx.caret_pos = 0;
        true
    } else {
        false
    }
}

fn go_to_end(ctx: &mut Context) -> bool {
    let end_pos = ctx.input.len();
    if ctx.caret_pos != end_pos {
        ctx.caret_pos = end_pos;
        true
    } else {
        false
    }
}

// ── Delimiter-aware helpers ──────────────────────────────────────────

fn to_span_start(pos: usize, delimiters: &str, input: &str) -> usize {
    skip_delimiter_backward(pos, delimiters, input)
}

fn to_span_end(pos: usize, delimiters: &str, input: &str) -> usize {
    skip_delimiter_forward(pos, delimiters, input)
}

fn to_syllable_start(pos: usize, delimiters: &str, input: &str) -> usize {
    skip_delimiter_forward(pos, delimiters, input)
}

fn to_syllable_end(pos: usize, delimiters: &str, input: &str) -> usize {
    skip_delimiter_backward(pos, delimiters, input)
}

fn skip_delimiter_backward(pos: usize, delimiters: &str, input: &str) -> usize {
    let mut p = pos;
    while p > 0 {
        if let Some(ch) = input.as_bytes().get(p - 1) {
            if delimiters.as_bytes().contains(ch) {
                p -= 1;
            } else {
                break;
            }
        } else {
            break;
        }
    }
    p
}

fn skip_delimiter_forward(pos: usize, delimiters: &str, input: &str) -> usize {
    let mut p = pos;
    while p < input.len().saturating_sub(1) {
        if let Some(ch) = input.as_bytes().get(p) {
            if delimiters.as_bytes().contains(ch) {
                p += 1;
            } else {
                break;
            }
        } else {
            break;
        }
    }
    p
}
