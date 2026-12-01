//! ExpressEditor: commit-on-select editor processor.
//!
//! Mirrors librime's `ExpressEditor` in `rime/gear/editor.cc`
//! Commits immediately on candidate selection (auto_commit=true).

use crate::context::Context;
use crate::gear::key_binding_processor::{FallbackOptions, KeyBindingProcessor};
use crate::key_event::KeyEvent;
use crate::processor::{ProcessResult, Processor};
use crate::ticket::Ticket;

const CHAR_HANDLER_DIRECT_COMMIT: usize = 0;
const CHAR_HANDLER_ADD_TO_INPUT: usize = 1;

#[derive(Debug)]
pub struct ExpressEditor {
    ticket: Ticket,
    key_binder: KeyBindingProcessor<ExpressEditor>,
}

impl ExpressEditor {
    fn action_definitions() -> Vec<(String, fn(&ExpressEditor, &mut Context) -> bool)> {
        vec![
            ("confirm".into(), ExpressEditor::confirm),
            ("toggle_selection".into(), ExpressEditor::toggle_selection),
            ("commit_comment".into(), ExpressEditor::commit_comment),
            ("commit_raw_input".into(), ExpressEditor::commit_raw_input),
            (
                "commit_script_text".into(),
                ExpressEditor::commit_script_text,
            ),
            (
                "commit_composition".into(),
                ExpressEditor::commit_composition,
            ),
            ("revert".into(), ExpressEditor::revert_last_edit),
            ("back".into(), ExpressEditor::back_to_previous_input),
            (
                "back_syllable".into(),
                ExpressEditor::back_to_previous_syllable,
            ),
            ("delete_candidate".into(), ExpressEditor::delete_candidate),
            ("delete".into(), ExpressEditor::delete_char),
            ("cancel".into(), ExpressEditor::cancel_composition),
        ]
    }

    pub fn new(ticket: Ticket) -> Self {
        let mut editor = ExpressEditor {
            ticket,
            key_binder: KeyBindingProcessor::new(Self::action_definitions()),
        };
        // ExpressEditor defaults from librime:
        // Space → Confirm
        // BackSpace → RevertLastEdit
        // Delete → DeleteChar
        // Ctrl+Delete → DeleteCandidate
        // Escape → CancelComposition
        // Return → CommitRawInput
        // Ctrl+Return → CommitScriptText
        // Ctrl+Shift+Return → CommitComment
        editor.load_config();
        editor
    }

    fn load_config(&mut self) {
        // Default key bindings for ExpressEditor
        // Space → confirm
        self.key_binder.bind(
            KeyEvent::new(0x0020, crate::key_event::Modifier::empty()),
            "confirm",
            0,
        );
        // BackSpace → revert
        self.key_binder.bind(
            KeyEvent::new(0xFF08, crate::key_event::Modifier::empty()),
            "revert",
            0,
        );
        // Ctrl+BackSpace → back_syllable
        self.key_binder.bind(
            KeyEvent::new(0xFF08, crate::key_event::Modifier::CONTROL),
            "back_syllable",
            0,
        );
        // Return → commit_raw_input
        self.key_binder.bind(
            KeyEvent::new(0xFF0D, crate::key_event::Modifier::empty()),
            "commit_raw_input",
            0,
        );
        // Ctrl+Return → commit_script_text
        self.key_binder.bind(
            KeyEvent::new(0xFF0D, crate::key_event::Modifier::CONTROL),
            "commit_script_text",
            0,
        );
        // Ctrl+Shift+Return → commit_comment
        self.key_binder.bind(
            KeyEvent::new(
                0xFF0D,
                crate::key_event::Modifier::CONTROL | crate::key_event::Modifier::SHIFT,
            ),
            "commit_comment",
            0,
        );
        // Delete → delete_char
        self.key_binder.bind(
            KeyEvent::new(0xFFFF, crate::key_event::Modifier::empty()),
            "delete",
            0,
        );
        // Ctrl+Delete → delete_candidate
        self.key_binder.bind(
            KeyEvent::new(0xFFFF, crate::key_event::Modifier::CONTROL),
            "delete_candidate",
            0,
        );
        // Escape → cancel
        self.key_binder.bind(
            KeyEvent::new(0xFF1B, crate::key_event::Modifier::empty()),
            "cancel",
            0,
        );
    }

    // ── Action methods ─────────────────────────────────────────────

