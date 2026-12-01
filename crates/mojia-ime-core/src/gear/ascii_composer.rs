//! AsciiComposer: toggles between Chinese and ASCII input mode.
//!
//! Mirrors librime's `rime/gear/ascii_composer.{h,cc}`. The switch key
//! (Shift/CapsLock/Eisu) is only recognised when it is pressed and released
//! within 500 ms without any other key in between. On toggle the current
//! composition is handled according to the configured switch style
//! (`inline_ascii`, `commit_code`, `commit_text`, `clear`, `noop`,
//! `set_ascii_mode`, `unset_ascii_mode`).

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::context::Context;
use crate::key_event::{KeyEvent, Modifier};
use crate::processor::{ProcessResult, Processor};
use crate::ticket::Ticket;

const TOGGLE_DURATION_LIMIT: Duration = Duration::from_millis(500);

const XK_SHIFT_L: u32 = 0xffe1;
const XK_SHIFT_R: u32 = 0xffe2;
const XK_CONTROL_L: u32 = 0xffe3;
const XK_CONTROL_R: u32 = 0xffe4;
const XK_CAPS_LOCK: u32 = 0xffe5;
const XK_ALT_L: u32 = 0xffe9;
const XK_ALT_R: u32 = 0xffea;
const XK_SUPER_L: u32 = 0xffeb;
const XK_SUPER_R: u32 = 0xffec;
const XK_EISU_TOGGLE: u32 = 0xff31;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsciiModeSwitchStyle {
    Noop,
    Inline,
    CommitText,
    CommitCode,
    Clear,
    Set,
    Unset,
}

pub type AsciiModeSwitchKeyBindings = HashMap<u32, AsciiModeSwitchStyle>;

#[derive(Debug, Default)]
struct ToggleState {
    shift: bool,
    ctrl: bool,
    alt: bool,
    super_: bool,
    expired: Option<Instant>,
    /// Inline ASCII mode entered from an active composition: revert to the
    /// previous mode once that composition is finished.
    temporary: bool,
    toggle_with_caps: bool,
}

impl ToggleState {
    fn reset_modifiers(&mut self) {
        self.shift = false;
        self.ctrl = false;
        self.alt = false;
        self.super_ = false;
    }
}

pub struct AsciiComposer {
    ticket: Ticket,
    bindings: AsciiModeSwitchKeyBindings,
    caps_lock_switch_style: AsciiModeSwitchStyle,
    good_old_caps_lock: bool,
    state: Mutex<ToggleState>,
}

impl std::fmt::Debug for AsciiComposer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AsciiComposer")
            .field("bindings", &self.bindings)
            .field("caps_lock_switch_style", &self.caps_lock_switch_style)
            .field("good_old_caps_lock", &self.good_old_caps_lock)
            .finish()
    }
}

impl AsciiComposer {
    pub fn new(ticket: Ticket) -> Self {
        let mut composer = AsciiComposer {
            ticket,
            bindings: HashMap::new(),
            caps_lock_switch_style: AsciiModeSwitchStyle::Noop,
            good_old_caps_lock: true,
            state: Mutex::new(ToggleState::default()),
        };
        composer.load_config();
        composer
    }

    /// Defaults follow rime-ice's `default.yaml`, except for the Shift tap:
    ///
    /// ```yaml
    /// ascii_composer:
    ///   good_old_caps_lock: true
    ///   switch_key:
    ///     Caps_Lock: clear
    ///     Shift_L: noop        # rime-ice: commit_code
    ///     Shift_R: noop
    ///     Control_L: noop
    ///     Control_R: noop
    /// ```
    ///
    /// rime-ice commits the raw code when Shift is tapped alone (`commit_code`),
    /// which is exactly the auto-fill Mojia avoids: nothing may reach the
    /// application unless the user picks a candidate. `noop` still switches
    /// the mode and keeps the composition editable (inline ASCII in ASCII mode).
    fn load_config(&mut self) {
        self.bindings
            .insert(XK_SHIFT_L, AsciiModeSwitchStyle::Noop);
        self.bindings.insert(XK_SHIFT_R, AsciiModeSwitchStyle::Noop);
        self.bindings
            .insert(XK_CONTROL_L, AsciiModeSwitchStyle::Noop);
        self.bindings
            .insert(XK_CONTROL_R, AsciiModeSwitchStyle::Noop);
        self.bindings
            .insert(XK_CAPS_LOCK, AsciiModeSwitchStyle::Clear);
        self.bindings
            .insert(XK_EISU_TOGGLE, AsciiModeSwitchStyle::Clear);

        self.caps_lock_switch_style = self
            .bindings
            .get(&XK_CAPS_LOCK)
            .copied()
            .unwrap_or(AsciiModeSwitchStyle::Noop);
        // These styles make no sense for CapsLock.
        if matches!(
            self.caps_lock_switch_style,
            AsciiModeSwitchStyle::Inline | AsciiModeSwitchStyle::Set | AsciiModeSwitchStyle::Unset
        ) {
            self.caps_lock_switch_style = AsciiModeSwitchStyle::Clear;
        }
    }

