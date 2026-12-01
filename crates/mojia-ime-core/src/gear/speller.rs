//! Speller: primary input processor for pinyin/zhuyin typing.
//!
//! Mirrors librime's `rime/gear/speller.h` and `rime/gear/speller.cc`
//! Accepts alphabet characters, handles auto-select, auto-clear, regex patterns.

use crate::candidate::Candidate;
use crate::context::Context;
use crate::key_event::KeyEvent;
use crate::processor::{ProcessResult, Processor};
use crate::ticket::Ticket;

const DEFAULT_ALPHABET: &str = "zyxwvutsrqponmlkjihgfedcba";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AutoClearMethod {
    None,
    Auto,
    Manual,
    MaxLength,
}

#[derive(Debug)]
pub struct Speller {
    ticket: Ticket,
    alphabet: String,
    delimiters: String,
    initials: String,
    finals: String,
    max_code_length: i32,
    auto_select: bool,
    use_space: bool,
    auto_select_pattern: String,
    auto_clear: AutoClearMethod,
}

impl Speller {
    pub fn new(ticket: Ticket) -> Self {
        let mut speller = Speller {
            ticket,
            alphabet: DEFAULT_ALPHABET.to_string(),
            delimiters: "'".to_string(),
            initials: String::new(),
            finals: String::new(),
            max_code_length: 0,
            auto_select: false,
            use_space: false,
            auto_select_pattern: String::new(),
            auto_clear: AutoClearMethod::None,
        };
        speller.load_config();
        speller
    }

    /// Create a speller from Mojia's own configuration.
    pub fn with_config(ticket: Ticket, alphabet: &str, initials: &str, delimiter: &str) -> Self {
        let mut speller = Speller::new(ticket);
        if !alphabet.is_empty() {
            speller.alphabet = alphabet.to_string();
        }
        if !initials.is_empty() {
            speller.initials = initials.to_string();
        } else {
            speller.initials = speller.alphabet.clone();
        }
        if !delimiter.is_empty() {
            speller.delimiters = delimiter.to_string();
        }
        speller
    }

    fn load_config(&mut self) {
        // In librime, loads from config file. Defaults are set above.
        if self.initials.is_empty() {
            self.initials = self.alphabet.clone();
        }
    }

    fn is_input_char(&self, ch: u32) -> Option<char> {
        let c = char::from_u32(ch)?;
        if self.alphabet.contains(c) || self.delimiters.contains(c) {
            Some(c)
        } else {
            None
        }
    }

    fn expecting_an_initial(&self, ctx: &Context) -> bool {
        let caret_pos = ctx.caret_pos;
        // The text being edited starts after the last confirmed segment.
        // `Segmentation::get_current_start_position()` cannot be used here:
        // it is the position the next segmentor pass starts from (the *end*
        // of the last segment), which after composing `ni` equals the caret
        // and would make the speller reject `'` as if it began a syllable.
        if caret_pos == 0 || caret_pos == ctx.composition.get_confirmed_position() {
            return true;
        }
        let input = &ctx.input;
        if caret_pos > 0 && caret_pos <= input.len() {
            if let Some(prev_ch) = input[..caret_pos].chars().next_back() {
                return self.finals.contains(prev_ch) || !self.alphabet.contains(prev_ch);
            }
        }
        true
    }

    fn reached_max_code_length(&self, cand: &Candidate, max_code_len: i32) -> bool {
        (cand.end - cand.start) as i32 >= max_code_len
    }

    fn is_table_entry(cand: &Candidate) -> bool {
        cand.r#type == "table" || cand.r#type == "user_table"
    }

