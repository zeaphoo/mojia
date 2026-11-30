//! KeyBindingProcessor: key→action mapping with fallback options.
//!
//! Mirrors librime's `rime/gear/key_binding_processor.h` and
//! `rime/gear/key_binding_processor_impl.h`

use std::collections::HashMap;

use crate::context::Context;
use crate::key_event::{KeyEvent, Modifier};
use crate::processor::ProcessResult;

/// A key binding action handler.
pub type ActionHandler<T> = fn(&T, &mut Context) -> bool;

/// Fallback options for key matching.
#[derive(Debug, Clone, Copy)]
pub struct FallbackOptions {
    pub shift_as_control: bool,
    pub ignore_shift: bool,
}

impl FallbackOptions {
    pub const NONE: FallbackOptions = FallbackOptions {
        shift_as_control: false,
        ignore_shift: false,
    };
    pub const ALL: FallbackOptions = FallbackOptions {
        shift_as_control: true,
        ignore_shift: true,
    };
}

/// A processor that binds key events to handler methods.
#[derive(Debug, Clone)]
pub struct KeyBindingProcessor<T> {
    /// Action name → handler mapping
    action_defs: Vec<(String, fn(&T, &mut Context) -> bool)>,
    /// keymaps[selector_index] maps KeyEvent → action index
    keymaps: Vec<HashMap<KeyEvent, usize>>,
}

impl<T> KeyBindingProcessor<T> {
    pub fn new(action_defs: Vec<(String, fn(&T, &mut Context) -> bool)>) -> Self {
        KeyBindingProcessor {
            action_defs,
            keymaps: vec![HashMap::new()],
        }
    }

    /// Process a key event through key bindings.
    pub fn process_key_event(
        &self,
        obj: &T,
        key_event: &KeyEvent,
        ctx: &mut Context,
        keymap_selector: usize,
        fallback_options: FallbackOptions,
    ) -> ProcessResult {
        let keymap = self.get_keymap(keymap_selector);

        // Exact match
        if self.accept(obj, key_event, ctx, keymap) {
            return ProcessResult::Accepted;
        }

        // Fallback: try matching with fallback options
        if key_event.ctrl() || key_event.alt() {
            return ProcessResult::Noop;
        }

        if key_event.shift() {
            if fallback_options.shift_as_control {
                let mut ke = key_event.clone();
                ke.modifier.remove(Modifier::SHIFT);
                ke.modifier.insert(Modifier::CONTROL);
                if self.accept(obj, &ke, ctx, keymap) {
                    return ProcessResult::Accepted;
                }
            }
            if fallback_options.ignore_shift {
                let mut ke = key_event.clone();
                ke.modifier.remove(Modifier::SHIFT);
                if self.accept(obj, &ke, ctx, keymap) {
                    return ProcessResult::Accepted;
                }
            }
        }

        ProcessResult::Noop
    }

    fn accept(
        &self,
        obj: &T,
        key_event: &KeyEvent,
        ctx: &mut Context,
        keymap: &HashMap<KeyEvent, usize>,
    ) -> bool {
        if let Some(&action_idx) = keymap.get(key_event) {
            if action_idx < self.action_defs.len() {
                let handler = self.action_defs[action_idx].1;
                return handler(obj, ctx);
            }
        }
        false
    }

    fn get_keymap(&self, keymap_selector: usize) -> &HashMap<KeyEvent, usize> {
        if keymap_selector < self.keymaps.len() {
            &self.keymaps[keymap_selector]
        } else {
            &self.keymaps[0]
        }
    }

    fn get_keymap_mut(&mut self, keymap_selector: usize) -> &mut HashMap<KeyEvent, usize> {
        while self.keymaps.len() <= keymap_selector {
            self.keymaps.push(HashMap::new());
        }
        &mut self.keymaps[keymap_selector]
    }

    /// Bind a key to a named action in a specific keymap.
    pub fn bind(&mut self, key_event: KeyEvent, action_name: &str, keymap_selector: usize) {
        let action_idx = self
            .action_defs
            .iter()
            .position(|(name, _)| name == action_name);
        if let Some(idx) = action_idx {
            self.get_keymap_mut(keymap_selector).insert(key_event, idx);
        }
    }

    /// Load bindings from config key-value map.
    pub fn load_config(&mut self, section: &str, keymap_selector: usize) {
        // In librime this loads from Config. In Rust we load from provided settings.
    }

    /// Create a new keymap (used for multiple keymap modes like Horizontal/Vertical).
    pub fn ensure_keymap(&mut self, selector: usize) {
        while self.keymaps.len() <= selector {
            self.keymaps.push(HashMap::new());
        }
    }
}