    fn toggle_ascii_mode_with_key(
        &self,
        key_code: u32,
        ctx: &mut Context,
        state: &mut ToggleState,
    ) -> bool {
        let Some(&style) = self.bindings.get(&key_code) else {
            return false;
        };
        let old_mode = ctx.get_option("ascii_mode");
        let new_mode = match style {
            AsciiModeSwitchStyle::Set => true,
            AsciiModeSwitchStyle::Unset => false,
            _ => !old_mode,
        };
        if old_mode == new_mode {
            return false;
        }
        self.switch_ascii_mode(new_mode, style, ctx, state);
        if key_code == XK_CAPS_LOCK {
            state.toggle_with_caps = true;
        }
        true
    }

    fn switch_ascii_mode(
        &self,
        ascii_mode: bool,
        style: AsciiModeSwitchStyle,
        ctx: &mut Context,
        state: &mut ToggleState,
    ) {
        if ctx.is_composing() {
            match style {
                AsciiModeSwitchStyle::Inline => {
                    // Keep the composition and turn it into inline ASCII;
                    // leave the mode once the composition is finished.
                    if ascii_mode {
                        state.temporary = true;
                    }
                }
                AsciiModeSwitchStyle::CommitText => {
                    let text = ctx
                        .get_selected_candidate()
                        .map(|candidate| candidate.text.clone())
                        .unwrap_or_else(|| ctx.input.clone());
                    ctx.commit_text(&text);
                }
                AsciiModeSwitchStyle::CommitCode => {
                    let text = ctx.input.clone();
                    ctx.commit_text(&text);
                }
                AsciiModeSwitchStyle::Clear
                | AsciiModeSwitchStyle::Set
                | AsciiModeSwitchStyle::Unset => {
                    ctx.abort_composition();
                }
                AsciiModeSwitchStyle::Noop => {}
            }
        }
        ctx.set_option("ascii_mode", ascii_mode);
    }

    fn process_caps_lock(
        &self,
        key_event: &KeyEvent,
        ctx: &mut Context,
        state: &mut ToggleState,
    ) -> ProcessResult {
        let ch = key_event.keycode;
        if ch == XK_CAPS_LOCK {
            if !key_event.release() {
                state.reset_modifiers();
                // With good_old_caps_lock, leave ascii mode alone so CapsLock
                // can act as a normal uppercase lock.
                if self.good_old_caps_lock
                    && !state.toggle_with_caps
                    && ctx.get_option("ascii_mode")
                {
                    return ProcessResult::Rejected;
                }
                state.toggle_with_caps = !key_event.caps();
                self.switch_ascii_mode(!key_event.caps(), self.caps_lock_switch_style, ctx, state);
                return if self.good_old_caps_lock {
                    ProcessResult::Rejected
                } else {
                    ProcessResult::Accepted
                };
            }
            return ProcessResult::Rejected;
        }

        if key_event.caps() {
            if !self.good_old_caps_lock
                && !key_event.release()
                && !key_event.ctrl()
                && !key_event.alt()
                && !key_event.super_()
                && ch >= 0x20
                && ch < 0x7f
            {
                // Emit the character with the caps-lock inversion applied.
                if let Some(mut c) = char::from_u32(ch) {
                    if c.is_ascii_alphabetic() {
                        c = if c.is_ascii_lowercase() {
                            c.to_ascii_uppercase()
                        } else {
                            c.to_ascii_lowercase()
                        };
                    }
                    ctx.commit_text(&c.to_string());
                    return ProcessResult::Accepted;
                }
            }
            return ProcessResult::Rejected;
        }
        ProcessResult::Noop
    }
}

impl Processor for AsciiComposer {
    fn process_key_event(&self, key_event: &KeyEvent, ctx: &mut Context) -> ProcessResult {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());

        // Leave temporary inline-ASCII mode when the composition is done.
        if state.temporary && ctx.get_option("ascii_mode") && !ctx.is_composing() {
            ctx.set_option("ascii_mode", false);
            state.temporary = false;
        }

        let modifier_count = key_event.shift() as u8
            + key_event.ctrl() as u8
            + key_event.alt() as u8
            + key_event.super_() as u8;
        if modifier_count > 1 {
            state.reset_modifiers();
            return ProcessResult::Noop;
        }

        if self.caps_lock_switch_style != AsciiModeSwitchStyle::Noop {
            let result = self.process_caps_lock(key_event, ctx, &mut state);
            if result != ProcessResult::Noop {
                return result;
            }
        }

        let ch = key_event.keycode;

        if ch == XK_EISU_TOGGLE {
            if !key_event.release() {
                state.reset_modifiers();
                self.toggle_ascii_mode_with_key(ch, ctx, &mut state);
                return ProcessResult::Accepted;
            }
            return ProcessResult::Rejected;
        }

        let is_shift = ch == XK_SHIFT_L || ch == XK_SHIFT_R;
        let is_ctrl = ch == XK_CONTROL_L || ch == XK_CONTROL_R;
        let is_alt = ch == XK_ALT_L || ch == XK_ALT_R;
        let is_super = ch == XK_SUPER_L || ch == XK_SUPER_R;