    fn is_auto_selectable(&self, cand: &Candidate, input: &str) -> bool {
        cand.end == input.len()
            && (Self::is_table_entry(cand) || !cand.r#type.is_empty())
            && input[cand.start..]
                .find(|c| self.delimiters.contains(c))
                .is_none()
    }

    // ── Auto-select methods ───────────────────────────────────────

    fn auto_select_at_max_code_length(&self, ctx: &mut Context) -> bool {
        if self.max_code_length <= 0 || !ctx.has_menu() {
            return false;
        }
        if let Some(cand) = ctx.get_selected_candidate() {
            if self.reached_max_code_length(&cand, self.max_code_length)
                && self.is_auto_selectable(&cand, &ctx.input)
            {
                ctx.confirm_current_selection();
                return true;
            }
        }
        false
    }

    fn auto_select_unique_candidate(&self, ctx: &mut Context) -> bool {
        if !self.auto_select || !ctx.has_menu() {
            return false;
        }

        // Check if there's only one candidate
        let seg = match ctx.composition.segments().segments().last() {
            Some(s) => s,
            None => return false,
        };
        let menu = match &seg.menu {
            Some(m) => m,
            None => return false,
        };

        let unique_candidate = menu.write().prepare(2) == 1;
        if !unique_candidate {
            return false;
        }

        let cand = match seg.get_selected_candidate() {
            Some(c) => c,
            None => return false,
        };

        let matches_pattern = if self.auto_select_pattern.is_empty() {
            self.max_code_length == 0 || self.reached_max_code_length(&cand, self.max_code_length)
        } else {
            let code = &ctx.input[cand.start..cand.end];
            regex::Regex::new(&self.auto_select_pattern)
                .map(|re| re.is_match(code))
                .unwrap_or(false)
        };

        if matches_pattern && self.is_auto_selectable(&cand, &ctx.input) {
            ctx.confirm_current_selection();
            return true;
        }
        false
    }

    fn auto_select_previous_match(
        &self,
        ctx: &mut Context,
        previous_segment: &crate::segmentation::Segment,
    ) -> bool {
        if !self.auto_select || self.max_code_length > 0 || !self.auto_select_pattern.is_empty() {
            return false;
        }
        if ctx.has_menu() {
            return false;
        }
        if previous_segment.menu.is_none() {
            return false;
        }

        let start = previous_segment.start;
        let end = previous_segment.end;
        let input = ctx.input.clone();
        let converted = &input[..end];

        if let Some(cand) = previous_segment.get_selected_candidate() {
            if self.is_auto_selectable(&cand, converted) {
                // reuse previous match
                ctx.composition.segments_mut().pop_back();
                ctx.composition
                    .segments_mut()
                    .push_back(previous_segment.clone());
                ctx.confirm_current_selection();
                if ctx.get_option("_auto_commit") {
                    ctx.input = converted.to_string();
                    ctx.commit();
                    let rest = input[end..].to_string();
                    ctx.input = rest;
                }
                return true;
            }
        }
        self.find_earlier_match(ctx, start, end)
    }

    fn find_earlier_match(&self, ctx: &mut Context, start: usize, end: usize) -> bool {
        if end <= start + 1 {
            return false;
        }
        let input = ctx.input.clone();
        let mut end = end;
        while end > start + 1 {
            end -= 1;
            let converted = &input[..end];
            ctx.input = converted.to_string();
            if !ctx.has_menu() {
                break;
            }
            let last_seg = match ctx.composition.segments().segments().last() {
                Some(s) => s,
                None => continue,
            };
            let cand = match last_seg.get_selected_candidate() {
                Some(c) => c,
                None => continue,
            };
            if self.is_auto_selectable(&cand, converted) {
                if ctx.get_option("_auto_commit") {
                    ctx.input = converted.to_string();
                    ctx.commit();
                    let rest = input[end..].to_string();
                    ctx.input = rest;
                } else {
                    ctx.confirm_current_selection();
                    ctx.input = input;
                }

                // Continue splitting if there's more
                if !ctx.has_menu() {
                    let next_start = ctx.composition.get_current_start_position();
                    let next_end = ctx.composition.get_current_end_position();
                    if next_start == end {
                        return self.find_earlier_match(ctx, next_start, next_end);
                    }
                }
                return true;
            }
        }
        ctx.input = input;
        false
    }

    fn auto_clear(&self, ctx: &mut Context) -> bool {
        let should_clear = match self.auto_clear {
            AutoClearMethod::None => false,
            AutoClearMethod::MaxLength if self.max_code_length > 0 => {
                ctx.input.len() >= self.max_code_length as usize
            }
            AutoClearMethod::MaxLength => false,
            _ => true,
        };

        if should_clear && !ctx.has_menu() && self.auto_clear > AutoClearMethod::None {
            ctx.clear_input();
            ctx.composition.clear();
            return true;
        }
        false
    }
}

impl Processor for Speller {
    fn process_key_event(&self, key_event: &KeyEvent, ctx: &mut Context) -> ProcessResult {
        if key_event
            .modifier
            .contains(crate::key_event::Modifier::RELEASE)
            || key_event.ctrl()
            || key_event.alt()
            || key_event.super_()
        {
            return ProcessResult::Noop;
        }

        let ch = key_event.keycode;
        if ch < 0x20 || ch >= 0x7f {
            return ProcessResult::Noop;
        }

        // Space handling
        if ch == 0x0020 && (!self.use_space || key_event.shift()) {
            return ProcessResult::Noop;
        }

        // Check if character is in alphabet or delimiters
        let Some(c) = self.is_input_char(ch) else {
            return ProcessResult::Noop;
        };

        let is_initial = self.initials.contains(c);

        // Not an initial, and expecting an initial
        if !is_initial && self.expecting_an_initial(ctx) {
            return ProcessResult::Noop;
        }

        // Auto-select at max code length when not auto_select
        if is_initial {
            self.auto_select_at_max_code_length(ctx);
        }

        // Auto-clear at max code when no candidate
        if self.auto_clear == AutoClearMethod::MaxLength
            || self.auto_clear == AutoClearMethod::Manual
        {
            self.auto_clear(ctx);
        }

        // Backup previous segment for auto-select
        let previous_segment = if self.auto_select && ctx.has_menu() {
            ctx.composition.segments().segments().last().cloned()
        } else {
            None
        };

        // Push character to input
        ctx.push_input(c);
        ctx.begin_editing();

        // Auto-select previous match
        if let Some(ref prev_seg) = previous_segment {
            if self.auto_select_previous_match(ctx, prev_seg) {
                // After auto-selecting, if only the current non-initial key is left,
                // let other processors handle it
                if !is_initial && ctx.composition.get_current_segment_length() == 1 {
                    ctx.pop_input(1);
                    return ProcessResult::Noop;
                }
            }
        }

        // Auto-select unique candidate
        if self.auto_select_unique_candidate(ctx) {
            // already selected
        } else if self.auto_clear == AutoClearMethod::Auto {
            self.auto_clear(ctx);
        }

        ProcessResult::Accepted
    }
}
