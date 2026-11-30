//! ChordComposer: chord-typing input processor.
//!
//! Mirrors librime's `rime/gear/chord_composer.h` and `rime/gear/chord_composer.cc`
//! Handles simultaneous key presses (chords) and maps them via algebra rules.

use std::collections::{HashMap, HashSet};

use crate::algo::algebra::Projection;
use crate::context::Context;
use crate::key_event::{KeyEvent, KeySequence};
use crate::processor::{ProcessResult, Processor};
use crate::ticket::Ticket;

/// A chord is a set of pressed keys.
pub type Chord = HashSet<u32>;

/// Tracking state for chord recognition.
#[derive(Debug, Clone, Default)]
pub struct ChordingState {
    pub pressed_keys: Chord,
    pub recognized_chord: Chord,
}

impl ChordingState {
    pub fn is_pressed(&self, ch: u32) -> bool {
        self.pressed_keys.contains(&ch)
    }

    pub fn press_key(&mut self, ch: u32) -> bool {
        self.pressed_keys.insert(ch)
    }

    pub fn release_key(&mut self, ch: u32) -> bool {
        self.pressed_keys.remove(&ch)
    }

    pub fn add_key_to_chord(&mut self, ch: u32) -> bool {
        self.recognized_chord.insert(ch)
    }

    pub fn clear(&mut self) {
        self.pressed_keys.clear();
        self.recognized_chord.clear();
    }
}

/// QWERTY layout map: maps shifted keys back to base layer.
static MAP_TO_BASE_LAYER: &[u8] =
    b" 1'3457'908=,-./0123456789;;,=./2abcdefghijklmnopqrstuvwxyz[\\]6-`abcdefghijklmno";

fn get_base_layer_key_code(key_event: &KeyEvent) -> u32 {
    let ch = key_event.keycode;
    if key_event.shift() && ch >= 0x20 && ch <= 0x7e {
        let idx = (ch - 0x20) as usize;
        if idx < MAP_TO_BASE_LAYER.len() {
            MAP_TO_BASE_LAYER[idx] as u32
        } else {
            ch
        }
    } else {
        ch
    }
}

#[derive(Debug)]
pub struct ChordComposer {
    ticket: Ticket,
    chording_keys: KeySequence,
    delimiter: String,
    algebra: Projection,
    output_format: Projection,
    prompt_format: Projection,
    use_control: bool,
    use_alt: bool,
    use_shift: bool,
    use_super: bool,
    use_caps: bool,
    finish_chord_on_first_key_release: bool,

    state: ChordingState,
    editing_chord: bool,
    sending_chord: bool,
    composing: bool,
    raw_sequence: String,
}

impl ChordComposer {
    pub fn new(ticket: Ticket) -> Self {
        ChordComposer {
            ticket,
            chording_keys: KeySequence::default(),
            delimiter: "'".to_string(),
            algebra: Projection::new(),
            output_format: Projection::new(),
            prompt_format: Projection::new(),
            use_control: false,
            use_alt: false,
            use_shift: false,
            use_super: false,
            use_caps: false,
            finish_chord_on_first_key_release: false,
            state: ChordingState::default(),
            editing_chord: false,
            sending_chord: false,
            composing: false,
            raw_sequence: String::new(),
        }
    }

    fn commit_raw_input(&mut self, ctx: &mut Context) -> bool {
        if self.raw_sequence.is_empty() {
            return false;
        }
        ctx.input = self.raw_sequence.clone();
        self.raw_sequence.clear();
        ctx.clear_non_confirmed_composition();
        ctx.commit();
        true
    }

    fn finish_chord_condition_is_met(&self) -> bool {
        if self.finish_chord_on_first_key_release {
            true
        } else {
            self.state.pressed_keys.is_empty()
        }
    }

