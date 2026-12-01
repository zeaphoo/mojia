//! Selector: candidate/page selection processor.
//!
//! Mirrors librime's `rime/gear/selector.h` and `rime/gear/selector.cc`
//! Handles Previous/Next candidate, Previous/Next page, Home/End,
//! number key selection. Supports Horizontal/Vertical, Stacked/Linear layouts.

use crate::composition::Composition;
use crate::context::Context;
use crate::gear::key_binding_processor::{FallbackOptions, KeyBindingProcessor};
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
pub enum CandidateListLayout {
    Stacked = 0,
    Linear = 1,
}

const HORIZONTAL: usize = 0;
const VERTICAL: usize = 1;

#[derive(Debug)]
pub struct Selector {
    ticket: Ticket,
    key_binder: KeyBindingProcessor<Selector>,
    page_size: usize,
    select_keys: String,
    page_down_cycle: bool,
}

impl Selector {
    fn action_definitions() -> Vec<(String, fn(&Selector, &mut Context) -> bool)> {
        vec![
            (
                "previous_candidate".into(),
                Selector::previous_candidate as fn(&Selector, &mut Context) -> bool,
            ),
            ("next_candidate".into(), Selector::next_candidate),
            ("previous_page".into(), Selector::previous_page),
            ("next_page".into(), Selector::next_page),
            ("home".into(), Selector::home),
            ("end".into(), Selector::end),
        ]
    }

    pub fn new(ticket: Ticket) -> Self {
        let mut sel = Selector {
            ticket,
            key_binder: KeyBindingProcessor::new(Self::action_definitions()),
            page_size: 5,
            select_keys: "1234567890".to_string(),
            page_down_cycle: false,
        };
        // Set up default keymaps for all 4 quadrants:
        // Horizontal|Stacked, Horizontal|Linear, Vertical|Stacked, Vertical|Linear
        sel.key_binder.ensure_keymap(0); // Horizontal | Stacked
        sel.key_binder.ensure_keymap(1); // Horizontal | Linear
        sel.key_binder.ensure_keymap(2); // Vertical | Stacked
        sel.key_binder.ensure_keymap(3); // Vertical | Linear
        sel.load_config();
        sel
    }

    pub fn with_config(
        ticket: Ticket,
        page_size: usize,
        select_keys: &str,
        page_down_cycle: bool,
    ) -> Self {
        let mut sel = Self::new(ticket);
        sel.page_size = page_size.max(1);
        sel.select_keys = select_keys.to_string();
        sel.page_down_cycle = page_down_cycle;
        sel
    }

    fn load_config(&mut self) {
        use crate::key_event::Modifier;

        // Default selector bindings (rime-ice / librime defaults):
        // Up/Down = previous/next candidate, PageUp/PageDown = previous/next page.
        let bindings = [
            (0xFF52, "previous_candidate"), // Up
            (0xFF54, "next_candidate"),     // Down
            (0xFF55, "previous_page"),      // Prior / Page_Up
            (0xFF56, "next_page"),          // Next / Page_Down
        ];
        for keymap in 0..4 {
            for (keycode, action) in bindings {
                self.key_binder
                    .bind(KeyEvent::new(keycode, Modifier::empty()), action, keymap);
            }
        }
    }

    fn page_size(&self) -> usize {
        self.page_size
    }

    fn page_down_cycle(&self) -> bool {
        self.page_down_cycle
    }

    fn select_keys(&self) -> String {
        self.select_keys.clone()
    }

    fn previous_page(&self, ctx: &mut Context) -> bool {
        if ctx.composition.is_empty() {
            return false;
        }
        let page_size = self.page_size();
        let seg = current_segment(ctx).unwrap();
        let selected_index = seg.selected_index;
        let index = if selected_index < page_size {
            0
        } else {
            selected_index - page_size
        };
        ctx.highlight(index);
        // Add "paging" tag
        true
    }

    fn next_page(&self, ctx: &mut Context) -> bool {
        if ctx.composition.is_empty() {
            return false;
        }
        let seg = current_segment(ctx).unwrap();
        if seg.menu.is_none() {
            return false;
        }
        let page_size = self.page_size();
        let index = seg.selected_index + page_size;
        let page_start = (index / page_size) * page_size;
        let candidate_count = seg
            .menu
            .as_ref()
            .unwrap()
            .write()
            .prepare(page_start + page_size);

        let index = if candidate_count <= page_start {
            if self.page_down_cycle() {
                0 // cycle back to page 1
            } else {
                return true; // no-op, consume key
            }
        } else if index >= candidate_count {
            candidate_count - 1
        } else {
            index
        };

        ctx.highlight(index);
        true
    }

    fn previous_candidate(&self, ctx: &mut Context) -> bool {
        let is_linear = ctx.get_option("_linear") || ctx.get_option("_horizontal");
        let at_end = ctx.caret_pos >= ctx.input.len();

        if is_linear && !at_end {
            // Let navigator handle the arrow key
            return false;
        }

        if ctx.composition.is_empty() {
            return false;
        }
        let seg = current_segment(ctx).unwrap();
        let index = seg.selected_index;
        if index <= 0 {
            // In case of linear layout, fall back to navigator
            return !is_linear;
        }
        ctx.highlight(index - 1);
        true
    }

    fn next_candidate(&self, ctx: &mut Context) -> bool {
        let is_linear = ctx.get_option("_linear") || ctx.get_option("_horizontal");
        let at_end = ctx.caret_pos >= ctx.input.len();

        if is_linear && !at_end {
            return false;
        }

        if ctx.composition.is_empty() {
            return false;
        }
        let seg = current_segment(ctx).unwrap();
        if seg.menu.is_none() {
            return false;
        }
        let index = seg.selected_index + 1;
        let candidate_count = seg.menu.as_ref().unwrap().write().prepare(index + 1);
        if candidate_count <= index {
            return true; // consume event
        }
        ctx.highlight(index);
        true
    }

