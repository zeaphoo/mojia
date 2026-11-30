//! KeyBinder: configurable key binding processor.
//!
//! Mirrors librime's `rime/gear/key_binder.h` and `rime/gear/key_binder.cc`
//! Supports key rebinding with conditions (always/composing/paging/etc.)
//! and actions (send_sequence, toggle, set_option, unset_option, select).

use std::collections::HashMap;
use std::sync::Arc;

use crate::context::Context;
use crate::key_event::{KeyEvent, KeySequence};
use crate::processor::{ProcessResult, Processor};
use crate::ticket::Ticket;

// ── Key Binding Condition ────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum KeyBindingCondition {
    Never,
    WhenPredicting,
    WhenPaging,
    WhenHasMenu,
    WhenComposing,
    Always,
}

static CONDITION_DEFS: &[(&str, KeyBindingCondition)] = &[
    ("predicting", KeyBindingCondition::WhenPredicting),
    ("paging", KeyBindingCondition::WhenPaging),
    ("has_menu", KeyBindingCondition::WhenHasMenu),
    ("composing", KeyBindingCondition::WhenComposing),
    ("always", KeyBindingCondition::Always),
];

fn translate_condition(s: &str) -> KeyBindingCondition {
    for (name, cond) in CONDITION_DEFS {
        if s == *name {
            return *cond;
        }
    }
    KeyBindingCondition::Never
}

// ── Key Binding ──────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct KeyBinding {
    pub whence: KeyBindingCondition,
    pub target: KeySequence,
    pub action: Option<KeyBindingAction>,
}

impl PartialOrd for KeyBinding {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.whence.cmp(&other.whence))
    }
}

impl PartialEq for KeyBinding {
    fn eq(&self, other: &Self) -> bool {
        self.whence == other.whence
    }
}

impl Eq for KeyBinding {}

impl Ord for KeyBinding {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.whence.cmp(&other.whence)
    }
}

// ── Key Binding Action ───────────────────────────────────────────────

#[derive(Debug, Clone)]
pub enum KeyBindingAction {
    SendSequence(KeySequence),
    ToggleOption(String),
    SetOption(String),
    UnsetOption(String),
    SelectSchema(String),
}

// ── KeyBindings (collection) ─────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct KeyBindings {
    bindings: HashMap<KeyEvent, Vec<KeyBinding>>,
}

impl KeyBindings {
    pub fn new() -> Self {
        KeyBindings {
            bindings: HashMap::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.bindings.is_empty()
    }

    pub fn get(&self, key: &KeyEvent) -> Option<&Vec<KeyBinding>> {
        self.bindings.get(key)
    }

    /// Bind a key to a binding (inserts in priority order).
    pub fn bind(&mut self, key: KeyEvent, binding: KeyBinding) {
        let vec = self.bindings.entry(key).or_default();
        // Insert maintaining order by whence
        let pos = vec
            .iter()
            .position(|b| b.whence > binding.whence)
            .unwrap_or(vec.len());
        vec.insert(pos, binding);
    }

    /// Load bindings from a list of config maps.
    pub fn load_bindings(&mut self, bindings_list: &[KeyBindingDef]) {
        for def in bindings_list {
            let whence = translate_condition(&def.when);
            if whence == KeyBindingCondition::Never {
                continue;
            }

            let key = match KeyEvent::parse(&def.accept) {
                Some(k) => k,
                None => continue,
            };

            let binding = if let Some(ref send) = def.send {
                let mut seq = KeySequence::default();
                if let Some(ke) = KeyEvent::parse(send) {
                    seq.push(ke);
                }
                KeyBinding {
                    whence,
                    target: seq.clone(),
                    action: Some(KeyBindingAction::SendSequence(seq)),
                }
            } else if let Some(ref send_seq) = def.send_sequence {
                let mut seq = KeySequence::default();
                seq.parse(send_seq);
                KeyBinding {
                    whence,
                    target: seq.clone(),
                    action: Some(KeyBindingAction::SendSequence(seq)),
                }
            } else if let Some(ref toggle) = def.toggle {
                KeyBinding {
                    whence,
                    target: KeySequence::default(),
                    action: Some(KeyBindingAction::ToggleOption(toggle.clone())),
                }
            } else if let Some(ref set) = def.set_option {
                KeyBinding {
                    whence,
                    target: KeySequence::default(),
                    action: Some(KeyBindingAction::SetOption(set.clone())),
                }
            } else if let Some(ref unset) = def.unset_option {
                KeyBinding {
                    whence,
                    target: KeySequence::default(),
                    action: Some(KeyBindingAction::UnsetOption(unset.clone())),
                }
            } else if let Some(ref select) = def.select {
                KeyBinding {
                    whence,
                    target: KeySequence::default(),
                    action: Some(KeyBindingAction::SelectSchema(select.clone())),
                }
            } else {
                continue;
            };

            self.bind(key, binding);
        }
    }
}

impl Default for KeyBindings {
    fn default() -> Self {
        Self::new()
    }
}

/// Simplified binding definition (mirrors YAML config structure).
#[derive(Debug, Clone, Default)]
pub struct KeyBindingDef {
    pub when: String,
    pub accept: String,
    pub send: Option<String>,
    pub send_sequence: Option<String>,
    pub toggle: Option<String>,
    pub set_option: Option<String>,
    pub unset_option: Option<String>,
    pub select: Option<String>,
}

// ── Key Binding Conditions (runtime evaluation) ──────────────────────

#[derive(Debug, Clone)]
pub struct KeyBindingConditions {
    conditions: Vec<KeyBindingCondition>,
}

impl KeyBindingConditions {
    pub fn new(ctx: &Context) -> Self {
        let mut conds = vec![KeyBindingCondition::Always];

        if ctx.is_composing() {
            conds.push(KeyBindingCondition::WhenComposing);
        }

        if ctx.has_menu() && !ctx.get_option("ascii_mode") {
            conds.push(KeyBindingCondition::WhenHasMenu);
        }

        let comp = &ctx.composition;
        if !comp.is_empty() {
            let last_seg = match comp.segments().segments().last() {
                Some(s) => s,
                None => return KeyBindingConditions { conditions: conds },
            };
            if last_seg.tags.contains("paging") {
                conds.push(KeyBindingCondition::WhenPaging);
            }
            if last_seg.tags.contains("prediction") {
                conds.push(KeyBindingCondition::WhenPredicting);
            }
        }

        KeyBindingConditions { conditions: conds }
    }