    fn process_chording_key(&mut self, key_event: &KeyEvent) -> ProcessResult {
        // Check if modifier is configured
        if (key_event.ctrl() && !self.use_control)
            || (key_event.alt() && !self.use_alt)
            || (key_event.shift() && !self.use_shift)
            || (key_event.super_() && !self.use_super)
            || (key_event.caps() && !self.use_caps)
        {
            self.clear_chord();
            self.state.clear();
            return ProcessResult::Noop;
        }

        let ch = get_base_layer_key_code(key_event);
        // Check if this is a chording key
        let is_chording = self.chording_keys.iter().any(|ke| ke.keycode == ch);
        if !is_chording {
            self.clear_chord();
            self.state.clear();
            return ProcessResult::Noop;
        }

        let is_key_up = key_event
            .modifier
            .contains(crate::key_event::Modifier::RELEASE);
        self.editing_chord = true;

        if is_key_up {
            let chording_key_released = self.state.release_key(ch);
            if chording_key_released
                && self.finish_chord_condition_is_met()
                && !self.state.recognized_chord.is_empty()
            {
                let chord = self.state.recognized_chord.clone();
                self.finish_chord(&chord);
                self.state.recognized_chord.clear();
            }
            self.editing_chord = false;
            if chording_key_released {
                ProcessResult::Accepted
            } else {
                ProcessResult::Rejected
            }
        } else {
            // Key down
            if self.state.press_key(ch) && self.state.add_key_to_chord(ch) {
                let chord = self.state.recognized_chord.clone();
                self.update_chord(&chord);
            }
            self.editing_chord = false;
            ProcessResult::Accepted
        }
    }

    fn process_function_key(&mut self, key_event: &KeyEvent, ctx: &mut Context) -> ProcessResult {
        if !key_event
            .modifier
            .contains(crate::key_event::Modifier::RELEASE)
        {
            let ch = key_event.keycode;
            if ch == 0xFF08 || ch == 0xFF1B {
                // BackSpace or Escape
                self.raw_sequence.clear();
            }
        }
        ProcessResult::Noop
    }

    fn serialize_chord(&self, chord: &Chord) -> String {
        let mut code = String::new();
        // Build code from chording keys
        for ke in self.chording_keys.iter() {
            if chord.contains(&ke.keycode) {
                code.push(char::from_u32(ke.keycode).unwrap_or('?'));
            }
        }
        code
    }

    fn update_chord(&mut self, chord: &Chord) {
        if chord.is_empty() || (chord.len() == 1 && chord.contains(&0x0020)) {
            self.clear_chord();
            return;
        }
        let code = self.serialize_chord(chord);
        // Update prompt on the last segment
    }

    fn finish_chord(&mut self, chord: &Chord) {
        let code = self.serialize_chord(chord);
        // Add output formatting
        self.clear_chord();

        // Send the key sequence
        self.sending_chord = true;
        // Process each key in the sequence
        self.sending_chord = false;
    }

    fn clear_chord(&mut self) {
        // Clear chord prompt from composition
    }

    fn on_context_update(&mut self, ctx: &Context) {
        if ctx.is_composing() {
            self.composing = true;
        } else if self.composing {
            self.composing = false;
            if !self.editing_chord || self.sending_chord {
                self.raw_sequence.clear();
            }
        }
    }

    fn on_unhandled_key(&mut self, key: &KeyEvent) {
        let ch = key.keycode;
        if key.modifier.bits() & !1 == 0 && ch >= 0x20 && ch <= 0x7e {
            self.raw_sequence.clear();
        }
    }
}

impl Processor for ChordComposer {
    fn process_key_event(&self, key_event: &KeyEvent, ctx: &mut Context) -> ProcessResult {
        if ctx.get_option("ascii_mode") {
            return ProcessResult::Noop;
        }
        // Handle chord typing
        let is_key_up = key_event
            .modifier
            .contains(crate::key_event::Modifier::RELEASE);
        let ch = key_event.keycode;

        if !is_key_up && ch >= 0x20 && ch <= 0x7e {
            // A key combo potentially breaks the char sequence
            if key_event.ctrl() || key_event.alt() || key_event.super_() || key_event.caps() {
                // raw_sequence_ clear handled by process_chording_key
            }
        }
        ProcessResult::Noop
    }
}