    fn home(&self, ctx: &mut Context) -> bool {
        if ctx.composition.is_empty() {
            return false;
        }
        let seg = current_segment(ctx).unwrap();
        if seg.selected_index > 0 {
            ctx.highlight(0);
            return true;
        }
        false // let navigator handle
    }

    fn end(&self, ctx: &mut Context) -> bool {
        if ctx.caret_pos < ctx.input.len() {
            return false; // let navigator handle
        }
        self.home(ctx)
    }

    fn select_candidate_at(&self, ctx: &mut Context, index: usize) -> bool {
        if ctx.composition.is_empty() {
            return false;
        }
        let page_size = self.page_size();
        if index >= page_size {
            return false;
        }
        let seg = current_segment(ctx).unwrap();
        let selected_index = seg.selected_index;
        let page_start = (selected_index / page_size) * page_size;
        ctx.select(page_start + index)
    }

    fn is_vertical_text(ctx: &Context) -> bool {
        ctx.get_option("_vertical")
    }

    fn is_linear_layout(ctx: &Context) -> bool {
        ctx.get_option("_linear") || ctx.get_option("_horizontal")
    }
}

/// The segment whose menu the panel is showing: the first one still being
/// composed. Confirmed segments stay in the composition for the preedit only.
fn current_segment(ctx: &Context) -> Option<&crate::segmentation::Segment> {
    ctx.composition
        .segments()
        .segments()
        .iter()
        .find(|segment| segment.status != SegmentStatus::Confirmed)
}

impl Processor for Selector {
    fn process_key_event(&self, key_event: &KeyEvent, ctx: &mut Context) -> ProcessResult {
        if key_event
            .modifier
            .contains(crate::key_event::Modifier::RELEASE)
            || key_event.alt()
            || key_event.super_()
        {
            return ProcessResult::Noop;
        }

        if ctx.composition.is_empty() {
            return ProcessResult::Noop;
        }
        let current_seg = match current_segment(ctx) {
            Some(s) => s,
            None => return ProcessResult::Noop,
        };

        if current_seg.menu.is_none() {
            return ProcessResult::Noop;
        }
        // A literal/raw segment keeps every digit as text, but still needs
        // normal navigation (Up/Down/PageUp/PageDown) for its candidates.
        let is_raw = current_seg.tags.contains("raw");
        // Pure-number literal segments keep digits as text (`400`). Mixed
        // literal segments (`40ge`) use the normal digit selection so `1`
        // behaves exactly like choosing the first candidate with Space.
        let raw_numeric = is_raw && current_seg.is_pure_digit_text(&ctx.input);

        // Candidate navigation and paging. librime's Selector binds these in
        // its constructor, which is why the panel's PageUp/PageDown (Prior and
        // Next key values) work there without any `key_binder` configuration.
        let consumed = match key_event.keycode {
            crate::key_event::keys::PRIOR => self.previous_page(ctx),
            crate::key_event::keys::NEXT => self.next_page(ctx),
            crate::key_event::keys::UP => self.previous_candidate(ctx),
            crate::key_event::keys::DOWN => self.next_candidate(ctx),
            // rime-ice's default paging keys (`key_binder`, `when: has_menu`).
            // The punctuator leaves them alone while the menu is open.
            0x2d /* - */ => self.previous_page(ctx),
            0x3d /* = */ => self.next_page(ctx),
            _ => false,
        };
        if consumed {
            return ProcessResult::Accepted;
        }

        // Try key binding processor first
        let orientation = if Self::is_vertical_text(ctx) {
            VERTICAL
        } else {
            HORIZONTAL
        };
        let layout = if Self::is_linear_layout(ctx) { 1 } else { 0 };
        let keymap_sel = orientation * 2 + layout;

        let result = self.key_binder.process_key_event(
            self,
            key_event,
            ctx,
            keymap_sel,
            FallbackOptions::NONE,
        );
        if result != ProcessResult::Noop {
            return result;
        }

        // Pure-number literal segments opt out: their digits are the text
        // being typed. Mixed literal segments and translated segments use the
        // normal number-key selection.
        if raw_numeric {
            return ProcessResult::Noop;
        }
        let ch = key_event.keycode;
        let select_keys = self.select_keys();
        let index: Option<usize> =
            if !select_keys.is_empty() && !key_event.ctrl() && ch >= 0x20 && ch < 0x7f {
                select_keys.find(char::from_u32(ch).unwrap_or(' '))
            } else if ch >= 0x0030 && ch <= 0x0039 {
                // XK_0 .. XK_9
                Some(((ch as usize - 0x0030) + 9) % 10)
            } else if ch >= 0xFFB0 && ch <= 0xFFB9 {
                // XK_KP_0 .. XK_KP_9
                Some(((ch as usize - 0xFFB0) + 9) % 10)
            } else {
                None
            };

        if let Some(i) = index {
            if self.select_candidate_at(ctx, i) {
                return ProcessResult::Accepted;
            }
            // A digit past the last candidate is the user's own input, not a
            // failed selection: keep it as literal text (Mojia mixes Chinese
            // with literal text) instead of swallowing the key.
            if let Some(c) = char::from_u32(ch) {
                ctx.push_input(c);
                ctx.begin_editing();
            }
            return ProcessResult::Accepted;
        }

        ProcessResult::Noop
    }
}