    fn confirm(&self, ctx: &mut Context) -> bool {
        // Honour the currently highlighted candidate (Up/Down), falling back
        // to the first candidate. Do not commit here: the engine decides
        // whether the candidate covers the whole input or only a prefix
        // (`40` in `40ge`), exactly like a digit selection.
        let index = ctx
            .composition
            .segments()
            .segments()
            .iter()
            .find(|segment| segment.status != crate::segmentation::SegmentStatus::Confirmed)
            .map(|segment| segment.selected_index)
            .unwrap_or(0);
        if ctx.select(index) {
            return true;
        }
        ctx.confirm_current_selection() || {
            ctx.commit();
            true
        }
    }

    fn toggle_selection(&self, ctx: &mut Context) -> bool {
        ctx.reopen_previous_segment() || {
            ctx.confirm_current_selection();
            true
        }
    }

    fn commit_comment(&self, ctx: &mut Context) -> bool {
        if let Some(cand) = ctx.get_selected_candidate() {
            if !cand.comment.is_empty() {
                ctx.input = cand.comment.clone();
                ctx.commit();
                ctx.clear_input();
                return true;
            }
        }
        true
    }

    fn commit_script_text(&self, ctx: &mut Context) -> bool {
        let text = ctx.get_script_text();
        ctx.input = text;
        ctx.commit();
        ctx.clear_input();
        true
    }

    fn commit_raw_input(&self, ctx: &mut Context) -> bool {
        // In a literal/raw segment Return chooses the highlighted candidate
        // rather than discarding the segment: there is no pinyin to commit,
        // and `40ge` must be able to confirm `40` and continue with `ge`.
        let raw_index = ctx
            .composition
            .segments()
            .segments()
            .iter()
            .find(|segment| segment.status != crate::segmentation::SegmentStatus::Confirmed)
            .filter(|segment| segment.has_tag("raw") && segment.menu.is_some())
            .map(|segment| segment.selected_index);
        if let Some(index) = raw_index {
            if ctx.select(index) {
                return true;
            }
        }
        ctx.clear_previous_segment();
        ctx.commit();
        true
    }

    fn commit_composition(&self, ctx: &mut Context) -> bool {
        if !ctx.confirm_current_selection() || !ctx.has_menu() {
            ctx.commit();
        }
        true
    }

    fn revert_last_edit(&self, ctx: &mut Context) -> bool {
        ctx.reopen_previous_segment() || (ctx.pop_input(1) && ctx.reopen_previous_segment())
    }

    fn back_to_previous_input(&self, ctx: &mut Context) -> bool {
        ctx.reopen_previous_segment() || ctx.reopen_previous_segment() || ctx.pop_input(1)
    }

    fn back_to_previous_syllable(&self, ctx: &mut Context) -> bool {
        ctx.reopen_previous_segment() || (ctx.pop_input(1) && ctx.reopen_previous_segment())
    }

    fn delete_candidate(&self, ctx: &mut Context) -> bool {
        ctx.delete_candidate(0)
    }

    fn delete_char(&self, ctx: &mut Context) -> bool {
        ctx.delete_input(1)
    }

    fn cancel_composition(&self, ctx: &mut Context) -> bool {
        // Escape cancels the whole current composition.
        ctx.clear_input();
        ctx.composition.clear();
        true
    }
}

impl Processor for ExpressEditor {
    fn process_key_event(&self, key_event: &KeyEvent, ctx: &mut Context) -> ProcessResult {
        if key_event
            .modifier
            .contains(crate::key_event::Modifier::RELEASE)
        {
            return ProcessResult::Rejected;
        }

        let ch = key_event.keycode;

        if ctx.is_composing() {
            let result =
                self.key_binder
                    .process_key_event(self, key_event, ctx, 0, FallbackOptions::ALL);
            if result != ProcessResult::Noop {
                return result;
            }
        }

        // Inside a literal/raw segment an unhandled printable character is
        // still part of that literal text (`40ge` + `1` must become `40ge1`,
        // not commit `40ge`).
        let raw_segment = ctx
            .composition
            .segments()
            .segments()
            .iter()
            .find(|segment| segment.status != crate::segmentation::SegmentStatus::Confirmed)
            .map_or(false, |segment| segment.has_tag("raw"));
        if raw_segment
            && !key_event.ctrl()
            && !key_event.alt()
            && !key_event.super_()
            && ch > 0x20
            && ch < 0x7f
        {
            if let Some(c) = char::from_u32(ch) {
                ctx.push_input(c);
                ctx.begin_editing();
            }
            return ProcessResult::Accepted;
        }

        // Char handler (ExpressEditor uses DirectCommit by default).
        //
        // Mojia never commits here: a printable key is either part of the
        // input code, queued punctuation or literal text, and the engine
        // decides that after the processors. rime's direct commit is what
        // turned `ni` + `,` into `ni` (a half-typed code the user never asked
        // for) and `nihao` + `A` into `nihao` while dropping the `A`.
        ProcessResult::Noop
    }
}