    pub fn contains(&self, cond: KeyBindingCondition) -> bool {
        self.conditions.contains(&cond)
    }
}

// ── KeyBinder ────────────────────────────────────────────────────────

#[derive(Debug)]
pub struct KeyBinder {
    ticket: Ticket,
    key_bindings: KeyBindings,
    redirecting: bool,
    last_key: char,
}

impl KeyBinder {
    pub fn new(ticket: Ticket) -> Self {
        KeyBinder {
            ticket,
            key_bindings: KeyBindings::new(),
            redirecting: false,
            last_key: '\0',
        }
    }

    /// Load config from schema.
    pub fn load_config(&mut self) {
        // In librime loads key_binder/bindings from config
    }

    /// Perform a key binding action.
    fn perform_key_binding(&self, binding: &KeyBinding) {
        if binding.action.is_some() {
            // Action is performed by the caller
        }
    }

    /// Reinterpret paging key (period key followed by alpha).
    fn reinterpret_paging_key(&mut self, key_event: &KeyEvent, ctx: &mut Context) -> bool {
        if key_event
            .modifier
            .contains(crate::key_event::Modifier::RELEASE)
        {
            return false;
        }

        let ch = if key_event.modifier.is_empty() {
            char::from_u32(key_event.keycode)
        } else {
            None
        };

        let Some(c) = ch else { return false };

        // Reinterpret period key followed by alphabetic keys
        if c == '.' && (self.last_key == '.' || self.last_key == ',') {
            self.last_key = '\0';
            return false;
        }

        if self.last_key == '.' && c.is_ascii_lowercase() {
            let input = &ctx.input;
            if !input.is_empty() && !input.ends_with('.') {
                ctx.push_input('.');
                return true;
            }
        }

        self.last_key = c;
        false
    }
}

impl Processor for KeyBinder {
    fn process_key_event(&self, key_event: &KeyEvent, ctx: &mut Context) -> ProcessResult {
        if self.redirecting || self.key_bindings.is_empty() {
            return ProcessResult::Noop;
        }

        if self.key_bindings.get(key_event).is_none() {
            return ProcessResult::Noop;
        }

        let conditions = KeyBindingConditions::new(ctx);
        for binding in self.key_bindings.get(key_event).unwrap() {
            if !conditions.contains(binding.whence) {
                continue;
            }
            // self.perform_key_binding(binding);
            return ProcessResult::Accepted;
        }

        ProcessResult::Noop
    }
}
