//! Punctuator: punctuation input processor, segmentor, and translator.
//!
//! Mirrors librime's `rime/gear/punctuator.h` and `rime/gear/punctuator.cc`.
//!
//! Maps ASCII key events to configured punctuation characters based on the
//! schema's punctuator configuration. Supports full-width/half-width,
//! alternating candidates, auto-commit, and paired punctuation.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use crate::candidate::Candidate;
use crate::config::config_types::{ConfigItem, ConfigList, ConfigMap, ConfigValue};
use crate::context::Context;
use crate::key_event::KeyEvent;
use crate::key_table::get_keycode_by_name;
use crate::processor::{ProcessResult, Processor, Segmentor, Translator};
use crate::schema::Schema;
use crate::segmentation::{Segment, SegmentStatus, Segmentation};
use crate::ticket::Ticket;
use crate::translation::{FifoTranslation, Translation, UniqueTranslation};

// ── PunctConfig ───────────────────────────────────────────────────────────

/// Loaded punctuation configuration for a given shape mode.
///
/// Holds the mapping from ASCII punctuation keys to their definitions
/// (simple replacement, alternating list, auto-commit map, or paired map),
/// plus digit-separator settings.
#[derive(Debug, Clone)]
pub struct PunctConfig {
    /// Which shape was loaded ("half_shape" or "full_shape").
    shape_: String,
    /// Primary punctuation mapping: key → definition.
    mapping_: Option<ConfigMap>,
    /// Fallback symbol mapping (loaded when `load_symbols` is true).
    symbols_: Option<ConfigMap>,
    /// Characters treated as digit separators (default ".:").
    digit_separators_: String,
    /// Whether digit separators auto-commit the composition.
    digit_separator_commit_: bool,
    /// Whether space is treated as a punctuation trigger.
    use_space_: bool,
}

impl Default for PunctConfig {
    fn default() -> Self {
        PunctConfig {
            shape_: String::new(),
            mapping_: None,
            symbols_: None,
            digit_separators_: ".:".to_string(),
            digit_separator_commit_: false,
            use_space_: false,
        }
    }
}

impl PunctConfig {
    pub fn new() -> Self {
        Self::default()
    }

    // ── Accessors ──────────────────────────────────────────────────────

    pub fn has_digit_separators(&self) -> bool {
        !self.digit_separators_.is_empty()
    }

    pub fn is_digit_separator(&self, ch: char) -> bool {
        self.digit_separators_.contains(ch)
    }

    pub fn digit_separator_commit(&self) -> bool {
        self.digit_separator_commit_
    }

    pub fn use_space(&self) -> bool {
        self.use_space_
    }

    /// Returns the punctuation definition for a given ASCII key.
    /// Looks first in `mapping_`, then falls back to `symbols_`.
    pub fn get_punct_definition(&self, key: &str) -> Option<&ConfigItem> {
        if let Some(map) = &self.mapping_ {
            if let Some(item) = map.get(key) {
                return Some(item);
            }
        }
        if let Some(map) = &self.symbols_ {
            if let Some(item) = map.get(key) {
                return Some(item);
            }
        }
        None
    }

    // ── Config loading ─────────────────────────────────────────────────

    /// Load configuration from a schema.
    ///
    /// Reads the `full_shape` option from the context to choose the shape,
    /// then loads the corresponding punctuator mapping from the schema's
    /// flat config map.  If `load_symbols` is true, also loads the symbol
    /// fallback map.
    pub fn load_config(&mut self, schema: Option<&Schema>, ctx: &Context, load_symbols: bool) {
        let full_shape = ctx.get_option("full_shape");
        let shape: &str = if full_shape {
            "full_shape"
        } else {
            "half_shape"
        };

        if self.shape_ == shape && self.mapping_.is_some() {
            return;
        }
        self.shape_ = shape.to_string();

        if let Some(schema) = schema {
            let prefix = format!("punctuator/{}/", shape);
            let mut map = ConfigMap::new();

            // Scan flat config for keys matching "punctuator/{shape}/X"
            for (key, value) in &schema.config {
                if let Some(suffix) = key.as_str().strip_prefix(prefix.as_str()) {
                    if !suffix.is_empty() && !suffix.contains('/') {
                        map.set(suffix, ConfigItem::Scalar(ConfigValue::from_str(value)));
                    }
                }
            }

            if !map.empty() {
                self.mapping_ = Some(map);
            }

            if load_symbols {
                let sym_prefix: &str = "punctuator/symbols/";
                let mut sym_map = ConfigMap::new();
                for (key, value) in &schema.config {
                    if let Some(suffix) = key.as_str().strip_prefix(sym_prefix) {
                        if !suffix.is_empty() && !suffix.contains('/') {
                            sym_map.set(suffix, ConfigItem::Scalar(ConfigValue::from_str(value)));
                        }
                    }
                }
                if !sym_map.empty() {
                    self.symbols_ = Some(sym_map);
                }
            }

            // digit_separators
            if let Some(v) = schema.get("punctuator/digit_separators") {
                self.digit_separators_ = v.to_string();
            }
            // digit_separator_action
            if let Some(v) = schema.get("punctuator/digit_separator_action") {
                self.digit_separator_commit_ = v == "commit";
            }
            // use_space
            if let Some(v) = schema.get("punctuator/use_space") {
                self.use_space_ = v == "true" || v == "True" || v == "1";
            }
        }
    }

    /// Load the shape mapping and the symbol triggers from a data-driven
    /// [`PunctTable`](crate::gear::PunctTable) instead of the schema strings.
    pub fn load_table(&mut self, table: &crate::gear::PunctTable, full_shape: bool) {
        let mut mapping = ConfigMap::new();
        for (key, punctuation) in table.shape(full_shape) {
            mapping.set(key, punctuation.to_config_item());
        }
        if !mapping.empty() {
            self.mapping_ = Some(mapping);
        }
        self.shape_ = if full_shape {
            "full_shape"
        } else {
            "half_shape"
        }
        .to_string();

        let mut symbols = ConfigMap::new();
        for (trigger, candidates) in &table.symbols {
            let mut list = ConfigList::new();
            for candidate in candidates {
                list.append(ConfigItem::Scalar(ConfigValue::from_str(candidate)));
            }
            symbols.set(trigger, ConfigItem::List(list));
        }
        if !symbols.empty() {
            self.symbols_ = Some(symbols);
        }
    }

    /// Inject a mapping directly (useful for testing).
    pub fn set_mapping(&mut self, map: ConfigMap) {
        self.mapping_ = Some(map);
    }

    /// Inject symbols directly.
    pub fn set_symbols(&mut self, syms: ConfigMap) {
        self.symbols_ = Some(syms);
    }

    /// Set digit separators.
    pub fn set_digit_separators(&mut self, s: &str) {
        self.digit_separators_ = s.to_string();
    }

    /// Set digit separator commit flag.
    pub fn set_digit_separator_commit(&mut self, commit: bool) {
        self.digit_separator_commit_ = commit;
    }

    /// Set use_space flag.
    pub fn set_use_space(&mut self, v: bool) {
        self.use_space_ = v;
    }

