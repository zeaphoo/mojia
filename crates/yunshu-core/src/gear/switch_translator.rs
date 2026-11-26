//! SwitchTranslator: generates candidate menu for schema/option switching.
//!
//! Mirrors librime's `rime/gear/switch_translator.h` and `rime/gear/switch_translator.cc`
//! Shows toggles, radio groups, and options in the candidate menu.

use std::sync::Arc;

use crate::candidate::Candidate;
use crate::processor::Translator;
use crate::segmentation::Segment;
use crate::ticket::Ticket;
use crate::translation::{FifoTranslation, Translation};

const RIGHT_ARROW: &str = "\u{2192} ";   // → 
const RADIO_SELECTED: &str = " \u{2713}"; // ✓ CHECK MARK

/// A switch option entry.
#[derive(Debug, Clone)]
pub struct SwitchOption {
    pub option_name: String,
    pub option_type: SwitchOptionType,
    pub option_index: usize,
    pub state_label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitchOptionType {
    Toggle,
    RadioGroup,
}

/// Switch: a toggle option candidate.
#[derive(Debug)]
pub struct SwitchCandidate {
    pub option_name: String,
    pub current_state: bool,
    pub target_state: bool,
    pub state_label: String,
    pub alt_label: String,
    pub auto_save: bool,
}

impl SwitchCandidate {
    pub fn new(
        option_name: &str,
        current_state: bool,
        state_label: &str,
        alt_label: &str,
        auto_save: bool,
    ) -> Self {
        SwitchCandidate {
            option_name: option_name.to_string(),
            current_state,
            target_state: !current_state,
            state_label: state_label.to_string(),
            alt_label: alt_label.to_string(),
            auto_save,
        }
    }
}

/// Radio option candidate.
#[derive(Debug)]
pub struct RadioOption {
    pub option_name: String,
    pub option_index: usize,
    pub state_label: String,
    pub selected: bool,
}

impl RadioOption {
    pub fn new(option_name: &str, option_index: usize, state_label: &str) -> Self {
        RadioOption {
            option_name: option_name.to_string(),
            option_index,
            state_label: state_label.to_string(),
            selected: false,
        }
    }

    pub fn update_state(&mut self, selected: bool) {
        self.selected = selected;
    }
}

/// Folded options display.
#[derive(Debug)]
pub struct FoldedOptions {
    pub prefix: String,
    pub suffix: String,
    pub separator: String,
    pub abbreviate: bool,
    pub labels: Vec<String>,
}

impl FoldedOptions {
    pub fn new() -> Self {
        FoldedOptions {
            prefix: String::new(),
            suffix: String::new(),
            separator: " ".to_string(),
            abbreviate: false,
            labels: Vec::new(),
        }
    }

    pub fn append(&mut self, label: &str) {
        self.labels.push(label.to_string());
    }

    pub fn finish(&mut self) -> String {
        format!(
            "{}{}{}",
            self.prefix,
            self.labels.join(&self.separator),
            self.suffix
        )
    }

    pub fn size(&self) -> usize {
        self.labels.len()
    }
}

// ── SwitchTranslator ──────────────────────────────────────────────────

#[derive(Debug)]
pub struct SwitchTranslator {
    ticket: Ticket,
}

impl SwitchTranslator {
    pub fn new(ticket: Ticket) -> Self {
        SwitchTranslator { ticket }
    }
}

impl Translator for SwitchTranslator {
    fn query(&self, input: &str, segment: &Segment) -> Option<Box<dyn Translation>> {
        let segment_text = &input[segment.start..segment.end];
        if segment_text.is_empty() {
            return None;
        }

        let mut result = FifoTranslation::new();

        // In librime, this loads the switcher's option list and creates
        // Switch, RadioOption, and FoldedOptions candidates.
        // For now, create a basic switch entry.
        let candidate = Arc::new(Candidate::new_simple(
            "switch",
            segment.start,
            segment.end,
            segment_text,
            RIGHT_ARROW,
            segment_text,
        ));
        result.append(candidate);

        Some(Box::new(result))
    }
}

// ── Helper functions ──────────────────────────────────────────────────

/// Get the state label for a switch option at a given index.
pub fn get_state_label(name: &str, state_index: usize, abbreviate: bool) -> String {
    if abbreviate && !name.is_empty() {
        name.chars().next().unwrap().to_string()
    } else {
        format!("{}", name)
    }
}

/// Check if an option has a state label.
pub fn has_state_label(name: &str, state_index: usize) -> bool {
    !name.is_empty()
}
