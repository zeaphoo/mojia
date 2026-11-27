//! Simplifier: Chinese character simplification filter (OpenCC-based).
//!
//! Mirrors librime's `rime/gear/simplifier.h` and `rime/gear/simplifier.cc`
//! Converts candidates between simplified/traditional Chinese, with
//! comment tips, excluded types, and random variant selection.

use std::collections::HashSet;
use std::sync::Arc;

use crate::candidate::{Candidate, ShadowCandidate, CandidateList};
use crate::context::Context;
use crate::filter::Filter;
use crate::processor::ProcessResult;
use crate::ticket::Ticket;
use crate::translation::{FifoTranslation, Translation};
use crate::gear::opencc::Opencc;
use crate::algo::algebra::Projection;

const QUOTE_LEFT: &str = "\u{3014}";   // 〔
const QUOTE_RIGHT: &str = "\u{3015}";  // 〕

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TipsLevel {
    None,
    Char,
    All,
}

#[derive(Debug)]
pub struct Simplifier {
    ticket: Ticket,
    opencc: Option<Arc<Opencc>>,
    name_space: String,
    tips_level: TipsLevel,
    show_in_comment: bool,
    inherit_comment: bool,
    comment_formatter: Projection,
    random: bool,
    option_name: String,
    excluded_types: HashSet<String>,
}

impl Simplifier {
    pub fn new(ticket: Ticket, opencc: Option<Opencc>) -> Self {
        let opencc = opencc.map(Arc::new);
        let mut simplifier = Simplifier {
            ticket,
            opencc,
            name_space: "simplifier".to_string(),
            tips_level: TipsLevel::None,
            show_in_comment: false,
            inherit_comment: false,
            comment_formatter: Projection::new(),
            random: false,
            option_name: "simplification".to_string(),
            excluded_types: HashSet::new(),
        };
        simplifier.load_config();
        simplifier
    }

    pub fn from_shared(ticket: Ticket, opencc: Option<Arc<Opencc>>) -> Self {
        let mut simplifier = Simplifier {
            ticket,
            opencc,
            name_space: "simplifier".to_string(),
            tips_level: TipsLevel::None,
            show_in_comment: false,
            inherit_comment: false,
            comment_formatter: Projection::new(),
            random: false,
            option_name: "simplification".to_string(),
            excluded_types: HashSet::new(),
        };
        simplifier.load_config();
        simplifier
    }

    fn load_config(&mut self) {
        // In librime loads from schema config:
        // - tips (all/char/none)
        // - show_in_comment
        // - inherit_comment
        // - comment_format
        // - random
        // - option_name
        // - excluded_types
    }

    /// Convert a candidate to simplified form, pushing results to the queue.
    pub fn convert(
        &self,
        original: &Arc<Candidate>,
        result: &mut Vec<Arc<Candidate>>,
    ) -> bool {
        if self.excluded_types.contains(&original.r#type) {
            return false;
        }

        let Some(ref opencc) = self.opencc else {
            return false;
        };

        if self.random {
            let simplified = opencc.random_convert_text(&original.text);
            self.push_back(original, result, &simplified);
            true
        } else {
            let forms = opencc.convert_word(&original.text);
            if !forms.is_empty() {
                for form in &forms {
                    if form == &original.text {
                        result.push(original.clone());
                    } else {
                        self.push_back(original, result, form);
                    }
                }
                true
            } else {
                let simplified = opencc.convert_text(&original.text);
                self.push_back(original, result, &simplified);
                true
            }
        }
    }

    /// Push a converted candidate to the result queue with tips.
    fn push_back(
        &self,
        original: &Arc<Candidate>,
        result: &mut Vec<Arc<Candidate>>,
        simplified: &str,
    ) {
        let length = original.text.chars().count();
        let show_tips = (self.tips_level == TipsLevel::Char && length == 1)
            || self.tips_level == TipsLevel::All;

        let (text, tips) = if self.show_in_comment {
            let text = original.text.clone();
            let mut tips_str = simplified.to_string();
            // Apply comment formatter
            if show_tips {
                self.comment_formatter.apply_string(&mut tips_str);
                (text, tips_str)
            } else {
                (text, String::new())
            }
        } else {
            let text = simplified.to_string();
            if show_tips {
                let mut tips_str = original.text.clone();
                let modified = self.comment_formatter.apply_string(&mut tips_str);
                let tips_str = if !modified {
                    format!("{}{}{}", QUOTE_LEFT, original.text, QUOTE_RIGHT)
                } else {
                    tips_str
                };
                (text, tips_str)
            } else {
                (text, String::new())
            }
        };

        let shadow = ShadowCandidate::new(
            original,
            "simplified",
            &text,
            &tips,
            self.inherit_comment,
        );
        result.push(shadow);
    }

    /// Check if the simplification option is enabled.
    pub fn is_enabled(&self, ctx: &Context) -> bool {
        ctx.get_option(&self.option_name)
    }
}

impl Filter for Simplifier {
    fn apply(
        &self,
        translation: Box<dyn Translation>,
        candidates: &CandidateList,
    ) -> Box<dyn Translation> {
        // Simplified: pass through if not enabled or no opencc
        if self.opencc.is_none() {
            return translation;
        }

        // In librime, this wraps the translation in SimplifiedTranslation
        // which prefetches and converts candidates
        translation
    }
}
