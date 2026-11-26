//! AsciiComposer: toggles between Chinese and ASCII input mode.
//!
//! Mirrors librime's `rime/gear/ascii_composer.h` and `rime/gear/ascii_composer.cc`
//! Handles key events for toggling ASCII mode (shift/ctrl/alt/caps), inline
//! ASCII editing, and CapsLock behavior.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::context::Context;
use crate::key_event::KeyEvent;
use crate::processor::{ProcessResult, Processor};
use crate::ticket::Ticket;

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

const ASCII_MODE_SWITCH_STYLES: &[(&str, AsciiModeSwitchStyle)] = &[
    ("inline_ascii", AsciiModeSwitchStyle::Inline),
    ("commit_text", AsciiModeSwitchStyle::CommitText),
    ("commit_code", AsciiModeSwitchStyle::CommitCode),
    ("clear", AsciiModeSwitchStyle::Clear),
    ("set_ascii_mode", AsciiModeSwitchStyle::Set),
    ("unset_ascii_mode", AsciiModeSwitchStyle::Unset),
];

#[derive(Debug)]
pub struct AsciiComposer {
    ticket: Ticket,
    bindings: AsciiModeSwitchKeyBindings,
    caps_lock_switch_style: AsciiModeSwitchStyle,
    good_old_caps_lock: bool,
    toggle_with_caps: bool,
    shift_key_pressed: bool,
    ctrl_key_pressed: bool,
    alt_key_pressed: bool,
    super_key_pressed: bool,
    toggle_expired: Instant,
}

impl AsciiComposer {
    pub fn new(ticket: Ticket) -> Self {
        let mut composer = AsciiComposer {
            ticket,
            bindings: HashMap::new(),
            caps_lock_switch_style: AsciiModeSwitchStyle::Noop,
            good_old_caps_lock: false,
            toggle_with_caps: false,
            shift_key_pressed: false,
            ctrl_key_pressed: false,
            alt_key_pressed: false,
            super_key_pressed: false,
            toggle_expired: Instant::now(),
        };
        composer.load_config();
        composer
    }

    fn load_config(&mut self) {
        // Default bindings: Left Shift to toggle
        // In librime this reads from config file
        self.bindings.insert(0xFFE1, AsciiModeSwitchStyle::Inline); // Shift_L
        self.bindings.insert(0xFFE2, AsciiModeSwitchStyle::Inline); // Shift_R
        self.bindings.insert(0xFFE3, AsciiModeSwitchStyle::Clear);  // Control_L
    }

    fn process_caps_lock(&self, key_event: &KeyEvent) -> ProcessResult {
        let ch = key_event.keycode;
        if ch == 0xFFE5 {
            // Caps_Lock
            if !key_event.modifier.contains(crate::key_event::Modifier::RELEASE) {
                // Key down
                self.toggle_ascii_mode_with_key(ch);
                ProcessResult::Accepted
            } else {
                ProcessResult::Rejected
            }
        } else if key_event.caps() {
            if !self.good_old_caps_lock
                && !key_event.modifier.contains(crate::key_event::Modifier::RELEASE)
                && !key_event.ctrl()
                && !key_event.alt()
                && !key_event.super_()
                && ch >= 0x20 && ch < 0x80
            {
                ProcessResult::Noop
            } else {
                ProcessResult::Rejected
            }
        } else {
            ProcessResult::Noop
        }
    }

    fn toggle_ascii_mode_with_key(&self, key_code: u32) -> bool {
        let Some(&style) = self.bindings.get(&key_code) else {
            return false;
        };
        // Get current mode from context
        // Switches ASCII mode by setting context option
        true
    }

    fn switch_ascii_mode(ascii_mode: bool, style: AsciiModeSwitchStyle) {
    }

    fn on_context_update(&self, ctx: &Context) {
        if !ctx.is_composing() {
            // quit temporary ascii mode
        }
    }
}

impl Processor for AsciiComposer {
    fn process_key_event(&self, key_event: &KeyEvent, ctx: &mut Context) -> ProcessResult {
        // Count modifiers pressed
        let modifier_count = key_event.shift() as u8 + key_event.ctrl() as u8
            + key_event.alt() as u8 + key_event.super_() as u8;
        if modifier_count > 1 {
            // Too many modifiers - not a toggle
            return ProcessResult::Noop;
        }

        // Handle CapsLock
        if self.caps_lock_switch_style != AsciiModeSwitchStyle::Noop {
            let result = self.process_caps_lock(key_event);
            if result != ProcessResult::Noop {
                return result;
            }
        }

        let ch = key_event.keycode;

        // Eisu_toggle (alphanumeric toggle key)
        if ch == 0xFF31 {
            // XK_Eisu_toggle
            return ProcessResult::Noop;
        }

        // Modifier key handling (Shift_L/R, Control_L/R, Alt_L/R, Super_L/R)
        let is_shift = ch == 0xFFE1 || ch == 0xFFE2;
        let is_ctrl = ch == 0xFFE3 || ch == 0xFFE4;
        let is_alt = ch == 0xFFE9 || ch == 0xFFEA;
        let is_super = ch == 0xFFEB || ch == 0xFFEC;

        if is_shift || is_ctrl || is_alt || is_super {
            if key_event.modifier.contains(crate::key_event::Modifier::RELEASE) {
                // Key up - check if it was a toggle
                let was_pressed = (is_shift && self.shift_key_pressed)
                    || (is_ctrl && self.ctrl_key_pressed)
                    || (is_alt && self.alt_key_pressed)
                    || (is_super && self.super_key_pressed);

                if was_pressed && Instant::now() < self.toggle_expired {
                    // Self.toggle_ascii_mode_with_key(ch);
                }
                return ProcessResult::Noop;
            } else {
                // First key down: start the toggle timer
                let toggle_duration_limit = Duration::from_millis(500);
                let now = Instant::now();
                // Will not toggle unless released within 500ms
                return ProcessResult::Noop;
            }
        }

        // Other keys
        // Check for key bindings: Control+x, Shift+space
        if key_event.ctrl() || key_event.alt() || key_event.super_()
            || (key_event.shift() && ch == 0x0020)
        {
            return ProcessResult::Noop;
        }

        // ASCII mode handling
        let ascii_mode = ctx.get_option("ascii_mode");
        if ascii_mode {
            if !ctx.is_composing() {
                return ProcessResult::Rejected; // direct commit
            }
            // Edit inline ascii string
            if !key_event.modifier.contains(crate::key_event::Modifier::RELEASE)
                && ch >= 0x20 && ch < 0x80
            {
                if let Some(c) = char::from_u32(ch) {
                    ctx.push_input(c);
                }
                return ProcessResult::Accepted;
            }
        }

        ProcessResult::Noop
    }
}
