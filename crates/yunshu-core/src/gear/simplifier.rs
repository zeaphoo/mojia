//! Simplifier: conversion filter for traditionalization and emoji.
//!
//! Mirrors librime's `rime/gear/simplifier.h` and `rime/gear/simplifier.cc`.
//!
//! One filter instance converts candidates through one OpenCC table set
//! (rime's `opencc_config`). rime-ice uses the same component twice:
//!
//! ```yaml
//! - simplifier@emoji            # emoji.json, option `emoji`
//! - simplifier@traditionalize   # s2t.json,  option `traditionalization`
//! ```
//!
//! Conversion appends shadow candidates instead of replacing the original, so
//! `nihao` keeps `你好` first and offers `你好 👋` right after it.

use std::collections::VecDeque;
use std::sync::Arc;

use crate::algo::algebra::Projection;
use crate::candidate::{Candidate, CandidateList, ShadowCandidate};
use crate::context::Context;
use crate::filter::{Filter, FilterEnv};
use crate::gear::opencc::Opencc;
use crate::schema::Schema;
use crate::segmentation::Segment;
use crate::ticket::Ticket;
use crate::translation::Translation;

const QUOTE_LEFT: &str = "\u{3014}";   // 〔
const QUOTE_RIGHT: &str = "\u{3015}";  // 〕

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TipsLevel {
    None,
    Char,
    All,
}

impl TipsLevel {
    fn parse(value: &str) -> Self {
        match value.trim() {
            "all" | "true" | "1" => TipsLevel::All,
            "char" => TipsLevel::Char,
            _ => TipsLevel::None,
        }
    }
}

/// Per-instance configuration of a conversion filter.
///
/// Keys follow rime's filter section names, read from the schema as
/// `<instance>/<key>` (e.g. `emoji/tips`).
#[derive(Debug, Clone)]
pub struct SimplifierOptions {
    /// Name of the `option` switch that enables this instance.
    pub option_name: String,
    /// Candidate type recorded on the shadow (`simplified`, `emoji`).
    pub type_label: String,
    pub tips: TipsLevel,
    pub show_in_comment: bool,
    pub inherit_comment: bool,
    pub random: bool,
    /// Only apply to segments carrying one of these tags; empty means all.
    pub tags: Vec<String>,
    /// Candidate types that are never converted.
    pub excluded_types: Vec<String>,
}

impl Default for SimplifierOptions {
    fn default() -> Self {
        SimplifierOptions {
            option_name: "simplification".to_string(),
            type_label: "simplified".to_string(),
            tips: TipsLevel::None,
            show_in_comment: false,
            // librime inherits the source candidate's comment by default;
            // rime-ice turns this off for the emoji instance.
            inherit_comment: true,
            random: false,
            tags: Vec::new(),
            excluded_types: Vec::new(),
        }
    }
}

