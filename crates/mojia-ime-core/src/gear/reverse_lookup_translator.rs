//! ReverseLookupTranslator: reverse code lookup (text → code).
//!
//! Mirrors librime's `rime/gear/reverse_lookup_translator.h` and
//! `rime/gear/reverse_lookup_translator.cc`
//! Queries the reverse lookup dictionary to find input codes for given text.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::algo::algebra::Projection;
use crate::candidate::Candidate;
use crate::dict::reverse_lookup_dictionary::ReverseLookupDictionary;
use crate::dict_loader::Dictionary;
use crate::gear::translator_commons::{Spans, TranslatorOptions};
use crate::processor::Translator;
use crate::segmentation::Segment;
use crate::syllabifier::Syllabifier;
use crate::ticket::Ticket;
use crate::translation::{FifoTranslation, Translation};

#[derive(Debug)]
pub struct ReverseLookupTranslator {
    ticket: Ticket,
    tag: String,
    initialized: bool,
    dictionary: Option<Dictionary>,
    rev_dict: Option<ReverseLookupDictionary>,
    options: Option<TranslatorOptions>,
    prefix: String,
    suffix: String,
    tips: String,
}

impl ReverseLookupTranslator {
    pub fn new(ticket: Ticket) -> Self {
        let mut rl = ReverseLookupTranslator {
            ticket,
            tag: "reverse_lookup".to_string(),
            initialized: false,
            dictionary: None,
            rev_dict: None,
            options: None,
            prefix: String::new(),
            suffix: String::new(),
            tips: String::new(),
        };
        rl.load_config();
        rl
    }

    fn load_config(&mut self) {
        // In librime, loads from engine schema config
        // namespace defaults to "reverse_lookup" when in "translator" namespace
    }

    fn initialize(&mut self) {
        if self.initialized {
            return;
        }
        self.initialized = true;
        // Load dictionary and reverse lookup dictionary
        // In librime this uses the Component system
    }

    /// Check if a segment is tagged for reverse lookup.
    fn is_tagged(&self, segment: &Segment) -> bool {
        segment.tags.contains(&self.tag)
    }
}

impl Translator for ReverseLookupTranslator {
    fn query(&self, input: &str, segment: &Segment) -> Option<Box<dyn Translation>> {
        if !segment.tags.contains(&self.tag) {
            return None;
        }

        let segment_text = &input[segment.start..segment.end];
        let mut result = FifoTranslation::new();

        // Strip prefix and suffix
        let mut code = segment_text;
        let mut start = 0;
        if !self.prefix.is_empty() && code.starts_with(&self.prefix) {
            start = self.prefix.len();
        }
        code = &code[start..];
        if !self.suffix.is_empty() && code.ends_with(&self.suffix) {
            code = &code[..code.len() - self.suffix.len()];
        }

        // If we have a reverse lookup dictionary, query it
        if let Some(ref rev_dict) = self.rev_dict {
            let codes = rev_dict.lookup(segment_text);
            if !codes.is_empty() {
                let tips_str = codes.join(", ");
                let candidate = Arc::new(Candidate::new_simple(
                    "reverse_lookup",
                    segment.start,
                    segment.end,
                    segment_text,
                    &tips_str,
                    segment_text,
                ));
                result.append(candidate);
            }
        }

        // Fallback: echo the input
        if result.is_empty() {
            let candidate = Arc::new(Candidate::new_simple(
                "reverse_lookup",
                segment.start,
                segment.end,
                segment_text,
                "",
                segment_text,
            ));
            result.append(candidate);
        }

        Some(Box::new(result))
    }
}