    /// Set the shape (for testing).
    pub fn set_shape(&mut self, shape: &str) {
        self.shape_ = shape.to_string();
    }
}

// ── Helpers ────────────────────────────────────────────────────────────────

/// Check whether the current segment has already been translated as a punct.
fn punctuation_is_translated(ctx: &Context, tag: &str) -> bool {
    let comp = &ctx.composition;
    if comp.is_empty() {
        return false;
    }
    let segments = comp.segments().segments();
    let last = match segments.last() {
        Some(s) => s,
        None => return false,
    };
    if !last.has_tag(tag) {
        return false;
    }
    match last.get_selected_candidate() {
        Some(cand) => cand.r#type == "punct",
        None => false,
    }
}

/// Check whether the last committed text ends with a digit.
fn ends_with_digit(text: &str) -> bool {
    text.chars().last().map_or(false, |c| c.is_ascii_digit())
}

/// Check whether the current input position follows a number in the commit history.
fn is_after_number(ctx: &Context) -> bool {
    let history = &ctx.commit_history;
    if history.is_empty() {
        return false;
    }
    let last = match history.last() {
        Some(r) => r,
        None => return false,
    };
    ends_with_digit(&last.text)
        && (last.r#type == "thru" || last.r#type == "raw" || last.r#type == "commit")
}

/// Check if we are currently after a digit-separator segment.
fn is_after_digit_separator(ctx: &Context) -> bool {
    let comp = &ctx.composition;
    if comp.is_empty() {
        return false;
    }
    let segments = comp.segments().segments();
    if segments.is_empty() {
        return false;
    }
    let first = &segments[0];
    first.has_tag("punct_number") && first.length == ctx.input.len()
}

// ── CreatePunctCandidate ──────────────────────────────────────────────────

/// Create a `SimpleCandidate` for a punctuation segment.
///
/// Determines whether the punctuation is half-width or full-width for
/// the comment label (〔半角〕 / 〔全角〕).
fn create_punct_candidate(punct: &str, segment: &Segment) -> Arc<Candidate> {
    const HALF_SHAPE: &str = "\u{3014}\u{534A}\u{89D2}\u{3015}"; // 〔半角〕
    const FULL_SHAPE: &str = "\u{3014}\u{5168}\u{89D2}\u{3015}"; // 〔全角〕

    let mut is_half_shape = false;
    let mut is_full_shape = false;

    let mut chars = punct.chars();
    if let Some(ch) = chars.next() {
        if chars.next().is_none() {
            // length == 1 unicode character
            let cu = ch as u32;
            let is_ascii = cu >= 0x20 && cu < 0x7F;
            let is_ideographic_space = ch == '\u{3000}';
            let is_full_shape_ascii = cu >= 0xFF01 && cu <= 0xFF5E;
            let is_kana = (cu >= 0x30A1 && cu <= 0x30FC)
                || ch == '\u{3001}'
                || ch == '\u{3002}'
                || ch == '\u{300C}'
                || ch == '\u{300D}'
                || ch == '\u{309B}'
                || ch == '\u{309C}';
            let is_half_shape_kana = cu >= 0xFF61 && cu <= 0xFF9F;
            let is_hangul = cu >= 0x3131 && cu <= 0x3164;
            let is_half_shape_hangul = cu >= 0xFFA0 && cu <= 0xFFDC;
            let is_full_shape_narrow_symbol =
                ch == '\u{FF5F}' || ch == '\u{FF60}' || (cu >= 0xFFE0 && cu <= 0xFFE6);
            let is_narrow_symbol = ch == '\u{00A2}'
                || ch == '\u{00A3}'
                || ch == '\u{00A5}'
                || ch == '\u{00A6}'
                || ch == '\u{00AC}'
                || ch == '\u{00AF}'
                || ch == '\u{2985}'
                || ch == '\u{2986}';
            let is_half_shape_wide_symbol = cu >= 0xFFE8 && cu <= 0xFFEE;
            let is_wide_symbol = (cu >= 0x2190 && cu <= 0x2193)
                || ch == '\u{2502}'
                || ch == '\u{25A0}'
                || ch == '\u{25CB}';

            is_half_shape = is_ascii
                || is_half_shape_kana
                || is_half_shape_hangul
                || is_narrow_symbol
                || is_half_shape_wide_symbol;
            is_full_shape = is_ideographic_space
                || is_full_shape_ascii
                || is_kana
                || is_hangul
                || is_full_shape_narrow_symbol
                || is_wide_symbol;
        }
    }

    let one_key = segment.end - segment.start == 1;
    let comment: &str = if is_half_shape {
        HALF_SHAPE
    } else if is_full_shape {
        FULL_SHAPE
    } else {
        ""
    };
    let preedit: &str = if one_key { punct } else { "" };

    let mut candidate =
        Candidate::new_simple("punct", segment.start, segment.end, punct, comment, preedit);
    // A symbol trigger (`vfh`) was asked for explicitly; it must not compete
    // with whatever pinyin reading those letters also have.
    candidate.quality = 99.0;

    Arc::new(candidate)
}

// ── Punctuator (Processor) ────────────────────────────────────────────────

/// Punctuator: a `Processor` that intercepts ASCII punctuation keys
/// and converts them to the configured punctuation characters.
#[derive(Debug)]
pub struct Punctuator {
    ticket: Ticket,
    config_: PunctConfig,
    /// Tracks which candidate to use for paired punctuation (0 or 1).
    oddness_: parking_lot::RwLock<HashMap<String, i32>>,
}

impl Punctuator {
    pub fn new(ticket: Ticket) -> Self {
        let mut p = Punctuator {
            ticket,
            config_: PunctConfig::new(),
            oddness_: parking_lot::RwLock::new(HashMap::new()),
        };
        // Load initial config.
        let ctx = Context::new();
        let schema: Option<&Schema> = unsafe { p.ticket.try_schema() };
        p.config_.load_config(schema, &ctx, false);

        if let Some(s) = schema {
            if let Some(v) = s.get("punctuator/use_space") {
                p.config_
                    .set_use_space(v == "true" || v == "True" || v == "1");
            }
        }
        p
    }

    /// Reload config from the ticket's schema (called before processing when shape may change).
    fn sync_config(&self, ctx: &Context) {
        // PunctConfig::load_config is idempotent — only reloads when shape changes.
        // We use RefCell for interior mutability on config_.
        // Actually config_ load happens via a private path. For now, config sync
        // is done by the segmentor/translator on their own copies.
        // Punctuator's config is loaded once and re-synced in process_key_event
        // via a mutable path. Since process_key_event takes &self, we skip here.
        let _ = ctx;
    }

    // ── Private helpers ────────────────────────────────────────────────

    fn convert_digit_separator(&self, ch: char, ctx: &mut Context) -> bool {
        if !self.config_.is_digit_separator(ch) {
            return false;
        }
        if ctx.composition.is_empty() && is_after_number(ctx) {
            ctx.push_input(ch);
            if punctuation_is_translated(ctx, "punct_number") {
                if self.config_.digit_separator_commit() {
                    ctx.commit();
                } else {
                    ctx.composition.segments_mut().forward();
                }
            }
            return true;
        }
        false
    }

    fn reconvert_digit_separator_as_punct(&self, key: &str, ctx: &mut Context) -> bool {
        if !self.config_.has_digit_separators() {
            return false;
        }
        if ctx.input != key {
            return false;
        }
        if !ctx.composition.is_empty() {
            // Check if first segment is punct_number — clone needed data first
            let needs_reconvert = {
                let segments = ctx.composition.segments().segments();
                if let Some(first) = segments.first() {
                    first.has_tag("punct_number")
                } else {
                    false
                }
            };

            if needs_reconvert {
                let segs = ctx.composition.segments_mut();
                if let Some(seg) = segs.get_mut(0) {
                    seg.tags.remove("punct_number");
                    seg.tags.insert("punct".to_string());
                    seg.status = SegmentStatus::Void;
                }
                ctx.reopen_previous_segment();
                return true;
            }
        }
        false
    }

    fn alternate_punct(&self, key: &str, definition: &ConfigItem, ctx: &mut Context) -> bool {
        if !matches!(definition, ConfigItem::List(_)) {
            return false;
        }
        if ctx.composition.is_empty() {
            return false;
        }

        // Gather needed data from immutable borrow
        let (should_alternate, last_idx, selected_index, has_menu) = {
            let segs = ctx.composition.segments().segments();
            if segs.is_empty() {
                return false;
            }
            let last_idx = segs.len() - 1;
            let segment = &segs[last_idx];
            if segment.status > SegmentStatus::Void
                && segment.has_tag("punct")
                && key == &ctx.input[segment.start..segment.end]
            {
                (
                    true,
                    last_idx,
                    segment.selected_index,
                    segment.menu.is_some(),
                )
            } else {
                return false;
            }
        };

        if !has_menu {
            return false;
        }

        // Now mutate
        let segs_mut = ctx.composition.segments_mut();
        let segment = match segs_mut.get_mut(last_idx) {
            Some(s) => s,
            None => return false,
        };

        if let Some(menu_ref) = &segment.menu {
            let mut menu = menu_ref.write();
            if menu.prepare(selected_index + 2) == 0 {
                return false;
            }
            segment.selected_index = (segment.selected_index + 1) % menu.candidate_count();
            segment.status = SegmentStatus::Guess;
            return true;
        }
        false
    }

    fn confirm_unique_punct(&self, definition: &ConfigItem, ctx: &mut Context) -> bool {
        if !matches!(definition, ConfigItem::Scalar(_)) {
            return false;
        }
        ctx.confirm_current_selection();
        true
    }

    fn auto_commit_punct(&self, definition: &ConfigItem, ctx: &mut Context) -> bool {
        if let ConfigItem::Map(map) = definition {
            if map.has_key("commit") {
                ctx.commit();
                return true;
            }
        }
        false
    }

    fn pair_punct(&self, key: &str, definition: &ConfigItem, ctx: &mut Context) -> bool {
        if let ConfigItem::Map(map) = definition {
            if !map.has_key("pair") {
                return false;
            }
        } else {
            return false;
        }

        if ctx.composition.is_empty() {
            return false;
        }

        // Gather data from immutable borrow
        let (should_pair, last_idx, has_menu) = {
            let segs = ctx.composition.segments().segments();
            if segs.is_empty() {
                return false;
            }
            let last_idx = segs.len() - 1;
            let segment = &segs[last_idx];
            if segment.status > SegmentStatus::Void && segment.has_tag("punct") {
                (true, last_idx, segment.menu.is_some())
            } else {
                return false;
            }
        };
        let _ = should_pair;

        if !has_menu {
            return false;
        }

        // Mutate segment.selected_index (scoped so borrow ends)
        let oddness_val = {
            let segs_mut = ctx.composition.segments_mut();
            let segment = match segs_mut.get_mut(last_idx) {
                Some(s) => s,
                None => return false,
            };

            if let Some(menu_ref) = &segment.menu {
                let mut menu = menu_ref.write();
                if menu.prepare(2) < 2 {
                    return false;
                }
                let mut oddness_map = self.oddness_.write();
                let oddness = oddness_map.get(key).copied().unwrap_or(0);
                segment.selected_index = (segment.selected_index + oddness as usize) % 2;
                let new_oddness = 1 - oddness;
                drop(oddness_map);
                drop(menu);
                new_oddness
            } else {
                return false;
            }
        };
        // Now segs_mut is dropped, safe to mutably borrow ctx again

        self.oddness_.write().insert(key.to_string(), oddness_val);
        ctx.confirm_current_selection();
        true
    }
}

impl Processor for Punctuator {
    fn process_key_event(&self, key_event: &KeyEvent, ctx: &mut Context) -> ProcessResult {
        if key_event.release() || key_event.ctrl() || key_event.alt() || key_event.super_() {
            return ProcessResult::Noop;
        }

        let ch = key_event.keycode;
        if ch < 0x20 || ch >= 0x7f {
            return ProcessResult::Noop;
        }

        if ctx.get_option("ascii_punct") {
            return ProcessResult::Noop;
        }

        // rime-ice binds `-` and `=` to page up / down while the menu is open
        // (`key_binder: { when: has_menu, accept: minus, send: Page_Up }`).
        // Leave them to the selector instead of committing punctuation.
        if ctx.has_menu() && matches!(ch, 0x2d /* - */ | 0x3d /* = */) {
            return ProcessResult::Noop;
        }

        // Handle digit/space after digit separator
        if let Some(c) = char::from_u32(ch) {
            if (c.is_ascii_digit() || ch == get_keycode_by_name("space"))
                && is_after_digit_separator(ctx)
            {
                let s = {
                    let segs = ctx.composition.segments().segments();
                    let first = segs
                        .first()
                        .map(|s| {
                            let start = s.start;
                            let end = s.end;
                            ctx.input[start..end].to_string()
                        })
                        .unwrap_or_default();
                    format!("{}{}", first, c)
                };
                ctx.abort_composition();
                ctx.push_input_str(&s);
                ctx.commit();
                return ProcessResult::Accepted;
            }
        }

        // Space handling
        if !self.config_.use_space() && ch == get_keycode_by_name("space") && ctx.is_composing() {
            return ProcessResult::Noop;
        }

        if let Some(c) = char::from_u32(ch) {
            if self.convert_digit_separator(c, ctx) {
                return ProcessResult::Accepted;
            }
        }

        let key = match char::from_u32(ch) {
            Some(c) => c.to_string(),
            None => return ProcessResult::Noop,
        };

        let definition = match self.config_.get_punct_definition(&key) {
            Some(d) => d.clone(),
            None => return ProcessResult::Noop,
        };

        // AlternatePunct is checked first
        if self.alternate_punct(&key, &definition, ctx) {
            return ProcessResult::Accepted;
        }

        let pushed = self.reconvert_digit_separator_as_punct(&key, ctx)
            || ctx.push_input(char::from_u32(ch).unwrap_or(' '));

        if pushed {
            if punctuation_is_translated(ctx, "punct") {
                if !self.confirm_unique_punct(&definition, ctx)
                    && !self.auto_commit_punct(&definition, ctx)
                {
                    let _ = self.pair_punct(&key, &definition, ctx);
                }
            }
        }

        ProcessResult::Accepted
    }
}

// ── PunctSegmentor ─────────────────────────────────────────────────────────

/// PunctSegmentor: a `Segmentor` that identifies punctuation segments
/// in the input string.
#[derive(Debug)]
pub struct PunctSegmentor {
    ticket: Ticket,
    config_: PunctConfig,
}

impl PunctSegmentor {
    pub fn new(ticket: Ticket) -> Self {
        let mut s = PunctSegmentor {
            ticket,
            config_: PunctConfig::new(),
        };
        let ctx = Context::new();
        let schema: Option<&Schema> = unsafe { s.ticket.try_schema() };
        s.config_.load_config(schema, &ctx, false);
        s
    }
}

impl Segmentor for PunctSegmentor {
    fn proceed(&self, segmentation: &mut Segmentation) -> bool {
        let input = segmentation.input().to_string();
        let k = segmentation.get_current_start_position();
        if k >= input.len() {
            return false;
        }

        let ch = input.as_bytes()[k] as char;
        if (ch as u32) < 0x20 || (ch as u32) >= 0x7f {
            return true; // not a printable ASCII — let others handle
        }

        let key = ch.to_string();
        let punct_definition = self.config_.get_punct_definition(&key);
        if punct_definition.is_none() {
            return true; // not a configured punctuation — let others handle
        }

        let mut segment = Segment::new(k, k + 1);

        // Check for digit separator + space pattern.
        // Note: in librime, the segmentor accesses engine_->context() for is_after_number.
        // Since Segmentor::proceed doesn't receive a Context, we skip the
        // is_after_number check here (the Processor path handles it).
        if k == 0 && self.config_.is_digit_separator(ch) {
            if input.len() > k + 1 && input.as_bytes()[k + 1] as u32 == get_keycode_by_name("space")
            {
                segment.end += 1;
            }
            segment.tags.insert("punct_number".to_string());
        } else {
            segment.tags.insert("punct".to_string());
        }

        segmentation.add_segment(segment);

        false // exclusive — don't let other segmentors handle this position
    }
}

// ── PunctTranslator ────────────────────────────────────────────────────────

/// PunctTranslator: a `Translator` that produces punctuation candidates
/// for segments tagged "punct" or "punct_number".
#[derive(Debug)]
pub struct PunctTranslator {
    ticket: Ticket,
    config_: PunctConfig,
}

impl PunctTranslator {
    /// Build the translator with the loaded punctuation and symbol tables.
    pub fn with_table(ticket: Ticket, table: &crate::gear::PunctTable) -> Self {
        let mut translator = Self::new(ticket);
        translator.config_.load_table(table, false);
        translator
    }

    pub fn new(ticket: Ticket) -> Self {
        let mut t = PunctTranslator {
            ticket,
            config_: PunctConfig::new(),
        };
        let ctx = Context::new();
        let schema: Option<&Schema> = unsafe { t.ticket.try_schema() };
        t.config_.load_config(schema, &ctx, true);
        t
    }

    fn translate_unique_punct(
        &self,
        _key: &str,
        segment: &Segment,
        definition: &ConfigValue,
    ) -> Option<Box<dyn Translation>> {
        Some(Box::new(UniqueTranslation::new(create_punct_candidate(
            definition.str(),
            segment,
        ))))
    }

    fn translate_alternating_punct(
        &self,
        key: &str,
        segment: &Segment,
        definition: &ConfigList,
    ) -> Option<Box<dyn Translation>> {
        let mut translation = FifoTranslation::new();
        for i in 0..definition.size() {
            match definition.get_value_at(i) {
                Some(value) => {
                    translation.append(create_punct_candidate(value.str(), segment));
                }
                None => {
                    // LOG(WARNING) invalid alternating punct at index {i} for '{key}'
                    let _ = key;
                    continue;
                }
            }
        }
        if translation.is_empty() {
            return None;
        }
        Some(Box::new(translation))
    }

    fn translate_auto_commit_punct(
        &self,
        key: &str,
        segment: &Segment,
        definition: &ConfigMap,
    ) -> Option<Box<dyn Translation>> {
        if !definition.has_key("commit") {
            return None;
        }
        match definition.get_value("commit") {
            Some(value) => Some(Box::new(UniqueTranslation::new(create_punct_candidate(
                value.str(),
                segment,
            )))),
            None => {
                let _ = key;
                None
            }
        }
    }

    fn translate_paired_punct(
        &self,
        key: &str,
        segment: &Segment,
        definition: &ConfigMap,
    ) -> Option<Box<dyn Translation>> {
        if !definition.has_key("pair") {
            return None;
        }
        let pair_item = definition.get("pair")?;
        if let ConfigItem::List(list) = pair_item {
            if list.size() != 2 {
                return None;
            }
            let mut translation = FifoTranslation::new();
            for i in 0..list.size() {
                match list.get_value_at(i) {
                    Some(value) => {
                        translation.append(create_punct_candidate(value.str(), segment));
                    }
                    None => {
                        let _ = key;
                        continue;
                    }
                }
            }
            if translation.size() != 2 {
                return None;
            }
            Some(Box::new(translation))
        } else {
            let _ = key;
            None
        }
    }
}

impl Translator for PunctTranslator {
    fn query(&self, input: &str, segment: &Segment) -> Option<Box<dyn Translation>> {
        if segment.has_tag("punct_number") {
            if !input.is_empty() {
                let punct = input.to_string();
                return Some(Box::new(UniqueTranslation::new(create_punct_candidate(
                    &punct, segment,
                ))));
            }
            return None;
        }

        if !segment.has_tag("punct") {
            return None;
        }

        let definition = self.config_.get_punct_definition(input)?;

        // Try each translation strategy in order
        if let ConfigItem::Scalar(value) = definition {
            if let Some(t) = self.translate_unique_punct(input, segment, value) {
                return Some(t);
            }
        }
        if let ConfigItem::List(list) = definition {
            if let Some(t) = self.translate_alternating_punct(input, segment, list) {
                return Some(t);
            }
        }
        if let ConfigItem::Map(map) = definition {
            if let Some(t) = self.translate_auto_commit_punct(input, segment, map) {
                return Some(t);
            }
            if let Some(t) = self.translate_paired_punct(input, segment, map) {
                return Some(t);
            }
        }

        None
    }
}

// ── Convenience constructors for config building ──────────────────────────

/// Build a simple ConfigMap from a list of (key, replacement_string) pairs.
/// Each value becomes a `ConfigItem::Scalar`.
pub fn make_simple_mapping(entries: &[(&str, &str)]) -> ConfigMap {
    let mut map = ConfigMap::new();
    for &(key, val) in entries {
        map.set(key, ConfigItem::Scalar(ConfigValue::from_str(val)));
    }
    map
}

/// Build an alternating-punct ConfigItem from a list of variants.
pub fn make_alternating_punct(variants: &[&str]) -> ConfigItem {
    let mut list = ConfigList::new();
    for &v in variants {
        list.append(ConfigItem::Scalar(ConfigValue::from_str(v)));
    }
    ConfigItem::List(list)
}

/// Build a paired-punct ConfigItem: { "pair": [open, close] }.
pub fn make_paired_punct(open: &str, close: &str) -> ConfigItem {
    let mut pair_list = ConfigList::new();
    pair_list.append(ConfigItem::Scalar(ConfigValue::from_str(open)));
    pair_list.append(ConfigItem::Scalar(ConfigValue::from_str(close)));

    let mut map = ConfigMap::new();
    map.set("pair", ConfigItem::List(pair_list));
    ConfigItem::Map(map)
}

/// Build an auto-commit punct ConfigItem: { "commit": text }.
pub fn make_auto_commit_punct(text: &str) -> ConfigItem {
    let mut map = ConfigMap::new();
    map.set("commit", ConfigItem::Scalar(ConfigValue::from_str(text)));
    ConfigItem::Map(map)
}

// ── Tests ──────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commit_history::CommitRecord;
    use crate::key_table;
    use crate::processor::ProcessResult;

    // ── Test helpers ────────────────────────────────────────────────────

    fn make_test_context() -> Context {
        Context::new()
    }

    fn make_key_event(ch: char) -> KeyEvent {
        KeyEvent::new(ch as u32, crate::key_event::Modifier::empty())
    }

    fn make_key_event_keycode(code: u32) -> KeyEvent {
        KeyEvent::new(code, crate::key_event::Modifier::empty())
    }

    // ── PunctConfig tests ───────────────────────────────────────────────

    #[test]
    fn test_punct_config_defaults() {
        let cfg = PunctConfig::new();
        assert_eq!(cfg.has_digit_separators(), true);
        assert!(cfg.is_digit_separator('.'));
        assert!(cfg.is_digit_separator(':'));
        assert!(!cfg.is_digit_separator(','));
        assert_eq!(cfg.digit_separator_commit(), false);
        assert_eq!(cfg.use_space(), false);
    }

    #[test]
    fn test_punct_config_custom_digit_separators() {
        let mut cfg = PunctConfig::new();
        cfg.set_digit_separators(".,;");
        assert!(cfg.is_digit_separator('.'));
        assert!(cfg.is_digit_separator(','));
        assert!(cfg.is_digit_separator(';'));
        assert!(!cfg.is_digit_separator(':'));
    }

    #[test]
    fn test_punct_config_digit_separator_commit() {
        let mut cfg = PunctConfig::new();
        cfg.set_digit_separator_commit(true);
        assert_eq!(cfg.digit_separator_commit(), true);
    }

    #[test]
    fn test_punct_config_get_definition_simple() {
        let mut cfg = PunctConfig::new();
        let map = make_simple_mapping(&[(",", "，"), (".", "。")]);
        cfg.set_mapping(map);

        let def = cfg.get_punct_definition(",");
        assert!(def.is_some());
        if let Some(ConfigItem::Scalar(v)) = def {
            assert_eq!(v.str(), "，");
        } else {
            panic!("expected scalar");
        }
    }

    #[test]
    fn test_punct_config_get_definition_alternating() {
        let mut cfg = PunctConfig::new();
        let mut map = ConfigMap::new();
        map.set("/", make_alternating_punct(&["、", "／"]));
        cfg.set_mapping(map);

        let def = cfg.get_punct_definition("/");
        assert!(def.is_some());
        if let Some(ConfigItem::List(list)) = def {
            assert_eq!(list.size(), 2);
            assert_eq!(list.get_value_at(0).unwrap().str(), "、");
            assert_eq!(list.get_value_at(1).unwrap().str(), "／");
        } else {
            panic!("expected list");
        }
    }

    #[test]
    fn test_punct_config_get_definition_paired() {
        let mut cfg = PunctConfig::new();
        let mut map = ConfigMap::new();
        map.set("[", make_paired_punct("『", "』"));
        cfg.set_mapping(map);

        let def = cfg.get_punct_definition("[");
        assert!(def.is_some());
        if let Some(ConfigItem::Map(m)) = def {
            assert!(m.has_key("pair"));
            let pair = m.get("pair").unwrap();
            if let ConfigItem::List(list) = pair {
                assert_eq!(list.size(), 2);
                assert_eq!(list.get_value_at(0).unwrap().str(), "『");
                assert_eq!(list.get_value_at(1).unwrap().str(), "』");
            } else {
                panic!("expected list for pair");
            }
        } else {
            panic!("expected map");
        }
    }

    #[test]
    fn test_punct_config_get_definition_auto_commit() {
        let mut cfg = PunctConfig::new();
        let mut map = ConfigMap::new();
        map.set(";", make_auto_commit_punct("；"));
        cfg.set_mapping(map);

        let def = cfg.get_punct_definition(";");
        assert!(def.is_some());
        if let Some(ConfigItem::Map(m)) = def {
            assert!(m.has_key("commit"));
            assert_eq!(m.get_value("commit").unwrap().str(), "；");
        } else {
            panic!("expected map");
        }
    }

    #[test]
    fn test_punct_config_get_definition_symbols_fallback() {
        let mut cfg = PunctConfig::new();
        let syms = make_simple_mapping(&[("!", "！")]);
        cfg.set_symbols(syms);

        let def = cfg.get_punct_definition("!");
        assert!(def.is_some());
        if let Some(ConfigItem::Scalar(v)) = def {
            assert_eq!(v.str(), "！");
        } else {
            panic!("expected scalar from symbols");
        }
    }

    #[test]
    fn test_punct_config_get_definition_none() {
        let cfg = PunctConfig::new();
        assert!(cfg.get_punct_definition("x").is_none());
    }

    #[test]
    fn test_punct_config_shape_load_with_schema() {
        let mut cfg = PunctConfig::new();
        let ctx = Context::new();
        let mut schema = Schema::new("test");
        schema.set("punctuator/half_shape/,", "，");
        schema.set("punctuator/half_shape/.", "。");

        cfg.load_config(Some(&schema), &ctx, false);
        let def = cfg.get_punct_definition(",");
        assert!(def.is_some());
        if let Some(ConfigItem::Scalar(v)) = def {
            assert_eq!(v.str(), "，");
        } else {
            panic!("expected scalar");
        }
    }

    // ── CreatePunctCandidate tests ──────────────────────────────────────

    #[test]
    fn test_create_ascii_punct_candidate() {
        let seg = Segment::new(0, 1);
        let cand = create_punct_candidate(".", &seg);
        assert_eq!(cand.text, ".");
        assert_eq!(cand.r#type, "punct");
        assert_eq!(cand.start, 0);
        assert_eq!(cand.end, 1);
        // Should be half-shape comment
        assert!(cand.comment.contains("半角"));
    }

    #[test]
    fn test_create_full_shape_punct_candidate() {
        let seg = Segment::new(0, 1);
        let cand = create_punct_candidate("\u{3000}", &seg); // ideographic space
        assert_eq!(cand.r#type, "punct");
        assert!(cand.comment.contains("全角"));
    }

    #[test]
    fn test_create_punct_candidate_multichar() {
        let seg = Segment::new(0, 2);
        let cand = create_punct_candidate("。。", &seg);
        assert_eq!(cand.r#type, "punct");
        // Multi-char punct: comment is empty (can't determine shape), preedit is empty
        assert!(cand.comment.is_empty());
        assert!(cand.preedit.is_empty());
    }

    #[test]
    fn test_create_punct_candidate_preedit_single_key() {
        let seg = Segment::new(0, 1);
        let cand = create_punct_candidate("。", &seg);
        assert_eq!(cand.preedit, "。");
    }

    // ── Punctuator ProcessKeyEvent tests ────────────────────────────────

    #[test]
    fn test_punctuator_process_key_release_noop() {
        let ticket = Ticket::null();
        let p = Punctuator::new(ticket);
        let mut ctx = make_test_context();

        let ke = KeyEvent::new(',' as u32, crate::key_event::Modifier::RELEASE);
        let result = p.process_key_event(&ke, &mut ctx);
        assert_eq!(result, ProcessResult::Noop);
    }

    #[test]
    fn test_punctuator_process_key_ctrl_noop() {
        let ticket = Ticket::null();
        let p = Punctuator::new(ticket);
        let mut ctx = make_test_context();

        let ke = KeyEvent::new(',' as u32, crate::key_event::Modifier::CONTROL);
        let result = p.process_key_event(&ke, &mut ctx);
        assert_eq!(result, ProcessResult::Noop);
    }

    #[test]
    fn test_punctuator_process_key_alt_noop() {
        let ticket = Ticket::null();
        let p = Punctuator::new(ticket);
        let mut ctx = make_test_context();

        let ke = KeyEvent::new(',' as u32, crate::key_event::Modifier::ALT);
        let result = p.process_key_event(&ke, &mut ctx);
        assert_eq!(result, ProcessResult::Noop);
    }

    #[test]
    fn test_punctuator_process_key_ascii_punct_option() {
        let ticket = Ticket::null();
        let p = Punctuator::new(ticket);
        let mut ctx = make_test_context();
        ctx.set_option("ascii_punct", true);

        let ke = make_key_event(',');
        let result = p.process_key_event(&ke, &mut ctx);
        assert_eq!(result, ProcessResult::Noop);
    }

    #[test]
    fn test_punctuator_process_key_out_of_range_noop() {
        let ticket = Ticket::null();
        let p = Punctuator::new(ticket);
        let mut ctx = make_test_context();

        // Below 0x20
        let ke = KeyEvent::new(0x01, crate::key_event::Modifier::empty());
        let result = p.process_key_event(&ke, &mut ctx);
        assert_eq!(result, ProcessResult::Noop);

        // At or above 0x7f
        let ke = KeyEvent::new(0x7f, crate::key_event::Modifier::empty());
        let result = p.process_key_event(&ke, &mut ctx);
        assert_eq!(result, ProcessResult::Noop);
    }

    #[test]
    fn test_punctuator_process_key_space_with_composing_and_no_use_space() {
        let ticket = Ticket::null();
        let p = Punctuator::new(ticket);
        let mut ctx = make_test_context();
        ctx.push_input('h');
        ctx.push_input('i');
        // ctx is composing (input is not empty)

        let ke = make_key_event_keycode(get_keycode_by_name("space"));
        let result = p.process_key_event(&ke, &mut ctx);
        assert_eq!(result, ProcessResult::Noop);
    }

    #[test]
    fn test_punctuator_process_key_space_no_composing() {
        let ticket = Ticket::null();
        let p = Punctuator::new(ticket);
        let mut ctx = make_test_context();
        // Not composing: input is empty

        let ke = make_key_event_keycode(get_keycode_by_name("space"));
        let result = p.process_key_event(&ke, &mut ctx);
        // No definition for space → Noop
        assert_eq!(result, ProcessResult::Noop);
    }

    #[test]
    fn test_punctuator_process_key_no_definition_noop() {
        let ticket = Ticket::null();
        let p = Punctuator::new(ticket);
        let mut ctx = make_test_context();

        // 'x' has no punctuation definition
        let ke = make_key_event('x');
        let result = p.process_key_event(&ke, &mut ctx);
        assert_eq!(result, ProcessResult::Noop);
    }

    #[test]
    fn test_convert_digit_separator_no_separator() {
        let ticket = Ticket::null();
        let p = Punctuator::new(ticket);
        let mut ctx = make_test_context();
        // 'x' is not a digit separator
        assert!(!p.convert_digit_separator('x', &mut ctx));
    }

    #[test]
    fn test_reconvert_digit_separator_no_separators_configured() {
        let ticket = Ticket::null();
        let p = {
            let mut pun = Punctuator::new(ticket);
            pun.config_.set_digit_separators("");
            pun
        };

        let mut ctx = make_test_context();
        assert!(!p.config_.has_digit_separators());
        assert!(!p.reconvert_digit_separator_as_punct(".", &mut ctx));
    }

    #[test]
    fn test_reconvert_digit_separator_input_mismatch() {
        let ticket = Ticket::null();
        let p = {
            let mut pun = Punctuator::new(ticket);
            pun.config_.set_digit_separators(".:");
            pun
        };

        let mut ctx = make_test_context();
        ctx.push_input('x'); // input is "x", key is "."
        assert!(!p.reconvert_digit_separator_as_punct(".", &mut ctx));
    }

    #[test]
    fn test_confirm_unique_punct() {
        let ticket = Ticket::null();
        let p = Punctuator::new(ticket);
        let mut ctx = make_test_context();

        let def = ConfigItem::Scalar(ConfigValue::from_str("，"));
        // confirm_unique_punct returns true even when confirm_current_selection
        // has nothing to confirm (matches librime behavior).
        assert!(p.confirm_unique_punct(&def, &mut ctx));
    }

    #[test]
    fn test_confirm_unique_punct_not_scalar() {
        let ticket = Ticket::null();
        let p = Punctuator::new(ticket);
        let mut ctx = make_test_context();

        let def = ConfigItem::List(ConfigList::new());
        assert!(!p.confirm_unique_punct(&def, &mut ctx));
    }

    #[test]
    fn test_auto_commit_punct_no_commit_key() {
        let ticket = Ticket::null();
        let p = Punctuator::new(ticket);
        let mut ctx = make_test_context();

        let def = ConfigItem::Map(ConfigMap::new());
        assert!(!p.auto_commit_punct(&def, &mut ctx));
    }

    #[test]
    fn test_auto_commit_punct_with_commit_key() {
        let ticket = Ticket::null();
        let p = Punctuator::new(ticket);
        let mut ctx = make_test_context();
        ctx.push_input(';');

        let mut map = ConfigMap::new();
        map.set("commit", ConfigItem::Scalar(ConfigValue::from_str("；")));
        let def = ConfigItem::Map(map);
        // auto_commit_punct calls ctx.commit() which clears input
        assert!(p.auto_commit_punct(&def, &mut ctx));
        assert!(ctx.input.is_empty());
    }

    #[test]
    fn test_pair_punct_not_map() {
        let ticket = Ticket::null();
        let p = Punctuator::new(ticket);
        let mut ctx = make_test_context();

        let def = ConfigItem::Scalar(ConfigValue::from_str("，"));
        assert!(!p.pair_punct("[", &def, &mut ctx));
    }

    #[test]
    fn test_pair_punct_no_pair_key() {
        let ticket = Ticket::null();
        let p = Punctuator::new(ticket);
        let mut ctx = make_test_context();

        let map = ConfigMap::new();
        let def = ConfigItem::Map(map);
        assert!(!p.pair_punct("[", &def, &mut ctx));
    }

    #[test]
    fn test_pair_punct_empty_composition() {
        let ticket = Ticket::null();
        let p = Punctuator::new(ticket);
        let mut ctx = make_test_context();

        let mut map = ConfigMap::new();
        map.set("pair", ConfigItem::List(ConfigList::new()));
        let def = ConfigItem::Map(map);
        assert!(!p.pair_punct("[", &def, &mut ctx));
    }

    #[test]
    fn test_alternate_punct_not_list() {
        let ticket = Ticket::null();
        let p = Punctuator::new(ticket);
        let mut ctx = make_test_context();

        let def = ConfigItem::Scalar(ConfigValue::from_str("，"));
        assert!(!p.alternate_punct(",", &def, &mut ctx));
    }

    #[test]
    fn test_alternate_punct_empty_composition() {
        let ticket = Ticket::null();
        let p = Punctuator::new(ticket);
        let mut ctx = make_test_context();

        let mut list = ConfigList::new();
        list.append(ConfigItem::Scalar(ConfigValue::from_str("、")));
        let def = ConfigItem::List(list);
        assert!(!p.alternate_punct("/", &def, &mut ctx));
    }

    // ── PunctSegmentor tests ────────────────────────────────────────────

    #[test]
    fn test_punct_segmentor_proceed_empty_input() {
        let ticket = Ticket::null();
        let s = {
            let mut seg = PunctSegmentor::new(ticket);
            seg.config_.set_mapping(make_simple_mapping(&[(",", "，")]));
            seg
        };

        let mut segmentation = Segmentation::new();
        segmentation.reset("");
        let result = s.proceed(&mut segmentation);
        assert!(!result); // empty input → no chance
    }

    #[test]
    fn test_punct_segmentor_proceed_non_printable() {
        let ticket = Ticket::null();
        let s = {
            let mut seg = PunctSegmentor::new(ticket);
            seg.config_.set_mapping(make_simple_mapping(&[(",", "，")]));
            seg
        };

        let mut segmentation = Segmentation::new();
        segmentation.reset("\x01");
        let result = s.proceed(&mut segmentation);
        assert!(result); // non-printable → let others handle (return true)
    }

    #[test]
    fn test_punct_segmentor_proceed_no_definition() {
        let ticket = Ticket::null();
        let s = {
            let mut seg = PunctSegmentor::new(ticket);
            seg.config_.set_mapping(make_simple_mapping(&[(",", "，")]));
            seg
        };

        let mut segmentation = Segmentation::new();
        segmentation.reset("x");
        let result = s.proceed(&mut segmentation);
        assert!(result); // no definition → let others handle
    }

    #[test]
    fn test_punct_segmentor_proceed_with_punct() {
        let ticket = Ticket::null();
        let s = {
            let mut seg = PunctSegmentor::new(ticket);
            seg.config_.set_mapping(make_simple_mapping(&[(",", "，")]));
            seg
        };

        let mut segmentation = Segmentation::new();
        segmentation.reset(",");
        let result = s.proceed(&mut segmentation);
        assert!(!result); // exclusive — punctuation segment added.
        assert_eq!(segmentation.len(), 1);
        let added = &segmentation.segments()[0];
        assert!(added.has_tag("punct"));
        assert_eq!(added.start, 0);
        assert_eq!(added.end, 1);
    }

    #[test]
    fn test_punct_segmentor_proceed_at_current_position() {
        let ticket = Ticket::null();
        let s = {
            let mut seg = PunctSegmentor::new(ticket);
            seg.config_
                .set_mapping(make_simple_mapping(&[(",", "，"), (".", "。")]));
            seg
        };

        let mut segmentation = Segmentation::new();
        segmentation.reset(",.");
        let result = s.proceed(&mut segmentation);
        assert!(!result);
        assert_eq!(segmentation.len(), 1);
    }

    // ── PunctTranslator tests ───────────────────────────────────────────

    #[test]
    fn test_punct_translator_query_punct_number() {
        let ticket = Ticket::null();
        let t = PunctTranslator::new(ticket);

        let mut seg = Segment::new(0, 1);
        seg.tags.insert("punct_number".to_string());

        let translation = t.query(".", &seg);
        assert!(translation.is_some());
        let mut trans = translation.unwrap();
        let cand = trans.peek();
        assert!(cand.is_some());
    }

    #[test]
    fn test_punct_translator_query_punct_number_empty_input() {
        let ticket = Ticket::null();
        let t = PunctTranslator::new(ticket);

        let mut seg = Segment::new(0, 0);
        seg.tags.insert("punct_number".to_string());

        let translation = t.query("", &seg);
        assert!(translation.is_none());
    }

    #[test]
    fn test_punct_translator_query_not_punct_tag() {
        let ticket = Ticket::null();
        let t = PunctTranslator::new(ticket);

        let seg = Segment::new(0, 1);
        // no punct tag
        let translation = t.query(",", &seg);
        assert!(translation.is_none());
    }

    #[test]
    fn test_punct_translator_query_no_definition() {
        let ticket = Ticket::null();
        let t = PunctTranslator::new(ticket);

        let mut seg = Segment::new(0, 1);
        seg.tags.insert("punct".to_string());

        let translation = t.query("x", &seg);
        assert!(translation.is_none());
    }

    #[test]
    fn test_punct_translator_query_unique() {
        let ticket = Ticket::null();
        let t = {
            let mut translator = PunctTranslator::new(ticket);
            translator
                .config_
                .set_mapping(make_simple_mapping(&[(",", "，")]));
            translator
        };

        let mut seg = Segment::new(0, 1);
        seg.tags.insert("punct".to_string());

        let translation = t.query(",", &seg);
        assert!(translation.is_some());
        let mut trans = translation.unwrap();
        let cand = trans.peek().unwrap();
        assert_eq!(cand.text, "，");
        assert_eq!(cand.r#type, "punct");
    }

    #[test]
    fn test_punct_translator_query_alternating() {
        let ticket = Ticket::null();
        let t = {
            let mut translator = PunctTranslator::new(ticket);
            let mut map = ConfigMap::new();
            map.set("/", make_alternating_punct(&["、", "／"]));
            translator.config_.set_mapping(map);
            translator
        };

        let mut seg = Segment::new(0, 1);
        seg.tags.insert("punct".to_string());

        let translation = t.query("/", &seg);
        assert!(translation.is_some());
        let mut trans = translation.unwrap();
        // Should have 2 candidates
        let c1 = trans.peek().unwrap();
        assert!(c1.text == "、" || c1.text == "／", "got: {}", c1.text);
        trans.next();
        let c2 = trans.peek().unwrap();
        assert!(c2.text == "、" || c2.text == "／", "got: {}", c2.text);
    }

    #[test]
    fn test_punct_translator_query_auto_commit() {
        let ticket = Ticket::null();
        let t = {
            let mut translator = PunctTranslator::new(ticket);
            let mut map = ConfigMap::new();
            map.set(";", make_auto_commit_punct("；"));
            translator.config_.set_mapping(map);
            translator
        };

        let mut seg = Segment::new(0, 1);
        seg.tags.insert("punct".to_string());

        let translation = t.query(";", &seg);
        assert!(translation.is_some());
        let mut trans = translation.unwrap();
        let cand = trans.peek().unwrap();
        assert_eq!(cand.text, "；");
        assert_eq!(cand.r#type, "punct");
    }

    #[test]
    fn test_punct_translator_query_paired() {
        let ticket = Ticket::null();
        let t = {
            let mut translator = PunctTranslator::new(ticket);
            let mut map = ConfigMap::new();
            map.set("[", make_paired_punct("『", "』"));
            translator.config_.set_mapping(map);
            translator
        };

        let mut seg = Segment::new(0, 1);
        seg.tags.insert("punct".to_string());

        let translation = t.query("[", &seg);
        assert!(translation.is_some());
        let mut trans = translation.unwrap();
        let c1 = trans.peek().unwrap();
        assert!(c1.text == "『" || c1.text == "』", "got: {}", c1.text);
        trans.next();
        let c2 = trans.peek().unwrap();
        assert!(c2.text == "『" || c2.text == "』", "got: {}", c2.text);
    }

    #[test]
    fn test_punct_translator_query_paired_wrong_size() {
        let ticket = Ticket::null();
        let t = {
            let mut translator = PunctTranslator::new(ticket);
            let mut map = ConfigMap::new();

            // Create a pair with 3 items (invalid)
            let mut pair_list = ConfigList::new();
            pair_list.append(ConfigItem::Scalar(ConfigValue::from_str("a")));
            pair_list.append(ConfigItem::Scalar(ConfigValue::from_str("b")));
            pair_list.append(ConfigItem::Scalar(ConfigValue::from_str("c")));
            let mut def_map = ConfigMap::new();
            def_map.set("pair", ConfigItem::List(pair_list));
            map.set("[", ConfigItem::Map(def_map));
            translator.config_.set_mapping(map);
            translator
        };

        let mut seg = Segment::new(0, 1);
        seg.tags.insert("punct".to_string());

        let translation = t.query("[", &seg);
        // Should return None because list size != 2
        assert!(translation.is_none());
    }

    // ── Convenience constructor tests ───────────────────────────────────

    #[test]
    fn test_make_simple_mapping() {
        let map = make_simple_mapping(&[(",", "，"), (".", "。")]);
        assert_eq!(map.len(), 2);
        assert_eq!(map.get_value(",").unwrap().str(), "，");
        assert_eq!(map.get_value(".").unwrap().str(), "。");
    }

    #[test]
    fn test_make_alternating_punct() {
        let item = make_alternating_punct(&["、", "／"]);
        if let ConfigItem::List(list) = item {
            assert_eq!(list.size(), 2);
        } else {
            panic!("expected list");
        }
    }

    #[test]
    fn test_make_paired_punct() {
        let item = make_paired_punct("『", "』");
        if let ConfigItem::Map(map) = item {
            assert!(map.has_key("pair"));
        } else {
            panic!("expected map");
        }
    }

    #[test]
    fn test_make_auto_commit_punct() {
        let item = make_auto_commit_punct("；");
        if let ConfigItem::Map(map) = item {
            assert!(map.has_key("commit"));
        } else {
            panic!("expected map");
        }
    }

    // ── Integration-style tests ─────────────────────────────────────────

    #[test]
    fn test_punctuator_process_key_with_punct_definition() {
        let ticket = Ticket::null();
        let p = {
            let mut pun = Punctuator::new(ticket);
            pun.config_
                .set_mapping(make_simple_mapping(&[(",", "，"), (".", "。")]));
            pun
        };

        let mut ctx = make_test_context();
        let ke = make_key_event(',');
        let result = p.process_key_event(&ke, &mut ctx);
        // Push input should succeed; Accepted is returned regardless
        assert_eq!(result, ProcessResult::Accepted);
        assert_eq!(ctx.input, ",");
    }

    #[test]
    fn test_punctuator_alternate_punct_cycle() {
        let ticket = Ticket::null();
        let p = {
            let mut pun = Punctuator::new(ticket);
            let mut map = ConfigMap::new();
            map.set("/", make_alternating_punct(&["、", "／"]));
            pun.config_.set_mapping(map);
            pun.config_.set_shape("half_shape");
            pun
        };

        // First key press: push '/' into input
        let mut ctx = make_test_context();
        let ke = make_key_event('/');
        let result = p.process_key_event(&ke, &mut ctx);
        assert_eq!(result, ProcessResult::Accepted);
        assert_eq!(ctx.input, "/");
    }

    #[test]
    fn test_punct_segmentor_and_translator_together() {
        let ticket = Ticket::null();
        let segmentor = {
            let mut s = PunctSegmentor::new(ticket.clone());
            s.config_
                .set_mapping(make_simple_mapping(&[(",", "，"), (".", "。")]));
            s
        };

        let translator = {
            let mut t = PunctTranslator::new(ticket);
            t.config_
                .set_mapping(make_simple_mapping(&[(",", "，"), (".", "。")]));
            t
        };

        // Segment
        let mut segmentation = Segmentation::new();
        segmentation.reset(",.");
        let _ = segmentor.proceed(&mut segmentation);
        assert_eq!(segmentation.len(), 1);
        assert!(segmentation.segments()[0].has_tag("punct"));

        // Translate
        let segment = segmentation.segments()[0].clone();
        let translation = translator.query(",", &segment);
        assert!(translation.is_some());
        let mut trans = translation.unwrap();
        let cand = trans.peek().unwrap();
        assert_eq!(cand.text, "，");
    }

    #[test]
    fn test_punctuator_convert_digit_separator_with_number() {
        let ticket = Ticket::null();
        let p = {
            let mut pun = Punctuator::new(ticket);
            pun.config_.set_digit_separators(".:");
            pun
        };

        let mut ctx = make_test_context();
        ctx.commit_history.push(CommitRecord::new("thru", "314"));

        let ke = make_key_event('.');
        let result = p.process_key_event(&ke, &mut ctx);
        assert_eq!(result, ProcessResult::Accepted);
    }

    #[test]
    fn test_punctuator_space_use_space_disabled_composing() {
        let ticket = Ticket::null();
        let p = {
            let mut pun = Punctuator::new(ticket);
            pun.config_.set_use_space(false);
            pun
        };

        let mut ctx = make_test_context();
        ctx.push_input('h');
        ctx.push_input('i');

        let ke = make_key_event_keycode(key_table::get_keycode_by_name("space"));
        let result = p.process_key_event(&ke, &mut ctx);
        assert_eq!(result, ProcessResult::Noop);
    }
}