        if is_shift || is_ctrl || is_alt || is_super {
            if key_event.release() {
                if state.shift || state.ctrl || state.alt || state.super_ {
                    let same_key = (is_shift && state.shift)
                        || (is_ctrl && state.ctrl)
                        || (is_alt && state.alt)
                        || (is_super && state.super_);
                    let in_time = state
                        .expired
                        .map(|deadline| Instant::now() < deadline)
                        .unwrap_or(false);
                    if same_key && in_time {
                        self.toggle_ascii_mode_with_key(ch, ctx, &mut state);
                    }
                    state.reset_modifiers();
                    state.expired = None;
                }
                return ProcessResult::Noop;
            }

            // First key down: arm the toggle timer.
            if !(state.shift || state.ctrl || state.alt || state.super_) {
                if is_shift {
                    state.shift = true;
                } else if is_ctrl {
                    state.ctrl = true;
                } else if is_alt {
                    state.alt = true;
                } else {
                    state.super_ = true;
                }
                state.expired = Some(Instant::now() + TOGGLE_DURATION_LIMIT);
            }
            return ProcessResult::Noop;
        }

        // Any other key cancels a pending toggle.
        state.reset_modifiers();
        state.expired = None;

        if key_event.modifier.contains(Modifier::CONTROL)
            || key_event.modifier.contains(Modifier::ALT)
            || key_event.modifier.contains(Modifier::SUPER)
            || (key_event.shift() && ch == 0x0020)
        {
            return ProcessResult::Noop;
        }

        if ctx.get_option("ascii_mode") {
            if !ctx.is_composing() {
                // Direct commit: let the application handle the key.
                return ProcessResult::Rejected;
            }
            // Inline ASCII editing.
            if !key_event.release() && (0x20..0x80).contains(&ch) {
                if let Some(c) = char::from_u32(ch) {
                    ctx.push_input(c);
                }
                return ProcessResult::Accepted;
            }
        }

        ProcessResult::Noop
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn composer() -> AsciiComposer {
        AsciiComposer::new(Ticket::null())
    }

    fn shift(composer: &AsciiComposer, ctx: &mut Context) {
        let down = KeyEvent::new(XK_SHIFT_L, Modifier::SHIFT);
        assert_eq!(composer.process_key_event(&down, ctx), ProcessResult::Noop);
        let up = KeyEvent::new(XK_SHIFT_L, Modifier::SHIFT | Modifier::RELEASE);
        assert_eq!(composer.process_key_event(&up, ctx), ProcessResult::Noop);
    }

    #[test]
    fn shift_toggles_ascii_mode() {
        let composer = composer();
        let mut ctx = Context::new();
        assert!(!ctx.get_option("ascii_mode"));

        shift(&composer, &mut ctx);
        assert!(ctx.get_option("ascii_mode"));

        shift(&composer, &mut ctx);
        assert!(!ctx.get_option("ascii_mode"));
    }

    #[test]
    fn shift_ignored_when_another_key_was_typed() {
        let composer = composer();
        let mut ctx = Context::new();

        composer.process_key_event(&KeyEvent::new(XK_SHIFT_L, Modifier::SHIFT), &mut ctx);
        composer.process_key_event(&KeyEvent::new(b'a' as u32, Modifier::SHIFT), &mut ctx);
        composer.process_key_event(
            &KeyEvent::new(XK_SHIFT_L, Modifier::SHIFT | Modifier::RELEASE),
            &mut ctx,
        );
        assert!(!ctx.get_option("ascii_mode"));
    }

    #[test]
    fn shift_switches_mode_without_committing() {
        let composer = composer();
        let mut ctx = Context::new();
        ctx.push_input_str("nihao");

        shift(&composer, &mut ctx);

        // No auto-fill: the mode flips, the composition stays editable (and
        // turns into inline ASCII input) until the user commits it.
        assert!(ctx.get_option("ascii_mode"));
        assert_eq!(ctx.take_commit_text(), "");
        assert_eq!(ctx.input, "nihao");
    }

    #[test]
    fn ascii_mode_passes_keys_through_when_idle() {
        let composer = composer();
        let mut ctx = Context::new();
        ctx.set_option("ascii_mode", true);

        let key = KeyEvent::new(b'a' as u32, Modifier::empty());
        assert_eq!(
            composer.process_key_event(&key, &mut ctx),
            ProcessResult::Rejected
        );
        assert!(ctx.input.is_empty());
    }

    #[test]
    fn ascii_mode_edits_inline_when_composing() {
        let composer = composer();
        let mut ctx = Context::new();
        ctx.set_option("ascii_mode", true);
        ctx.push_input_str("ab");

        let key = KeyEvent::new(b'c' as u32, Modifier::empty());
        assert_eq!(
            composer.process_key_event(&key, &mut ctx),
            ProcessResult::Accepted
        );
        assert_eq!(ctx.input, "abc");
    }
}