impl SimplifierOptions {
    /// Read `<instance>/<key>` values out of a schema.
    ///
    /// The engine translates `simplifier:` / `emoji:` config sections into
    /// flat schema entries, the same way punctuation settings are passed.
    pub fn from_schema(schema: Option<&Schema>, instance: &str, defaults: Self) -> Self {
        let Some(schema) = schema else {
            return defaults;
        };
        let get = |key: &str| schema.get(&format!("{instance}/{key}"));
        let list = |key: &str| {
            get(key)
                .map(|value| {
                    value
                        .split_whitespace()
                        .map(str::to_string)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        };
        let flag = |key: &str, default: bool| {
            get(key)
                .map(|value| matches!(value.trim(), "true" | "1" | "yes"))
                .unwrap_or(default)
        };

        SimplifierOptions {
            option_name: get("option_name")
                .map(str::to_string)
                .unwrap_or(defaults.option_name),
            type_label: get("type")
                .map(str::to_string)
                .unwrap_or(defaults.type_label),
            tips: get("tips").map(TipsLevel::parse).unwrap_or(defaults.tips),
            show_in_comment: flag("show_in_comment", defaults.show_in_comment),
            inherit_comment: flag("inherit_comment", defaults.inherit_comment),
            random: flag("random", defaults.random),
            tags: get("tags").map(|_| list("tags")).unwrap_or(defaults.tags),
            excluded_types: get("excluded_types")
                .map(|_| list("excluded_types"))
                .unwrap_or(defaults.excluded_types),
        }
    }
}

/// The settings + tables needed to convert one candidate.
///
/// Kept separate from [`Simplifier`] so that the translation wrapper can own a
/// cheap clone; `Filter::apply` only receives `&self` and cannot hand out an
/// `Arc` to its filter.
#[derive(Debug, Clone)]
pub struct Converter {
    opencc: Arc<Opencc>,
    type_label: String,
    tips: TipsLevel,
    show_in_comment: bool,
    inherit_comment: bool,
    comment_formatter: Arc<Projection>,
    random: bool,
    excluded_types: Vec<String>,
}

impl Converter {
    /// Convert one candidate into one or more candidates.
    ///
    /// Returns `false` when the candidate should be passed through unchanged
    /// (no table entry, or an excluded type), matching librime.
    pub fn convert(&self, original: &Arc<Candidate>, result: &mut Vec<Arc<Candidate>>) -> bool {
        if self
            .excluded_types
            .iter()
            .any(|kind| kind == &original.r#type)
        {
            return false;
        }

        let forms = if self.random {
            vec![self.opencc.random_convert_text(&original.text)]
        } else {
            self.opencc.convert_word(&original.text)
        };
        if forms.is_empty() {
            return false;
        }

        for form in forms {
            if form == original.text {
                result.push(Arc::clone(original));
            } else {
                self.push_shadow(original, &form, result);
            }
        }
        true
    }

    fn push_shadow(
        &self,
        original: &Arc<Candidate>,
        converted: &str,
        result: &mut Vec<Arc<Candidate>>,
    ) {
        let length = original.text.chars().count();
        let show_tips =
            (self.tips == TipsLevel::Char && length == 1) || self.tips == TipsLevel::All;

        let (text, tips) = if self.show_in_comment {
            // Keep the original as the candidate, show the conversion as a hint.
            let mut tips_str = converted.to_string();
            if show_tips {
                self.comment_formatter.apply_string(&mut tips_str);
                (original.text.clone(), tips_str)
            } else {
                (original.text.clone(), String::new())
            }
        } else if show_tips {
            let mut tips_str = original.text.clone();
            let modified = self.comment_formatter.apply_string(&mut tips_str);
            let tips_str = if modified {
                tips_str
            } else {
                format!("{QUOTE_LEFT}{}{QUOTE_RIGHT}", original.text)
            };
            (converted.to_string(), tips_str)
        } else {
            (converted.to_string(), String::new())
        };

        result.push(ShadowCandidate::new(
            original,
            &self.type_label,
            &text,
            &tips,
            self.inherit_comment,
        ));
    }
}

#[derive(Debug)]
pub struct Simplifier {
    ticket: Ticket,
    options: SimplifierOptions,
    converter: Option<Converter>,
}

impl Simplifier {
    /// A filter without tables; used by the registry.
    pub fn new(ticket: Ticket, opencc: Option<Opencc>) -> Self {
        Self::with_options(ticket, opencc.map(Arc::new), SimplifierOptions::default())
    }

    pub fn from_shared(ticket: Ticket, opencc: Option<Arc<Opencc>>) -> Self {
        Self::with_options(ticket, opencc, SimplifierOptions::default())
    }

    pub fn with_options(
        ticket: Ticket,
        opencc: Option<Arc<Opencc>>,
        options: SimplifierOptions,
    ) -> Self {
        let converter = opencc.map(|opencc| Converter {
            opencc,
            type_label: options.type_label.clone(),
            tips: options.tips,
            show_in_comment: options.show_in_comment,
            inherit_comment: options.inherit_comment,
            comment_formatter: Arc::new(Projection::new()),
            random: options.random,
            excluded_types: options.excluded_types.clone(),
        });
        Simplifier {
            ticket,
            options,
            converter,
        }
    }

    pub fn options(&self) -> &SimplifierOptions {
        &self.options
    }

    /// Convert one candidate, pushing the result onto `result`.
    pub fn convert(&self, original: &Arc<Candidate>, result: &mut Vec<Arc<Candidate>>) -> bool {
        match &self.converter {
            Some(converter) => converter.convert(original, result),
            None => false,
        }
    }

    /// Check if the conversion option is enabled.
    pub fn is_enabled(&self, ctx: &Context) -> bool {
        ctx.get_option(&self.options.option_name)
    }
}

impl Filter for Simplifier {
    fn apply(
        &self,
        translation: Box<dyn Translation>,
        _candidates: &CandidateList,
    ) -> Box<dyn Translation> {
        translation
    }

    fn apply_with_env(
        &self,
        translation: Box<dyn Translation>,
        _candidates: &CandidateList,
        env: &FilterEnv,
    ) -> Box<dyn Translation> {
        let Some(converter) = self.converter.clone() else {
            return translation;
        };
        if !env.option(&self.options.option_name) {
            return translation;
        }
        Box::new(ConvertedTranslation::new(translation, converter))
    }

    fn applies_to_segment(&self, segment: &Segment) -> bool {
        self.options.tags.is_empty() || segment.has_any_tag_in(&self.options.tags)
    }
}

/// Lazily converts the candidates of the wrapped translation.
///
/// Mirrors librime's `SimplifiedTranslation`: the source is pulled one
/// candidate at a time, so the cost is proportional to how many candidates the
/// menu actually materialises.
#[derive(Debug)]
struct ConvertedTranslation {
    source: parking_lot::Mutex<Box<dyn Translation>>,
    converter: Converter,
    /// Converted-but-not-yet-returned candidates. `peek` takes `&self`, so the
    /// buffer needs interior mutability.
    pending: parking_lot::Mutex<VecDeque<Arc<Candidate>>>,
}

impl ConvertedTranslation {
    fn new(source: Box<dyn Translation>, converter: Converter) -> Self {
        ConvertedTranslation {
            source: parking_lot::Mutex::new(source),
            converter,
            pending: parking_lot::Mutex::new(VecDeque::new()),
        }
    }

    fn fill(&self) {
        let mut pending = self.pending.lock();
        if !pending.is_empty() {
            return;
        }
        let mut source = self.source.lock();
        while pending.is_empty() {
            let Some(original) = source.take() else {
                return;
            };
            let mut result = Vec::new();
            if !self.converter.convert(&original, &mut result) {
                result.push(original);
            }
            pending.extend(result);
        }
    }
}

impl Translation for ConvertedTranslation {
    fn next(&mut self) -> bool {
        self.pending.get_mut().pop_front();
        self.fill();
        !self.pending.get_mut().is_empty()
    }

    fn peek(&self) -> Option<Arc<Candidate>> {
        self.fill();
        self.pending.lock().front().cloned()
    }

    fn compare(&self, other: &dyn Translation, _candidates: &CandidateList) -> i32 {
        match (self.peek(), other.peek()) {
            (Some(a), Some(b)) => match a.quality.partial_cmp(&b.quality) {
                Some(std::cmp::Ordering::Less) => 1,
                Some(std::cmp::Ordering::Greater) => -1,
                _ => 0,
            },
            (Some(_), None) => -1,
            (None, Some(_)) => 1,
            (None, None) => 0,
        }
    }

    fn exhausted(&self) -> bool {
        self.pending.lock().is_empty() && self.source.lock().exhausted()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::candidate::Candidate;
    use crate::translation::FifoTranslation;

    /// Each test gets its own data directory: tests run in parallel and a
    /// shared path would be removed by whichever test starts second.
    fn emoji_converter(name: &str) -> Converter {
        let dir =
            std::env::temp_dir().join(format!("yunshu-simplifier-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("emoji.txt"), "你好\t你好 👋\n").unwrap();
        let opencc = Arc::new(Opencc::for_preset(&dir, "emoji"));
        Converter {
            opencc,
            type_label: "emoji".to_string(),
            tips: TipsLevel::None,
            show_in_comment: false,
            inherit_comment: false,
            comment_formatter: Arc::new(Projection::new()),
            random: false,
            excluded_types: Vec::new(),
        }
    }

    fn source(texts: &[&str]) -> Box<dyn Translation> {
        let mut fifo = FifoTranslation::new();
        for text in texts {
            fifo.append(Arc::new(Candidate::new_simple("abc", 0, 5, text, "", "")));
        }
        Box::new(fifo)
    }

    #[test]
    fn converted_candidates_follow_the_original() {
        let converter = emoji_converter("follow");
        let mut translation = ConvertedTranslation::new(source(&["你好", "拟好"]), converter);

        let mut texts = Vec::new();
        while let Some(candidate) = translation.take() {
            texts.push(candidate.text.clone());
        }
        // The table maps 你好 -> [你好, 👋], so the emoji becomes a separate
        // candidate right after the word, exactly like librime.
        assert_eq!(texts, vec!["你好", "👋", "拟好"]);
    }

    #[test]
    fn empty_table_passes_candidates_through() {
        let mut converter = emoji_converter("empty");
        converter.opencc = Arc::new(Opencc::default());
        let mut translation = ConvertedTranslation::new(source(&["你好"]), converter);

        let mut texts = Vec::new();
        while let Some(candidate) = translation.take() {
            texts.push(candidate.text.clone());
        }
        assert_eq!(texts, vec!["你好"]);
    }

    #[test]
    fn tips_are_attached_as_comment() {
        let mut converter = emoji_converter("tips");
        converter.tips = TipsLevel::All;
        let mut result = Vec::new();
        let original = Arc::new(Candidate::new_simple("abc", 0, 5, "你好", "", ""));
        assert!(converter.convert(&original, &mut result));
        // The table lists 你好 👋: the original form keeps the original
        // candidate, the emoji becomes its own shadow candidate.
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].text, "你好");
        assert_eq!(result[1].text, "👋");
        assert_eq!(result[1].comment, "〔你好〕");
        assert_eq!(result[1].r#type, "emoji");
    }

    #[test]
    fn excluded_types_are_not_converted() {
        let mut converter = emoji_converter("excluded");
        converter.excluded_types = vec!["punct".to_string()];
        let mut result = Vec::new();
        let punct = Arc::new(Candidate::new_simple("punct", 0, 1, "你好", "", ""));
        assert!(!converter.convert(&punct, &mut result));
        assert!(result.is_empty());
    }

    #[test]
    fn schema_options_are_read_per_instance() {
        let mut schema = Schema::new("test");
        schema.set("emoji/option_name", "emoji");
        schema.set("emoji/tips", "all");
        schema.set("emoji/inherit_comment", "true");
        schema.set("simplifier/option_name", "simplification");
        schema.set("simplifier/inherit_comment", "false");

        let emoji =
            SimplifierOptions::from_schema(Some(&schema), "emoji", SimplifierOptions::default());
        assert_eq!(emoji.option_name, "emoji");
        assert_eq!(emoji.tips, TipsLevel::All);
        assert!(emoji.inherit_comment);

        let simplifier = SimplifierOptions::from_schema(
            Some(&schema),
            "simplifier",
            SimplifierOptions::default(),
        );
        assert_eq!(simplifier.option_name, "simplification");
        assert_eq!(simplifier.tips, TipsLevel::None);
        assert!(
            !simplifier.inherit_comment,
            "per-instance value, not emoji's"
        );
    }
}
