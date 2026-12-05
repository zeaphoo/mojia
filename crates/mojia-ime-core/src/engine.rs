//! PinyinEngine: librime-compatible pipeline engine.
//!
//! ProcessKey flow:
//!   1. Convert keyval/state → KeyEvent
//!   2. Run processors (speller, selector, navigator, ...)
//!   3. If no processor consumed the key, handle basic keys (Return, Escape)
//!   4. Run Compose: segmentors → translators → filters → Menu
//!   5. Build candidate list and preedit from Menu/Context
//!   6. Return KeyAction::Update with preedit + candidates

use std::path::Path;
use std::sync::{Arc, RwLock};

use crate::candidate::Candidate;
use crate::context::Context;
use crate::dict::user_db::UserDb;
use crate::dict::user_dictionary::UserDictionary;
use crate::dict_entry::DictEntry;
use crate::dict_loader::{Dictionary, DictionarySet};
use crate::key_event::{KeyEvent, Modifier};
use crate::menu::Menu;
use crate::processor::{Filter, ProcessResult, Processor, Segmentor, Translator};
use crate::registry::Registry;
use crate::schema::Schema;
use crate::segmentation::{Segment, SegmentStatus};
use crate::syllabifier::Syllabifier;
use crate::ticket::Ticket;
use crate::{Engine as _, KeyAction};

/// The main input method engine, implementing the full librime pipeline.
#[derive(Debug)]
pub struct PinyinEngine {
    // ── Pipeline components (instantiated from Registry) ──
    processors: Vec<Box<dyn Processor>>,
    segmentors: Vec<Box<dyn Segmentor>>,
    /// Index of the `fallback_segmentor` (it swallows the rest of the input
    /// and therefore runs last, not in every segmentation round).
    fallback_segmentor: Option<usize>,
    translators: Vec<Box<dyn Translator>>,
    filters: Vec<Arc<dyn Filter>>,

    // ── Schema & config ──
    schema: Schema,

    // ── Session state ──
    ctx: Context,
    candidate_texts: Vec<String>,
    preedit_display: String,
    caret: i32,

    // ── Dictionaries ──
    /// Named, compiled dictionaries. The primary one backs the fallback query
    /// and the user dictionary; each translator instance may bind another.
    dictionaries: Arc<DictionarySet>,
    /// Shared learned user dictionary.
    user_dict: Option<Arc<RwLock<UserDictionary>>>,
    /// Shared personal bigram model (word pairs the user actually typed).
    personal_grammar: Option<crate::gear::SharedPersonalGrammar>,
    /// Last committed word, the context for the personal bigram model.
    last_commit: Option<String>,

    // ── Backward-compat fields (synced from ctx/compose) ──
    pub input: String,
    pub candidates: Vec<Arc<DictEntry>>,

    // ── Pipeline active flag ──
    pipeline_active: bool,
}

impl PinyinEngine {
    /// Create a new pinyin engine with a dictionary.
    pub fn new(dictionary: Dictionary) -> Self {
        Self::new_with_shared_dictionary(Arc::new(dictionary))
    }

    /// Create an engine sharing an already-loaded dictionary.
    ///
    /// Prefer this when creating one engine per input context: the compiled
    /// prism/table can be tens of megabytes, so cloning per context is wasteful.
    pub fn new_with_shared_dictionary(dictionary: Arc<Dictionary>) -> Self {
        let schema = Schema::default_pinyin();
        Self::build(Arc::new(DictionarySet::single(dictionary)), schema)
    }

    /// Create engine with explicit schema.
    pub fn with_schema(dictionary: Option<Dictionary>, schema: Schema) -> Self {
        Self::with_schema_shared(dictionary.map(Arc::new), schema)
    }

    /// Create an engine with an explicit schema and a shared dictionary.
    pub fn with_schema_shared(dictionary: Option<Arc<Dictionary>>, schema: Schema) -> Self {
        let dictionaries = match dictionary {
            Some(dictionary) => DictionarySet::single(dictionary),
            None => DictionarySet::new(),
        };
        Self::build(Arc::new(dictionaries), schema)
    }

    /// Create an engine over several named dictionaries (rime's
    /// `script_translator` + `table_translator@<name>` setup).
    pub fn with_dictionaries(dictionaries: DictionarySet, schema: Schema) -> Self {
        Self::build(Arc::new(dictionaries), schema)
    }

    /// Like [`PinyinEngine::with_dictionaries`], sharing a loaded set.
    pub fn with_dictionaries_shared(dictionaries: Arc<DictionarySet>, schema: Schema) -> Self {
        Self::build(dictionaries, schema)
    }

    fn build(dictionaries: Arc<DictionarySet>, schema: Schema) -> Self {
        crate::setup::initialize();

        let (processors, segmentors, fallback_segmentor, translators, filters) =
            Self::instantiate_components(&schema, &dictionaries, None);

        let pipeline_active =
            !processors.is_empty() || !segmentors.is_empty() || !translators.is_empty();

        PinyinEngine {
            processors,
            segmentors,
            fallback_segmentor,
            translators,
            filters,
            schema,
            ctx: Context::new(),
            candidate_texts: Vec::new(),
            preedit_display: String::new(),
            caret: 0,
            dictionaries,
            user_dict: None,
            personal_grammar: None,
            last_commit: None,
            input: String::new(),
            candidates: Vec::new(),
            pipeline_active,
        }
    }

    fn instantiate_components(
        schema: &Schema,
        dictionaries: &DictionarySet,
        personal: Option<&crate::gear::SharedPersonalGrammar>,
    ) -> (
        Vec<Box<dyn Processor>>,
        Vec<Box<dyn Segmentor>>,
        Option<usize>,
        Vec<Box<dyn Translator>>,
        Vec<Arc<dyn Filter>>,
    ) {
        let lock = Registry::instance();
        let reg = lock.read();

        let processors: Vec<Box<dyn Processor>> = schema
            .engine_processors
            .iter()
            .filter_map(|name| {
                let (klass, ns) = parse_prescription(name);
                let ticket = Ticket::null_with_class(&klass, &ns);
                if klass == "speller" {
                    Some(Box::new(crate::gear::Speller::with_config(
                        ticket,
                        &schema.speller_alphabet,
                        &schema.speller_initials,
                        &schema.speller_delimiter,
                    )) as Box<dyn Processor>)
                } else if klass == "selector" {
                    Some(Box::new(crate::gear::Selector::with_config(
                        ticket,
                        schema.page_size,
                        &schema.select_keys,
                        schema.page_down_cycle,
                    )) as Box<dyn Processor>)
                } else {
                    reg.create_processor(&klass, ticket)
                }
            })
            .collect();

        let mut segmentors: Vec<Box<dyn Segmentor>> = Vec::new();
        let mut fallback_segmentor = None;
        for name in &schema.engine_segmentors {
            let (klass, ns) = parse_prescription(name);
            let ticket = Ticket::null_with_class(&klass, &ns);
            if let Some(segmentor) = reg.create_segmentor(&klass, ticket) {
                if klass == "fallback_segmentor" && fallback_segmentor.is_none() {
                    fallback_segmentor = Some(segmentors.len());
                }
                segmentors.push(segmentor);
            }
        }

        // The recognizer has to run *after* the segmentors to tag the segments
        // they just produced (`vfh` → tag `punct`, URLs, numbers), so it joins
        // the segmentor list as well as staying in the processor list.
        if schema
            .engine_processors
            .iter()
            .any(|name| parse_prescription(name).0 == "recognizer")
        {
            segmentors.push(Box::new(crate::gear::Recognizer::new(
                Ticket::null_with_class("recognizer", ""),
            )));
        }

        let translators: Vec<Box<dyn Translator>> = schema
            .engine_translators
            .iter()
            .filter_map(|name| {
                let (klass, ns) = parse_prescription(name);
                let ticket = Ticket::null_with_class(&klass, &ns);
                // Create dictionary-aware translators with the dictionary
                match klass.as_str() {
                    "script_translator" | "r10n_translator" if schema.grammar => {
                        let corpus = crate::resource::shared_bigram_grammar();
                        let (dict, mut options) = translator_instance(schema, dictionaries, &ns);
                        match personal {
                            // The personal pairs only ever *add* to the corpus
                            // model, so a user with no history behaves exactly
                            // as before.
                            Some(personal) => {
                                options.grammar =
                                    Some(Arc::new(crate::gear::PersonalAndCorpusGrammar::new(
                                        corpus,
                                        Arc::clone(personal),
                                    ))
                                        as Arc<dyn crate::gear::Grammar>);
                            }
                            None => {
                                options.grammar =
                                    corpus.map(|model| model as Arc<dyn crate::gear::Grammar>);
                            }
                        }
                        match dict {
                            Some(dict) => Some(Box::new(
                                crate::gear::ScriptTranslator::new_with_dict_and_options(
                                    ticket, dict, options,
                                ),
                            )
                                as Box<dyn Translator>),
                            None => reg.create_translator(&klass, ticket),
                        }
                    }
                    "punct_translator" => {
                        let table = crate::resource::shared_punct_table();
                        Some(
                            Box::new(crate::gear::PunctTranslator::with_table(ticket, &table))
                                as Box<dyn Translator>,
                        )
                    }
                    "script_translator" | "r10n_translator" => {
                        let (dictionary, options) = translator_instance(schema, dictionaries, &ns);
                        if let Some(dict) = dictionary {
                            Some(
                                Box::new(crate::gear::ScriptTranslator::new_with_dict_and_options(
                                    ticket, dict, options,
                                )) as Box<dyn Translator>,
                            )
                        } else {
                            reg.create_translator(&klass, ticket)
                        }
                    }
                    "date_translator" => schema.date_triggers.clone().map(|triggers| {
                        Box::new(crate::gear::DateTranslator::with_triggers(ticket, triggers))
                            as Box<dyn Translator>
                    }),
                    "lunar_translator" => Some(Box::new(crate::gear::LunarTranslator::with_config(
                        ticket,
                        &schema.lunar_trigger,
                        &schema.lunar_template,
                    )) as Box<dyn Translator>),
                    "table_translator" => {
                        let (dictionary, options) = translator_instance(schema, dictionaries, &ns);
                        Some(Box::new(crate::gear::TableTranslator::new_with_options(
                            ticket, dictionary, options,
                        )) as Box<dyn Translator>)
                    }
                    _ => reg.create_translator(&klass, ticket),
                }
            })
            .collect();

        let filters: Vec<Arc<dyn Filter>> = schema
            .engine_filters
            .iter()
            .filter_map(|name| {
                let (klass, ns) = parse_prescription(name);
                let ticket = Ticket::null_with_class(&klass, &ns);
                if klass == "pin_cand_filter" {
                    return Some(Arc::new(crate::gear::PinCandidateFilter::with_pins(
                        ticket,
                        schema.pin_candidates.clone(),
                    )) as Arc<dyn Filter>);
                }
                if klass == "reduce_english_filter" {
                    return Some(Arc::new(crate::gear::ReduceEnglishFilter::with_config(
                        ticket,
                        schema.reduce_english_index,
                        schema.reduce_english_words.clone(),
                    )) as Arc<dyn Filter>);
                }
                if klass == "personal_context" {
                    // Only exists when a personal model is attached; without
                    // one the filter is simply absent, not a no-op.
                    let model = personal.cloned()?;
                    return Some(
                        Arc::new(crate::gear::PersonalContextFilter::new(ticket, model))
                            as Arc<dyn Filter>,
                    );
                }
                if klass == "simplifier" || klass == "emoji" {
                    return Some(conversion_filter(&schema, &klass, &ns, ticket));
                }
                reg.create_filter(&klass, ticket)
                    .map(|filter| Arc::from(filter) as Arc<dyn Filter>)
            })
            .collect();

        (
            processors,
            segmentors,
            fallback_segmentor,
            translators,
            filters,
        )
    }

    // ── Pipeline: process key through processors ─────────────────────

    fn process_key_event(&mut self, key_event: &KeyEvent) -> ProcessResult {
        for processor in &self.processors {
            match processor.process_key_event(key_event, &mut self.ctx) {
                ProcessResult::Accepted => return ProcessResult::Accepted,
                ProcessResult::Rejected => return ProcessResult::Rejected,
                ProcessResult::Noop => continue,
            }
        }
        ProcessResult::Noop
    }

    // ── Compose pipeline ──────────────────────────────────────────────

    /// Run the compose pipeline: segment → translate → filter → update Menu.
    fn compose(&mut self) {
        self.input = self.ctx.input.clone();

        if self.input.is_empty() {
            self.candidates.clear();
            self.candidate_texts.clear();
            self.preedit_display.clear();
            self.caret = 0;
            // Empty input means empty composition. Leaving the previous
            // segments behind after the last Backspace made `get_preedit()`
            // slice an empty string with stale offsets: it panicked inside
            // the D-Bus method, so the panel never got the update and the
            // last character stayed on screen as if it had been deleted.
            self.ctx.composition.clear();
            return;
        }

        // In ASCII mode rime shows the raw input as preedit and performs no
        // dictionary lookup.
        if self.ctx.get_option("ascii_mode") {
            self.candidates.clear();
            self.candidate_texts.clear();
            self.preedit_display = self.input.clone();
            self.caret = self.preedit_display.len() as i32;
            return;
        }

        // Long pinyin strings can produce a combinatorial number of code
        // paths. Translation is deliberately capped so a pathological input
        // never blocks key handling/deletion; the raw preedit stays editable.
        const MAX_TRANSLATE_BYTES: usize = 128;
        if self.input.len() > MAX_TRANSLATE_BYTES {
            self.candidates.clear();
            self.candidate_texts.clear();
            self.preedit_display = self.input.clone();
            self.caret = self.preedit_display.len() as i32;
            return;
        }

        if self.pipeline_active {
            self.compose_pipeline();
        } else {
            self.compose_fallback();
        }
    }

    /// Segment the input in rounds, like librime: a round starts where the
    /// last segment ended.
    ///
    /// Most segmentors match one run at the current position (`abc` for a
    /// pinyin run, the literal mark step for a punctuation character), so the
    /// round repeats until the input is covered. The fallback segmentor is the
    /// last resort — it swallows whatever is left — and therefore runs only
    /// when nothing else can make progress. That is what lets pinyin continue
    /// after a punctuation mark (`nihao，ma` → `ni hao` + `，` + `ma`).
    fn segment_input(&mut self) {
        let input_len = self.ctx.input.len();
        loop {
            let end_before = self.ctx.composition.segments().get_current_end_position();
            for (index, segmentor) in self.segmentors.iter().enumerate() {
                if Some(index) == self.fallback_segmentor {
                    continue;
                }
                let _ = segmentor.proceed(self.ctx.composition.segments_mut());
            }
            self.push_literal_mark();
            let end_after = self.ctx.composition.segments().get_current_end_position();
            if end_after == end_before {
                // Nothing matched at this position: the fallback (and whatever
                // follows it, e.g. the recognizer) gets the rest of the input.
                if let Some(index) = self.fallback_segmentor {
                    for segmentor in &self.segmentors[index..] {
                        let _ = segmentor.proceed(self.ctx.composition.segments_mut());
                    }
                }
                break;
            }
            if end_after >= input_len {
                break;
            }
        }
    }

    /// A punctuation mark the frontend appended to the composition is not part
    /// of a pinyin run: it becomes its own segment, already confirmed (the
    /// user typed it), so its text is committed verbatim and input after it
    /// starts a new run.
    fn push_literal_mark(&mut self) {
        let input = self.ctx.input.clone();
        let start = self.ctx.composition.segments().get_current_end_position();
        let Some(rest) = input.get(start..) else {
            return;
        };
        let Some(ch) = rest.chars().next() else {
            return;
        };
        let is_mark = !ch.is_ascii() || crate::resource::shared_punct_table().contains_key(ch);
        if !is_mark {
            return;
        }
        let mut segment = Segment::new(start, start + ch.len_utf8());
        segment.status = crate::segmentation::SegmentStatus::Confirmed;
        segment.tags.insert("punct".to_string());
        self.ctx.composition.segments_mut().add_segment(segment);
    }

    /// Full librime pipeline: segmentors → translators → filters → Menu.
    fn compose_pipeline(&mut self) {
        // 1. Reset segmentation, keeping the confirmed prefix.
        //
        // A candidate may cover only the first syllables of the input
        // (`woshi` in `woshige`). Selecting it confirms that prefix and the
        // rest still has to be composed; recomputing from scratch would drop
        // the user's choice (and, before this, committed the whole input).
        self.reset_segmentation_keeping_confirmed();

        // Start segmentation at the end of the confirmed prefix. The empty
        // placeholder makes `get_current_start_position()` point there, which
        // is what the segmentors read.
        let start = self
            .ctx
            .composition
            .segments()
            .segments()
            .last()
            .map(|segment| segment.end)
            .unwrap_or(0);
        if start < self.ctx.input.len() {
            self.ctx
                .composition
                .segments_mut()
                .push_back(Segment::new(start, start));
        }

        // 2. Segment the input in rounds (see `segment_input`).
        self.segment_input();

        // 3. For each segment, run translators → collect into Menu
        let num_segments = self.ctx.composition.segments().len();
        for i in 0..num_segments {
            let segment = match self.ctx.composition.segments().get(i) {
                Some(s) => s.clone(),
                None => continue,
            };

            if segment.status == SegmentStatus::Confirmed {
                continue;
            }

            let mut menu = Menu::new();
            let input = self.ctx.input.clone();
            menu.set_input(&input);
            menu.set_options(self.ctx.options().clone());
            if let Some(last) = &self.last_commit {
                menu.set_last_commit(last);
            }

            for translator in &self.translators {
                if let Some(translation) = translator.query(&input, &segment) {
                    menu.add_translation(translation);
                }
            }

            // Attach the already-instantiated filters. Filters can hold
            // OpenCC dictionaries and correction tables; rebuilding them for
            // every keystroke made typing visibly slow.
            for filter in &self.filters {
                if filter.applies_to_segment(&segment) {
                    menu.add_filter(Arc::clone(filter));
                }
            }

            // A raw segment always offers the text the user typed, even when
            // no translator knows it. The prefix candidate comes first so
            // `40ge` can select `40` and keep composing `ge`.
            if segment.has_tag("raw") {
                for candidate in self.raw_fallback_candidates(&input, &segment) {
                    menu.append_fallback(candidate);
                }
            }

            // Attach menu to segment
            let preedit = self
                .preedit_for_segment(segment.start, segment.end)
                .unwrap_or_default();
            if let Some(seg) = self.ctx.composition.segments_mut().get_mut(i) {
                seg.preedit = preedit;
                seg.menu = Some(Arc::new(parking_lot::RwLock::new(menu)));
            }
        }

        // 4. Extract candidates from the first non-confirmed segment's menu
        self.extract_candidates_from_pipeline();

        // 5. A raw segment owns its fallback candidates; the direct dictionary
        //    lookup must not replace them with an empty list. For translated
        //    segments the old fallback still helps when only echo is present.
        let first_segment_is_raw = self
            .ctx
            .composition
            .segments()
            .segments()
            .iter()
            .find(|segment| segment.status != SegmentStatus::Confirmed)
            .map(|segment| segment.has_tag("raw"))
            .unwrap_or(false);
        let has_real_candidates = self.candidate_texts.iter().any(|t| t != &self.input);
        if !first_segment_is_raw && !has_real_candidates {
            if let Some(dict) = self.dictionaries.primary() {
                self.fallback_query(&dict);
            }
        }

        // 6. The panel is never empty while composing. When nothing knows the
        //    input (`zzzz`), the text itself is offered, so the user can still
        //    pick it instead of guessing that Return commits verbatim.
        let nothing_confirmed = self
            .ctx
            .composition
            .segments()
            .segments()
            .iter()
            .all(|segment| segment.status != SegmentStatus::Confirmed);
        if nothing_confirmed && self.candidate_texts.is_empty() && !self.input.is_empty() {
            let text = self.input.clone();
            self.candidates = vec![Arc::new(crate::dict_entry::DictEntry {
                text: text.clone(),
                comment: String::new(),
                preedit: String::new(),
                code: crate::syllable_id::Code::default(),
                custom_code: String::new(),
                weight: 0.0,
                quality_len: 0.0,
                commit_count: 0,
                remaining_code_length: 0,
                matching_code_size: 0,
            })];
            self.candidate_texts = vec![text];
        }
    }

    /// Candidates for a literal/raw segment: the leading run the user typed
    /// that cannot start a pinyin syllable (`40` in `40ge`) first, then the
    /// whole segment as a last resort.
    ///
    /// The prefix candidate makes `40ge` selectable in two steps without a
    /// separate segmentor: selecting it confirms `40`, and the existing
    /// partial-selection path recomposes the rest.
    fn raw_fallback_candidates(&self, input: &str, segment: &Segment) -> Vec<Arc<Candidate>> {
        let start = segment.start.min(input.len());
        let end = segment.end.min(input.len()).max(start);
        let raw = match input.get(start..end) {
            Some(text) if !text.is_empty() => text,
            _ => return Vec::new(),
        };

        let mut candidates = Vec::new();
        if let Some(prefix_end) = raw_prefix_end(input, start, end) {
            let text = input.get(start..prefix_end).unwrap_or(raw);
            candidates.push(Arc::new(Candidate::new_simple(
                "raw", start, prefix_end, text, "", text,
            )));
        }
        // Full-segment fallback. When the prefix covers everything this is
        // the only candidate; otherwise it lets the user accept the whole
        // literal string (`40ge`) instead of peeling the prefix off.
        candidates.push(Arc::new(Candidate::new_simple(
            "raw", start, end, raw, "", raw,
        )));
        candidates
    }

    /// Whether the current segment is a pure-number literal segment. Those
    /// keep digits as text; mixed literal segments use digit selection.
    fn raw_numeric_segment_active(&self) -> bool {
        self.ctx
            .composition
            .segments()
            .segments()
            .iter()
            .find(|segment| segment.status != SegmentStatus::Confirmed)
            .map(|segment| segment.has_tag("raw") && segment.is_pure_digit_text(&self.ctx.input))
            .unwrap_or(false)
    }

    /// Append one literal character and recompose, used for digits inside a
    /// raw segment when no processor accepted them.
    fn append_literal_char(&mut self, ch: char, compose: bool) -> KeyAction {
        self.input.push(ch);
        self.ctx.input = self.input.clone();
        self.ctx.caret_pos = self.input.len();
        if compose {
            self.compose();
            KeyAction::Update {
                preedit: self.preedit_display.clone(),
                caret: self.caret,
                candidates: self.candidate_texts.clone(),
            }
        } else {
            self.refresh_preedit_only();
            KeyAction::Consumed
        }
    }

    /// Rebuild the segmentation from the current input, keeping the prefix the
    /// user has already confirmed (partial candidate selection).
    ///
    /// The confirmed segments keep their menus and selected candidates, so the
    /// preedit can still render `我是` while the rest of the input is being
    /// segmented and translated again.
    fn reset_segmentation_keeping_confirmed(&mut self) {
        let input = self.ctx.input.clone();
        let mut confirmed = Vec::new();
        for segment in self.ctx.composition.segments().segments() {
            if segment.status != SegmentStatus::Confirmed
                || segment.start > segment.end
                || segment.end > input.len()
                || !input.is_char_boundary(segment.start)
                || !input.is_char_boundary(segment.end)
            {
                break;
            }
            confirmed.push(segment.clone());
        }

        self.ctx.composition.segments_mut().reset(&input);
        for segment in confirmed {
            self.ctx.composition.segments_mut().push_back(segment);
        }
    }

    fn extract_candidates_from_pipeline(&mut self) {
        self.candidates.clear();
        self.candidate_texts.clear();
        self.preedit_display = self.input.clone();
        self.caret = self.preedit_display.len() as i32;

        let Some(snapshot) = self.collect_menu_candidates() else {
            return;
        };
        self.candidates = snapshot.candidates;
        self.candidate_texts = snapshot.texts;

        // Same text the panel is shown: syllables separated by the delimiter.
        self.preedit_display = self.ctx.get_preedit().text;
        if self.preedit_display.is_empty() {
            self.preedit_display = self.input.clone();
        }
        self.caret = self.preedit_display.len() as i32;
    }

    /// Re-read the current menu after a navigation key.
    ///
    /// `PageDown` makes the selector ask the menu for more candidates; the
    /// engine's snapshot has to follow, otherwise the panel keeps showing the
    /// window that was materialised for the last typed key. The preedit is
    /// left alone: navigation does not change it, and recomputing it would
    /// disturb the highlighted candidate.
    fn refresh_candidates_from_menu(&mut self) {
        if let Some(snapshot) = self.collect_menu_candidates() {
            self.candidates = snapshot.candidates;
            self.candidate_texts = snapshot.texts;
        }
    }

    /// Materialise candidates from the first non-confirmed segment's menu.
    ///
    /// The menu is shared with the composition (the selector pages through the
    /// same one), so `prepare` only does work the first time a page is reached.
    fn collect_menu_candidates(&self) -> Option<CandidateSnapshot> {
        let segments = self.ctx.composition.segments().segments().to_vec();
        // Confirmed segments keep their menu for rendering the preedit, but
        // they are no longer being edited: candidates always come from the
        // first segment that is still composing.
        let segment = segments
            .iter()
            .find(|segment| segment.status != SegmentStatus::Confirmed && segment.menu.is_some())?;
        let menu_ref = segment.menu.as_ref()?;

        let mut menu = menu_ref.write();
        // Keep one page of slack beyond the highlighted page: the panel's
        // "next page" button is only usable while it knows there is another
        // page, so the window has to grow ahead of the cursor.
        let wanted = self
            .schema
            .candidate_limit()
            .max(segment.selected_index + self.schema.page_size.max(1) * 2);
        menu.prepare(wanted);
        let materialised = menu.candidates().to_vec();

        let mut candidates = Vec::with_capacity(materialised.len());
        let mut texts = Vec::with_capacity(materialised.len());
        for cand in &materialised {
            texts.push(cand.text.clone());
            candidates.push(Arc::new(DictEntry {
                text: cand.text.clone(),
                comment: cand.comment.clone(),
                preedit: cand.preedit.clone(),
                code: crate::syllable_id::Code::default(),
                custom_code: String::new(),
                weight: cand.quality,
                quality_len: 0.0,
                commit_count: 0,
                remaining_code_length: 0,
                matching_code_size: 0,
            }));
        }

        let preedit = materialised
            .first()
            .map(|candidate| candidate.preedit.clone())
            .filter(|preedit| !preedit.is_empty());

        Some(CandidateSnapshot {
            candidates,
            texts,
            preedit,
        })
    }

    /// Fallback direct lookup (used when pipeline components aren't registered).
    fn compose_fallback(&mut self) {
        if let Some(dict) = self.dictionaries.primary() {
            self.fallback_query(&dict);
        } else {
            self.candidates.clear();
            self.candidate_texts.clear();
            self.preedit_display = self.input.clone();
            self.caret = self.input.len() as i32;
        }
    }

    fn fallback_query(&mut self, dictionary: &Dictionary) {
        let prism = dictionary.prism();
        let syllabifier = Syllabifier::new();
        let graph = syllabifier.build_syllable_graph(&self.input, prism);

        let preedit = self.build_preedit_from_graph(&graph, dictionary);

        let collector = dictionary.lookup(&graph, 0);
        let mut seen = std::collections::BTreeSet::new();
        let mut candidates: Vec<Arc<DictEntry>> = Vec::new();
        for (_end_pos, it) in collector.iter() {
            let mut iter = it.clone();
            let mut loaded = 0;
            loop {
                if loaded >= 32 || candidates.len() >= 256 {
                    break;
                }
                match iter.peek() {
                    Some(entry) => {
                        if seen.insert(entry.text.clone()) {
                            candidates.push(entry);
                        }
                        loaded += 1;
                        if !iter.next() {
                            break;
                        }
                    }
                    None => break,
                }
            }
        }

        candidates.sort_by(|a, b| {
            b.weight
                .partial_cmp(&a.weight)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        self.candidates = candidates;
        self.candidate_texts = self.candidates.iter().map(|c| c.text.clone()).collect();

        if !self.candidates.is_empty() {
            self.preedit_display = preedit;
            self.caret = self.preedit_display.len() as i32;
        } else {
            self.preedit_display = self.input.clone();
            self.caret = self.input.len() as i32;
        }
    }

    fn build_preedit_from_graph(
        &self,
        graph: &crate::syllable_graph::SyllableGraph,
        dictionary: &Dictionary,
    ) -> String {
        let (syllables, _) = Self::graph_syllables(graph, dictionary.prism());
        if syllables.is_empty() {
            self.input.clone()
        } else {
            syllables.join(" ")
        }
    }

    /// Walk the syllable graph from position 0 and collect the syllables it
    /// recognised, plus how many bytes of the input they cover.
    fn graph_syllables(
        graph: &crate::syllable_graph::SyllableGraph,
        prism: &crate::prism::Prism,
    ) -> (Vec<String>, usize) {
        let mut syllables: Vec<String> = Vec::new();
        let mut pos: usize = 0;
        let max_pos = graph.vertices.keys().copied().max().unwrap_or(0);

        while pos < max_pos {
            let Some(end_vertex_map) = graph.edges.get(&pos) else {
                break;
            };
            let mut best_end_pos = None;
            let mut best_syl_id = None;
            let mut best_type = crate::syllable_graph::SpellingType::Invalid;
            for (&end_pos, spelling_map) in end_vertex_map.iter() {
                for (&syl_id, props) in spelling_map.iter() {
                    if props.spelling_type < best_type
                        || (props.spelling_type == best_type && end_pos > best_end_pos.unwrap_or(0))
                    {
                        best_type = props.spelling_type;
                        best_syl_id = Some(syl_id);
                        best_end_pos = Some(end_pos);
                    }
                }
            }
            match (best_syl_id, best_end_pos) {
                (Some(syl_id), Some(end_pos)) => {
                    if let Some(syl_str) = prism.get_syllable(syl_id) {
                        syllables.push(syl_str.to_string());
                    }
                    pos = end_pos;
                }
                _ => break,
            }
        }

        (syllables, pos)
    }

    /// What the panel shows while a segment is being composed.
    ///
    /// rime displays the typed syllables separated by the speller delimiter
    /// (`ni hao`), with an unfinished syllable kept as typed (`ni h`). A
    /// segment that is not syllable based (an English word from `melt_eng`,
    /// punctuation, a code with a explicit delimiter) keeps the raw text.
    fn preedit_for_segment(&self, start: usize, end: usize) -> Option<String> {
        let dictionary = self.dictionaries.primary()?;
        let raw = self.input.get(start..end)?;
        if raw.is_empty() {
            return None;
        }
        // The user's own delimiters are part of what they typed.
        if raw
            .chars()
            .any(|c| self.schema.speller_delimiter.contains(c))
        {
            return None;
        }

        // Greedy longest-match over the prism. The full syllable graph is
        // already built by the script translator; rebuilding it here for the
        // display alone made every keystroke noticeably slower.
        let prism = dictionary.prism();
        let trie = prism.trie();
        let bytes = raw.as_bytes();
        let mut syllables: Vec<String> = Vec::new();
        let mut pos = 0usize;
        while pos < bytes.len() {
            let mut state = 0usize;
            let mut best: Option<(usize, i32)> = None;
            for (offset, &byte) in bytes[pos..].iter().enumerate() {
                let Some(next) = trie.transition(state, byte) else {
                    break;
                };
                state = next;
                if let Some(id) = trie.get_value(state) {
                    best = Some((pos + offset + 1, id));
                }
            }
            match best {
                Some((end, id)) => {
                    if let Some(syllable) = prism.get_syllable(id) {
                        syllables.push(syllable.to_string());
                    } else {
                        break;
                    }
                    pos = end;
                }
                None => break,
            }
        }
        if syllables.is_empty() {
            return None;
        }

        // A left-over tail is only worth showing syllable by syllable when it
        // could still become one (`ni h`). When it cannot (`hello` -> `he` +
        // `llo`), the input is not pinyin: keep it as typed.
        if pos < raw.len() {
            let tail = raw.get(pos..).unwrap_or("");
            let mut state = 0usize;
            let mut usable_prefix = false;
            for &byte in tail.as_bytes() {
                let Some(next) = trie.transition(state, byte) else {
                    break;
                };
                state = next;
                usable_prefix = true;
            }
            if !usable_prefix {
                return None;
            }
        }

        let delimiter = self.schema.speller_delimiter.chars().next().unwrap_or(' ');
        let mut preedit = syllables.join(&delimiter.to_string());
        if pos < raw.len() {
            // Unfinished syllable: `ni h`.
            preedit.push(delimiter);
            preedit.push_str(raw.get(pos..).unwrap_or(""));
        }
        Some(preedit)
    }

    /// Select a candidate by absolute index.
    ///
    /// Used by frontends that support clicking a candidate (IBus
    /// `CandidateClicked`) where the index is not limited to 1-9.
    pub fn choose_candidate(&mut self, index: usize) -> KeyAction {
        self.select_candidate(index)
    }

    /// Select a candidate at the given index.
    fn select_candidate(&mut self, index: usize) -> KeyAction {
        if index < self.candidates.len() {
            // Route selection through the composition when a menu is present:
            // a candidate may only cover the first syllables of the input, in
            // which case selecting it must keep the rest of the input alive.
            if self.ctx.select(index) {
                return self.accept_selected_candidate();
            }

            let text = self.candidates[index].text.clone();
            self.learn_commit(&text);
            self.reset();
            KeyAction::Commit(text)
        } else if index == 0 && self.candidates.is_empty() && !self.input.is_empty() {
            // Nothing left to pick (every segment is confirmed, e.g. a phrase
            // followed by a queued mark): commit what the composition holds.
            let text = self.ctx.get_commit_text();
            self.reset();
            KeyAction::Commit(text)
        } else {
            KeyAction::Forward
        }
    }

    /// Finish the selection currently stored in the context.
    ///
    /// A full-span candidate commits the whole composition. A candidate that
    /// consumes only a prefix (`我是` for `woshi` in `woshige`) confirms that
    /// prefix and immediately composes the remainder (`ge`), so the panel
    /// stays open with the candidates for the rest of the input.
    fn accept_selected_candidate(&mut self) -> KeyAction {
        let input_len = self.ctx.input.len();

        let found = self
            .ctx
            .composition
            .segments()
            .segments()
            .iter()
            .enumerate()
            .find_map(|(idx, segment)| {
                if segment.status != SegmentStatus::Selected {
                    return None;
                }
                let candidate = segment.get_selected_candidate()?;
                Some((idx, segment.start, segment.end, candidate))
            });

        let Some((idx, segment_start, segment_end, candidate)) = found else {
            return KeyAction::Forward;
        };

        // `Candidate::end` is the absolute input offset the candidate covers.
        // Translators that do not report a span fall back to the whole
        // segment, which keeps their commit behaviour unchanged.
        let mut candidate_end = candidate.end;
        if candidate_end <= segment_start || candidate_end > input_len {
            candidate_end = segment_end.min(input_len);
        }

        if candidate_end < input_len {
            if let Some(segment) = self.ctx.composition.segments_mut().get_mut(idx) {
                segment.end = candidate_end;
                segment.length = candidate_end.saturating_sub(segment.start);
                segment.status = SegmentStatus::Confirmed;
                segment.tags.insert("partial".to_string());
            }

            self.input = self.ctx.input.clone();
            self.compose();
            return KeyAction::Update {
                preedit: self.preedit_display.clone(),
                caret: self.caret,
                candidates: self.candidate_texts.clone(),
            };
        }

        // The selection consumes the whole input: commit the confirmed
        // prefix together with this candidate.
        let text = self.ctx.composition.get_commit_text();
        let text = if text.is_empty() {
            candidate.text.clone()
        } else {
            text
        };
        self.learn_commit(&text);
        self.reset();
        KeyAction::Commit(text)
    }

    fn is_ascii_letter(keyval: u32) -> bool {
        (b'a' as u32..=b'z' as u32).contains(&keyval)
    }

    fn is_digit(keyval: u32) -> bool {
        (b'0' as u32..=b'9' as u32).contains(&keyval)
    }

    /// Attach a user dictionary and share it with every translator.
    /// Attach the process-wide personal bigram model.
    ///
    /// The composer's grammar is built during pipeline instantiation, so the
    /// translators are rebuilt to pick it up.
    pub fn set_personal_grammar(&mut self, model: crate::gear::SharedPersonalGrammar) {
        self.personal_grammar = Some(Arc::clone(&model));
        let schema = self.schema.clone();
        self.set_schema(schema);
    }

    pub fn personal_grammar(&self) -> Option<&crate::gear::SharedPersonalGrammar> {
        self.personal_grammar.as_ref()
    }

    pub fn set_user_dictionary(&mut self, dict: Arc<RwLock<UserDictionary>>) {
        self.user_dict = Some(Arc::clone(&dict));
        for translator in &mut self.translators {
            translator.set_user_dict(Arc::clone(&dict));
        }
    }

    /// Load (or create) the learned dictionary at `path`.
    ///
    /// Prefer [`load_user_dictionary`] when several engine contexts should
    /// share one user dictionary (as the IBus frontend does).
    pub fn load_user_dictionary(&mut self, path: &Path) -> bool {
        let primary = self.dictionaries.primary();
        match load_user_dictionary(primary.as_deref(), path) {
            Some(dict) => {
                self.set_user_dictionary(dict);
                true
            }
            None => false,
        }
    }

    fn learn_commit(&mut self, text: &str) {
        if text.is_empty() || self.input.is_empty() {
            return;
        }
        // Only genuine candidates are memorised, never the raw code.
        //
        // Return (`commit_raw_input`) and `commit_code` both land here with
        // text == input; librime avoids this by only memorising the selected
        // `Phrase` entries (see `Memory::ProcessSegmentOnCommit`), so a raw
        // pinyin string can never become a candidate of itself.
        if text == self.input {
            return;
        }
        let normalize = |s: &str| -> String {
            s.chars()
                .filter(|c| !matches!(c, '\'' | ' ' | '\t'))
                .collect()
        };
        if normalize(text) == normalize(&self.input) {
            return;
        }
        let code = if let Some(dictionary) = self.dictionaries.primary() {
            let graph = Syllabifier::new().build_syllable_graph(&self.input, dictionary.prism());
            self.build_preedit_from_graph(&graph, &dictionary)
        } else {
            self.input
                .replace(['\'', ' '], " ")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        };
        if code.is_empty() {
            return;
        }
        for translator in &mut self.translators {
            translator.learn(text, &code, 1);
        }

        // Personal bigram: remember what the user typed before this word.
        //
        // Only word-like commits take part: a whole sentence committed as one
        // candidate is not a context key (`个人` + `输入法` is, `我们明天再一起
        // 去吃饭` is not), so it neither teaches nor pollutes the model.
        if let Some(model) = &self.personal_grammar {
            if crate::gear::PersonalGrammar::is_word(text) {
                if let Some(previous) = self.last_commit.as_deref() {
                    if let Ok(mut model) = model.lock() {
                        model.record(previous, text);
                    }
                }
                self.last_commit = Some(text.to_string());
            }
        }
    }

    /// Move the highlighted candidate.
    pub fn highlight_candidate(&mut self, index: usize) -> bool {
        self.ctx.highlight(index)
    }

    /// Currently highlighted candidate index.
    pub fn selected_candidate_index(&self) -> usize {
        self.ctx
            .composition
            .segments()
            .segments()
            .iter()
            .find(|segment| segment.status != SegmentStatus::Confirmed)
            .map(|segment| segment.selected_index)
            .unwrap_or(0)
    }

    /// Get the current candidates as strings.
    pub fn candidate_strings(&self) -> Vec<String> {
        self.candidates.iter().map(|c| c.text.clone()).collect()
    }

    /// Comments shown next to candidates.
    pub fn candidate_comments(&self) -> Vec<String> {
        self.candidates.iter().map(|c| c.comment.clone()).collect()
    }

    /// Access the context (for pipeline components).
    pub fn context(&self) -> &Context {
        &self.ctx
    }
    pub fn context_mut(&mut self) -> &mut Context {
        &mut self.ctx
    }

    /// Access the schema.
    pub fn schema(&self) -> &Schema {
        &self.schema
    }

    /// Access the primary dictionary.
    pub fn dictionary(&self) -> Option<Arc<Dictionary>> {
        self.dictionaries.primary()
    }

    /// Access the loaded dictionaries.
    pub fn dictionaries(&self) -> &DictionarySet {
        &self.dictionaries
    }

    /// Set the schema and rebuild pipeline.
    pub fn set_schema(&mut self, schema: Schema) {
        let (processors, segmentors, fallback_segmentor, translators, filters) =
            Self::instantiate_components(
                &schema,
                &self.dictionaries,
                self.personal_grammar.as_ref(),
            );
        self.processors = processors;
        self.segmentors = segmentors;
        self.fallback_segmentor = fallback_segmentor;
        self.translators = translators;
        self.filters = filters;
        self.pipeline_active = !self.processors.is_empty()
            || !self.segmentors.is_empty()
            || !self.translators.is_empty();
        self.schema = schema;
    }
}

/// Resolve one translator instance to its dictionary and options.
///
/// `instance` is the name after `@` (`melt_eng` in
/// `table_translator@melt_eng`); an empty name means the main translator, which
/// uses the schema-wide options and the primary dictionary.
fn translator_instance(
    schema: &Schema,
    dictionaries: &DictionarySet,
    instance: &str,
) -> (Option<Arc<Dictionary>>, crate::gear::TranslatorOptions) {
    match schema.translator_instances.get(instance) {
        Some(binding) => {
            let dictionary = binding
                .dictionary
                .as_deref()
                .and_then(|name| dictionaries.get(name))
                .or_else(|| dictionaries.primary());
            (dictionary, binding.options.clone())
        }
        None => (dictionaries.primary(), schema.translator_options.clone()),
    }
}

/// Build a conversion filter (emoji or traditionalization).
///
/// Both are the same component with a different table set; mojia names the
/// two instances `emoji` and `simplifier`, so `simplifier@emoji` and rime-ice's
/// `simplifier@traditionalize` both map onto them instead of needing a schema
/// section of their own.
fn conversion_filter(
    schema: &Schema,
    klass: &str,
    name_space: &str,
    ticket: Ticket,
) -> Arc<dyn Filter> {
    let emoji = klass == "emoji" || name_space == "emoji";
    let section = if emoji { "emoji" } else { "simplifier" };

    let mut defaults = crate::gear::SimplifierOptions::default();
    if emoji {
        defaults.option_name = "emoji".to_string();
        defaults.type_label = "emoji".to_string();
        defaults.inherit_comment = false;
    }
    let options = crate::gear::SimplifierOptions::from_schema(Some(schema), section, defaults);

    let preset = schema
        .get(&format!("{section}/opencc_config"))
        .map(|value| value.trim().trim_end_matches(".json").to_string())
        .unwrap_or_else(|| {
            if emoji {
                "emoji".to_string()
            } else {
                "s2t".to_string()
            }
        });
    let opencc = crate::resource::shared_opencc_preset(&preset);
    Arc::new(crate::gear::Simplifier::with_options(
        ticket, opencc, options,
    ))
}

/// Candidates read out of one segment's menu.
struct CandidateSnapshot {
    candidates: Vec<Arc<DictEntry>>,
    texts: Vec<String>,
    /// Preedit suggested by the translator, if any.
    preedit: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ComposeSnapshot {
    pub preedit: String,
    pub caret: i32,
    pub candidates: Vec<(String, String)>,
}

impl PinyinEngine {
    /// Compose an arbitrary input string from scratch.
    ///
    /// Batch/offline helper: it resets the engine, so it must not be used
    /// interleaved with live key handling.
    pub fn compose_input(&mut self, input: &str) -> ComposeSnapshot {
        self.reset();
        self.input = input.to_string();
        self.ctx.input = input.to_string();
        self.ctx.caret_pos = input.len();
        self.compose();
        ComposeSnapshot {
            preedit: self.preedit_display.clone(),
            caret: self.caret,
            candidates: self
                .candidates
                .iter()
                .map(|candidate| (candidate.text.clone(), candidate.comment.clone()))
                .collect(),
        }
    }

    /// Install an externally computed candidate list.
    ///
    /// Batch helper for frontends that compose elsewhere; the resulting
    /// `DictEntry`s carry no code/weight metadata, so selection and learning
    /// through them are lossy.
    pub fn set_composed_candidates(&mut self, items: &[(String, String)]) {
        self.candidates = items
            .iter()
            .map(|(text, comment)| {
                Arc::new(DictEntry {
                    text: text.clone(),
                    comment: comment.clone(),
                    preedit: String::new(),
                    code: crate::syllable_id::Code::default(),
                    custom_code: String::new(),
                    weight: 0.0,
                    quality_len: 0.0,
                    commit_count: 0,
                    remaining_code_length: 0,
                    matching_code_size: 0,
                })
            })
            .collect();
        self.candidate_texts = items.iter().map(|(text, _)| text.clone()).collect();
    }

    pub fn user_dictionary(&self) -> Option<Arc<RwLock<UserDictionary>>> {
        self.user_dict.clone()
    }
}

impl PinyinEngine {
    /// Process a key without candidate composition.
    ///
    /// Only the processor chain and the input buffer are updated; `Consumed`
    /// means "the key was eaten, recompute later with [`Self::compose_now`]".
    /// Frontends that can afford the full `process_key` (a keystroke costs
    /// ~1-2 ms with a real dictionary) should not use this: splitting key
    /// handling from composition leaves preedit and candidates describing
    /// different inputs.
    pub fn process_key_fast(&mut self, keyval: u32, state: u32, is_press: bool) -> KeyAction {
        self.process_key_inner(keyval, state, is_press, false)
    }

    /// Append literal text (the punctuation the frontend resolved) to the
    /// composition and recompose.
    ///
    /// Nothing is committed: the mark becomes part of what the user will
    /// commit, so continuing to type after a punctuation mark does not fill in
    /// the half-finished phrase.
    pub fn append_text(&mut self, text: &str) -> KeyAction {
        if text.is_empty() {
            return KeyAction::Consumed;
        }
        self.input.push_str(text);
        self.ctx.input = self.input.clone();
        self.ctx.caret_pos = self.input.len();
        self.compose();
        KeyAction::Update {
            preedit: self.preedit_display.clone(),
            caret: self.caret,
            candidates: self.candidate_texts.clone(),
        }
    }

    /// Recompute candidates for the current input and return the UI update.
    pub fn compose_now(&mut self) -> KeyAction {
        self.compose();
        if self.input.is_empty() {
            KeyAction::Consumed
        } else {
            KeyAction::Update {
                preedit: self.preedit_display.clone(),
                caret: self.caret,
                candidates: self.candidate_texts.clone(),
            }
        }
    }

    fn refresh_preedit_only(&mut self) {
        let preedit = self.ctx.get_preedit();
        self.input = self.ctx.input.clone();
        self.preedit_display = if preedit.text.is_empty() {
            self.input.clone()
        } else {
            preedit.text
        };
        self.caret = self.preedit_display.len() as i32;
    }
}

impl crate::Engine for PinyinEngine {
    fn reset(&mut self) {
        self.input.clear();
        self.candidates.clear();
        self.candidate_texts.clear();
        self.preedit_display.clear();
        self.caret = 0;
        self.ctx.clear_input();
        self.ctx.abort_composition();
    }

    fn process_key(&mut self, keyval: u32, state: u32, is_press: bool) -> KeyAction {
        self.process_key_inner(keyval, state, is_press, true)
    }

    fn candidates(&self) -> &[String] {
        &self.candidate_texts
    }
}

impl PinyinEngine {
    fn process_key_inner(
        &mut self,
        keyval: u32,
        state: u32,
        is_press: bool,
        compose: bool,
    ) -> KeyAction {
        // Build KeyEvent. Releases are forwarded to processors too:
        // `ascii_composer` toggles on the release of a lone switch key, and
        // every other processor ignores releases on its own.
        let mut modifier = Modifier::empty();
        if state & 0x01 != 0 {
            modifier |= Modifier::SHIFT;
        }
        if state & 0x04 != 0 {
            modifier |= Modifier::CONTROL;
        }
        if state & 0x08 != 0 {
            modifier |= Modifier::ALT;
        }
        if !is_press {
            modifier |= Modifier::RELEASE;
        }
        let key_event = KeyEvent {
            keycode: keyval,
            modifier,
        };

        // Run processor chain
        if self.pipeline_active {
            let result = self.process_key_event(&key_event);

            // A processor may have committed text explicitly (e.g. ascii mode
            // switch styles). This can happen for Accepted *and* Noop results,
            // so check before looking at the result.
            let commit = self.ctx.take_commit_text();
            if !commit.is_empty() {
                self.learn_commit(&commit);
                self.reset();
                return KeyAction::Commit(commit);
            }

            // Number keys / selector mark a candidate as Selected. Finish the
            // selection through the composition: a candidate that only covers
            // a prefix of the input must not swallow the rest of it.
            if self.ctx.get_selected_candidate().is_some() {
                return self.accept_selected_candidate();
            }

            match result {
                ProcessResult::Accepted => {
                    if !is_press {
                        return KeyAction::Forward;
                    }
                    // Navigation keys (Up/Down/PageUp/PageDown) do not change
                    // the input. Recomputing would reset the highlighted
                    // candidate, so just refresh the UI from the current menu.
                    if self.input == self.ctx.input && !self.candidates.is_empty() {
                        // The selector may have paged past the window that was
                        // materialised for the last typed key; follow it so the
                        // panel can keep going beyond `candidate_limit()`.
                        self.refresh_candidates_from_menu();
                        let preedit = self.ctx.get_preedit();
                        self.preedit_display = preedit.text;
                        self.caret = preedit.caret_pos as i32;
                        return KeyAction::Update {
                            preedit: self.preedit_display.clone(),
                            caret: self.caret,
                            candidates: self.candidate_texts.clone(),
                        };
                    }
                    if compose {
                        self.compose();
                    } else {
                        self.refresh_preedit_only();
                    }
                    if self.ctx.input.is_empty() && !self.input.is_empty() {
                        // Input was consumed (e.g., auto-commit)
                        self.input = self.ctx.input.clone();
                    }
                    if !compose || self.input.is_empty() {
                        return KeyAction::Consumed;
                    }
                    return KeyAction::Update {
                        preedit: self.preedit_display.clone(),
                        caret: self.caret,
                        candidates: self.candidate_texts.clone(),
                    };
                }
                ProcessResult::Rejected => {
                    return KeyAction::Forward;
                }
                ProcessResult::Noop => {
                    // Fall through to basic key handling
                }
            }
        }

        if !is_press {
            return KeyAction::Forward;
        }

        // A digit inside a literal/raw segment is text. Recognizer normally
        // catches this before the processor chain, but a schema without it
        // must not turn the digit into candidate selection here.
        if self.raw_numeric_segment_active() {
            if let Some(ch) = char::from_u32(keyval) {
                if ch.is_ascii_digit() {
                    return self.append_literal_char(ch, compose);
                }
            }
        }

        // Basic key handling (fallback / keys not handled by processors)
        match keyval {
            // Return commits the composition: segments the user picked
            // contribute their candidate text, everything else its raw input.
            // It is *not* a candidate-selection key, so a highlighted but
            // unselected candidate must not win over what was typed (`1`
            // commits `1`, not the suggested `1Password`).
            0xFF0D | 0x000D => {
                if !self.input.is_empty() {
                    let text = self.ctx.get_commit_text();
                    self.reset();
                    if text.is_empty() {
                        KeyAction::Forward
                    } else {
                        KeyAction::Commit(text)
                    }
                } else {
                    KeyAction::Forward
                }
            }

            // BackSpace — pop last character
            0xFF08 | 0x0008 => {
                if !self.input.is_empty() {
                    self.input.pop();
                    self.ctx.input = self.input.clone();
                    self.ctx.caret_pos = self.input.len();
                    if compose {
                        self.compose();
                    } else {
                        self.refresh_preedit_only();
                    }

                    if !compose || self.input.is_empty() {
                        KeyAction::Consumed
                    } else {
                        KeyAction::Update {
                            preedit: self.preedit_display.clone(),
                            caret: self.caret,
                            candidates: self.candidate_texts.clone(),
                        }
                    }
                } else {
                    KeyAction::Forward
                }
            }

            // Space — choose the highlighted candidate. In a literal
            // segment the digits stay text, so Space is how its candidates
            // are confirmed.
            0xFF20 | 0x0020 => {
                if !self.input.is_empty() {
                    let index = self
                        .ctx
                        .composition
                        .segments()
                        .segments()
                        .iter()
                        .find(|segment| segment.status != SegmentStatus::Confirmed)
                        .map(|segment| segment.selected_index)
                        .unwrap_or(0);
                    self.select_candidate(index)
                } else {
                    KeyAction::Forward
                }
            }

            // Number keys 1-9. A digit past the last candidate is still the
            // user's input: it joins the composition as literal text instead
            // of being swallowed (Mojia mixes Chinese and literal text).
            keyval if Self::is_digit(keyval) && keyval != b'0' as u32 => {
                if !self.input.is_empty() {
                    let index = (keyval - b'1' as u32) as usize;
                    if index < self.candidates.len() {
                        self.select_candidate(index)
                    } else {
                        let ch = char::from_u32(keyval).unwrap_or('0');
                        self.append_literal_char(ch, compose)
                    }
                } else {
                    KeyAction::Forward
                }
            }

            // 0 key: select 10th candidate, otherwise literal text as well.
            keyval if keyval == b'0' as u32 => {
                if !self.input.is_empty() {
                    if self.candidates.len() > 9 {
                        self.select_candidate(9)
                    } else {
                        self.append_literal_char('0', compose)
                    }
                } else {
                    KeyAction::Forward
                }
            }

            // Escape — clear input
            0xFF1B => {
                if !self.input.is_empty() {
                    self.reset();
                    KeyAction::Consumed
                } else {
                    KeyAction::Forward
                }
            }

            // ASCII letters a-z (only if pipeline didn't handle)
            keyval if Self::is_ascii_letter(keyval) => {
                let ch = char::from_u32(keyval).unwrap();
                self.input.push(ch);
                self.ctx.input = self.input.clone();
                self.ctx.caret_pos = self.input.len();
                if compose {
                    self.compose();
                } else {
                    self.refresh_preedit_only();
                }

                if compose {
                    KeyAction::Update {
                        preedit: self.preedit_display.clone(),
                        caret: self.caret,
                        candidates: self.candidate_texts.clone(),
                    }
                } else {
                    KeyAction::Consumed
                }
            }

            // Anything else printable that the frontend does not punctuate is
            // literal input: typing `A` inside a composition keeps the capital
            // `A` (Mojia is a mixed input method, it never rewrites what the
            // user typed) and the raw segment offers it as a candidate.
            keyval if self.is_literal_key(keyval) => {
                let ch = char::from_u32(keyval).unwrap_or(' ');
                self.append_literal_char(ch, compose)
            }

            _ => KeyAction::Forward,
        }
    }

    /// Whether a key the processors did not take is literal text rather than
    /// punctuation (which the frontend queues) or an app shortcut.
    ///
    /// Capital letters always compose, even as the first key: they cannot be
    /// pinyin, so the panel offers the letter itself and the user decides
    /// whether it goes through. Symbols and digits stay the application's
    /// while nothing is composing.
    fn is_literal_key(&self, keyval: u32) -> bool {
        if !(0x21..=0x7e).contains(&keyval) {
            return false;
        }
        // Lowercase letters, digits and the editing keys already have their
        // own branches; punctuation belongs to the frontend.
        if Self::is_ascii_letter(keyval) || Self::is_digit(keyval) {
            return false;
        }
        let Some(ch) = char::from_u32(keyval) else {
            return false;
        };
        if ch.is_ascii_uppercase() {
            return true;
        }
        self.ctx.is_composing() && !crate::resource::shared_punct_table().contains_key(ch)
    }
}

/// End of the leading run that cannot begin a pinyin syllable.
///
/// `40ge` → `Some(2)`; a segment that already starts with a letter, or has no
/// letter after the leading run, has no useful prefix boundary.
fn raw_prefix_end(input: &str, start: usize, end: usize) -> Option<usize> {
    let text = input.get(start..end)?;
    let first = text.chars().next()?;
    let starts_pinyin = |ch: char| ch.is_ascii_alphabetic() || ch == '\'';
    if starts_pinyin(first) {
        return None;
    }
    for (offset, ch) in text.char_indices() {
        if starts_pinyin(ch) {
            let boundary = start + offset;
            return (boundary > start).then_some(boundary);
        }
    }
    None
}

/// Parse a prescription like "klass@alias" into (klass, namespace).
fn parse_prescription(prescription: &str) -> (String, String) {
    if let Some(at_pos) = prescription.find('@') {
        let klass = prescription[..at_pos].to_string();
        let name_space = prescription[at_pos + 1..].to_string();
        (
            klass.clone(),
            if name_space.is_empty() {
                klass
            } else {
                name_space
            },
        )
    } else {
        let klass = prescription.to_string();
        (klass.clone(), klass)
    }
}

/// Load (or create) a user dictionary for `dictionary` at `path`.
///
/// The returned handle is meant to be shared by every engine context of the
/// frontend: one in-memory copy, one writer, one file. Loading a private copy
/// per input context used to mean that contexts could not see each other's
/// learned phrases and that every flush rewrote the file from stale state.
pub fn load_user_dictionary(
    dictionary: Option<&Dictionary>,
    path: &Path,
) -> Option<Arc<RwLock<UserDictionary>>> {
    let db = UserDb::new("pinyin", &path.to_string_lossy());
    let mut user_dict = UserDictionary::new("pinyin", db);
    if !user_dict.load() {
        return None;
    }

    if let Some(dictionary) = dictionary {
        let prism = dictionary.prism();
        for id in 0..prism.num_syllables() as i32 {
            if let Some(syllable) = prism.get_syllable(id) {
                user_dict.add_syllable(syllable, id);
            }
        }
    }

    Some(Arc::new(RwLock::new(user_dict)))
}

/// Create a new PinyinEngine by compiling rime-ice dictionaries at runtime.
pub fn create_pinyin_engine(
    dict_path: &std::path::Path,
    dict_root: &std::path::Path,
) -> Option<PinyinEngine> {
    use crate::dict_compiler::compile_dict;

    match compile_dict(dict_path, dict_root) {
        Ok(compiled) => {
            let dictionary = crate::dict_loader::Dictionary::from_compiled(&compiled);
            Some(PinyinEngine::new(dictionary))
        }
        Err(e) => {
            eprintln!("Failed to compile dictionary: {}", e);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dict_entry::ShortDictEntry;
    use crate::prism::Prism;
    use crate::syllable_id::Code;
    use crate::table::Table;
    use crate::Engine;
    use std::collections::BTreeMap;
    use std::collections::BTreeSet;
    use std::path::Path;
    use std::sync::{Arc, RwLock};

    fn make_test_dictionary() -> Dictionary {
        let mut syllabary = BTreeSet::new();
        syllabary.insert("ni".to_string());
        syllabary.insert("hao".to_string());
        syllabary.insert("shi".to_string());

        let prism = Prism::build(&syllabary, None);
        let ni_id = prism.get_syllable_id("ni").unwrap();
        let hao_id = prism.get_syllable_id("hao").unwrap();

        let syl_vec: Vec<String> = syllabary.into_iter().collect();
        let mut vocab: BTreeMap<Code, Vec<Arc<ShortDictEntry>>> = BTreeMap::new();

        let mut entries = Vec::new();
        entries.push(Arc::new(ShortDictEntry::new(
            "你好",
            Code::from_slice(&[ni_id, hao_id]),
            500.0,
        )));
        vocab.insert(Code::from_slice(&[ni_id, hao_id]), entries);

        let table = Table::build(&syl_vec, &vocab);
        Dictionary::new(prism, table)
    }

    #[test]
    fn test_engine_key_processing() {
        let dict = make_test_dictionary();
        let mut engine = PinyinEngine::new(dict);

        // Type 'n'
        let action = engine.process_key(b'n' as u32, 0, true);
        match action {
            KeyAction::Update {
                preedit,
                candidates,
                ..
            } => {
                assert!(!preedit.is_empty(), "preedit should not be empty");
                // No dictionary entry starts with `n` alone, so the panel
                // offers the text the user typed (Mojia never shows an empty
                // panel while composing).
                assert_eq!(candidates, vec!["n".to_string()]);
            }
            KeyAction::Consumed => {}
            _ => panic!("expected Update or Consumed action, got {:?}", action),
        }

        // Type 'i'
        let action = engine.process_key(b'i' as u32, 0, true);
        match action {
            KeyAction::Update { preedit, .. } => {
                assert!(
                    preedit.contains("ni"),
                    "preedit should contain ni, got: {}",
                    preedit
                );
            }
            KeyAction::Consumed => {}
            _ => panic!("expected Update or Consumed action, got {:?}", action),
        }
    }

    #[test]
    fn test_engine_backspace() {
        let dict = make_test_dictionary();
        let mut engine = PinyinEngine::new(dict);

        engine.process_key(b'n' as u32, 0, true);
        engine.process_key(b'i' as u32, 0, true);
        assert_eq!(engine.input, "ni");

        // Backspace
        let action = engine.process_key(0xFF08, 0, true);
        assert_eq!(engine.input, "n");
        match action {
            KeyAction::Update { .. } | KeyAction::Consumed => {}
            _ => panic!("expected Update or Consumed after backspace"),
        }
    }

    #[test]
    fn test_engine_reset() {
        let dict = make_test_dictionary();
        let mut engine = PinyinEngine::new(dict);

        engine.process_key(b'n' as u32, 0, true);
        assert!(!engine.input.is_empty());

        engine.reset();
        assert!(engine.input.is_empty());
        assert!(engine.candidates.is_empty());
    }

    #[test]
    fn test_engine_commit_on_enter() {
        let dict = make_test_dictionary();
        let mut engine = PinyinEngine::new(dict);

        engine.process_key(b'n' as u32, 0, true);
        engine.process_key(b'i' as u32, 0, true);

        let action = engine.process_key(0xFF0D, 0, true);
        match action {
            KeyAction::Commit(text) => {
                assert_eq!(text, "ni");
            }
            _ => panic!("expected Commit, got {:?}", action),
        }

        assert!(engine.input.is_empty());
    }

    #[test]
    fn test_engine_forward_inactive_keys() {
        let dict = make_test_dictionary();
        let mut engine = PinyinEngine::new(dict);

        // Function keys should be forwarded
        let action = engine.process_key(0xFF51, 0, true);
        assert!(matches!(action, KeyAction::Forward));

        // Release events should be forwarded
        let action = engine.process_key(b'a' as u32, 0, false);
        assert!(matches!(action, KeyAction::Forward));
    }

    #[test]
    fn test_end_to_end_compile_and_query() {
        use std::io::Write;

        let tmp_dir = std::env::temp_dir().join("mojia_e2e_test");
        let _ = std::fs::create_dir_all(&tmp_dir);
        let dict_path = tmp_dir.join("test_dict.dict.yaml");

        let mut file = std::fs::File::create(&dict_path).unwrap();
        write!(file, "---\nname: test\nversion: \"1.0\"\n...\n").unwrap();
        write!(file, "你\tni\t500\n").unwrap();
        write!(file, "好\thao\t400\n").unwrap();
        write!(file, "你好\tni hao\t600\n").unwrap();
        write!(file, "世界\tshi jie\t500\n").unwrap();
        write!(file, "是\tshi\t800\n").unwrap();
        write!(file, "吃饭\tchi fan\t300\n").unwrap();
        file.flush().unwrap();

        let compiled = crate::dict_compiler::compile_dict(&dict_path, &tmp_dir)
            .expect("compile_dict should succeed");

        assert!(compiled.num_entries > 0, "should have entries");
        assert!(!compiled.syllabary.is_empty(), "should have syllables");
        assert!(
            compiled.prism.num_syllables() > 0,
            "prism should have syllables"
        );

        let dictionary = Dictionary::from_compiled(&compiled);
        let mut engine = PinyinEngine::new(dictionary);

        for ch in "nihao".chars() {
            let action = engine.process_key(ch as u32, 0, true);
            match action {
                KeyAction::Update { candidates, .. } => {
                    if ch == 'o' {
                        assert!(!candidates.is_empty(), "should have candidates for nihao");
                        let has_ni_hao = candidates.iter().any(|c| c.contains("你好"));
                        assert!(
                            has_ni_hao,
                            "candidates should include 你好, got: {:?}",
                            candidates
                        );
                    }
                }
                KeyAction::Consumed => {}
                _ => panic!(
                    "expected Update or Consumed for ch={}, got {:?}",
                    ch, action
                ),
            }
        }

        assert_eq!(engine.input, "nihao");

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn test_pipeline_components_instantiated() {
        let dict = make_test_dictionary();
        let engine = PinyinEngine::new(dict);
        assert!(
            engine.pipeline_active,
            "pipeline should be active with default schema"
        );
        assert!(!engine.processors.is_empty(), "should have processors");
        assert!(!engine.segmentors.is_empty(), "should have segmentors");
        assert!(!engine.translators.is_empty(), "should have translators");
    }

    /// A dictionary whose codes are whole English words, like `melt_eng`.
    fn make_word_dictionary(words: &[&str]) -> Dictionary {
        let syllabary: std::collections::BTreeSet<String> =
            words.iter().map(|word| word.to_string()).collect();
        let prism = Prism::build(&syllabary, None);
        let syl_vec: Vec<String> = syllabary.into_iter().collect();

        let mut vocab: BTreeMap<Code, Vec<Arc<ShortDictEntry>>> = BTreeMap::new();
        for word in words {
            let id = prism.get_syllable_id(word).unwrap();
            let code = Code::from_slice(&[id]);
            vocab
                .entry(code.clone())
                .or_default()
                .push(Arc::new(ShortDictEntry::new(word, code, 100.0)));
        }

        let table = Table::build(&syl_vec, &vocab);
        Dictionary::new(prism, table)
    }

    /// Two dictionaries, one translator instance each: the pinyin segment
    /// keeps its Chinese candidates and English words come from their own
    /// table, merged by candidate quality.
    #[test]
    fn translators_read_their_own_dictionary() {
        let mut dictionaries = DictionarySet::new();
        dictionaries.insert("pinyin", Arc::new(make_test_dictionary()));
        dictionaries.insert(
            "english",
            Arc::new(make_word_dictionary(&["hello", "help", "hellos"])),
        );

        let mut schema = Schema::default_pinyin();
        schema.engine_translators = vec![
            "script_translator".to_string(),
            "table_translator@english".to_string(),
        ];
        schema.engine_filters = vec!["uniquifier".to_string()];
        schema.translator_instances.insert(
            "english".to_string(),
            crate::schema::TranslatorInstance {
                dictionary: Some("english".to_string()),
                options: crate::gear::TranslatorOptions {
                    enable_completion: true,
                    initial_quality: 3.0,
                    ..crate::gear::TranslatorOptions::default()
                },
            },
        );

        let mut engine = PinyinEngine::with_dictionaries(dictionaries, schema);

        // Pinyin input still comes from the pinyin dictionary.
        let snapshot = engine.compose_input("nihao");
        let texts: Vec<&str> = snapshot
            .candidates
            .iter()
            .map(|(text, _)| text.as_str())
            .collect();
        assert_eq!(texts.first(), Some(&"你好"), "candidates: {texts:?}");

        // English input comes from the English dictionary, exact match first.
        let snapshot = engine.compose_input("hello");
        let texts: Vec<&str> = snapshot
            .candidates
            .iter()
            .map(|(text, _)| text.as_str())
            .collect();
        assert_eq!(texts.first(), Some(&"hello"), "candidates: {texts:?}");
        assert!(
            texts.iter().any(|text| *text == "hellos"),
            "completion: {texts:?}"
        );
    }

    /// `count` distinct single characters, all read as `ni`.
    ///
    /// The schema mirrors the shipped configuration (no `echo_translator`, no
    /// `single_char_filter`), so the candidate list is what a user sees.
    fn homophone_engine(count: usize, page_size: usize, max_candidates: usize) -> PinyinEngine {
        use std::io::Write;
        use std::sync::atomic::{AtomicUsize, Ordering};

        // Tests run in parallel; a shared directory would be deleted under
        // whichever test started second.
        static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);
        let tmp_dir = std::env::temp_dir().join(format!(
            "mojia_homophones_{count}_{page_size}_{max_candidates}_{}",
            NEXT_DIR.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let dict_path = tmp_dir.join("homophones.dict.yaml");

        let mut file = std::fs::File::create(&dict_path).unwrap();
        write!(file, "---\nname: homophones\nversion: \"1.0\"\n...\n").unwrap();
        for index in 0..count {
            let ch = char::from_u32(0x4e00 + index as u32).unwrap();
            write!(file, "{ch}\tni\t{}\n", 1000 - index).unwrap();
        }
        file.flush().unwrap();

        let compiled = crate::dict_compiler::compile_dict(&dict_path, &tmp_dir)
            .expect("compile_dict should succeed");
        let dictionary = Dictionary::from_compiled(&compiled);

        let mut schema = Schema::default_pinyin();
        schema.page_size = page_size;
        schema.max_candidates = max_candidates;
        // The shipped processor list, so the punctuator is in the way of the
        // `-` / `=` paging keys exactly as it is for a user.
        schema.engine_processors = vec![
            "ascii_composer".to_string(),
            "recognizer".to_string(),
            "key_binder".to_string(),
            "speller".to_string(),
            "punctuator".to_string(),
            "selector".to_string(),
            "navigator".to_string(),
        ];
        schema.engine_translators = vec!["script_translator".to_string()];
        schema.engine_filters = vec!["uniquifier".to_string()];
        let mut engine = PinyinEngine::with_schema(Some(dictionary), schema);
        for ch in "ni".chars() {
            engine.process_key(ch as u32, 0, true);
        }

        let _ = std::fs::remove_dir_all(&tmp_dir);
        engine
    }

    #[test]
    fn one_keystroke_materialises_four_pages() {
        let engine = homophone_engine(40, 7, 0);
        assert_eq!(engine.candidate_texts.len(), 28);

        // An explicit cap wins over the derived one.
        let engine = homophone_engine(40, 7, 14);
        assert_eq!(engine.candidate_texts.len(), 14);
    }

    #[test]
    fn paging_extends_the_candidate_window() {
        use crate::key_event::keys;

        let mut engine = homophone_engine(40, 7, 0);
        assert_eq!(engine.candidate_texts.len(), 28);

        // Four pages fit in the prepared window; paging to the fifth must ask
        // the menu for more and refresh the engine's snapshot.
        for _ in 0..4 {
            assert!(matches!(
                engine.process_key(keys::NEXT, 0, true),
                KeyAction::Update { .. }
            ));
        }
        assert_eq!(engine.selected_candidate_index(), 28);
        // The window keeps a page of slack ahead of the cursor so the panel
        // still has a "next page" to offer; with 40 entries that is all of them.
        assert_eq!(engine.candidate_texts.len(), 40);

        for _ in 0..3 {
            engine.process_key(keys::NEXT, 0, true);
        }
        assert_eq!(engine.selected_candidate_index(), 35);
        assert_eq!(
            engine.candidate_texts.len(),
            40,
            "the whole dictionary is reachable"
        );

        // Back up: the previous page keeps working at the tail.
        engine.process_key(keys::PRIOR, 0, true);
        assert_eq!(engine.selected_candidate_index(), 28);
    }

    #[test]
    fn rime_ice_paging_keys_page_the_menu() {
        let mut engine = homophone_engine(40, 7, 0);
        assert_eq!(engine.selected_candidate_index(), 0);

        // `=` pages down, `-` pages up (rime-ice's key_binder defaults), and
        // the punctuator must not commit them as punctuation.
        assert!(matches!(
            engine.process_key(0x3d, 0, true),
            KeyAction::Update { .. }
        ));
        assert_eq!(engine.selected_candidate_index(), 7);
        assert!(matches!(
            engine.process_key(0x2d, 0, true),
            KeyAction::Update { .. }
        ));
        assert_eq!(engine.selected_candidate_index(), 0);

        // Without a menu they are ordinary punctuation and reach the app /
        // the punctuator instead of the selector.
        engine.reset();
        assert!(matches!(
            engine.process_key(0x3d, 0, true),
            KeyAction::Forward | KeyAction::Commit(_)
        ));
    }

    #[test]
    fn arrows_move_the_highlight() {
        use crate::key_event::keys;

        let mut engine = homophone_engine(40, 7, 0);
        engine.process_key(keys::DOWN, 0, true);
        assert_eq!(engine.selected_candidate_index(), 1);
        engine.process_key(keys::UP, 0, true);
        assert_eq!(engine.selected_candidate_index(), 0);
    }

    /// `'` is the speller delimiter: typed after a syllable it belongs to the
    /// input code (`ni'hao`), it must not leave the processor chain as an
    /// unhandled key. Reaching the frontend as `Forward` is what used to make
    /// the session/rime's punctuator commit the preceding text.
    #[test]
    fn apostrophe_separates_syllables() {
        let mut engine = PinyinEngine::new(make_test_dictionary());

        for ch in "ni'hao".chars() {
            let action = engine.process_key(ch as u32, 0, true);
            assert!(
                !matches!(action, KeyAction::Forward | KeyAction::Commit(_)),
                "typing {ch:?} must stay in the composition, got {action:?}"
            );
        }
        assert_eq!(engine.input, "ni'hao");
        assert!(
            engine.candidate_texts.iter().any(|text| text == "你好"),
            "candidates: {:?}",
            engine.candidate_texts
        );
    }

    /// A delimiter still cannot *start* a syllable: at the beginning of an
    /// empty composition the apostrophe is punctuation for the frontend.
    #[test]
    fn leading_apostrophe_is_left_to_the_frontend() {
        let mut engine = PinyinEngine::new(make_test_dictionary());
        assert!(matches!(
            engine.process_key(b'\'' as u32, 0, true),
            KeyAction::Forward
        ));
        assert!(engine.input.is_empty());
    }

    /// A trailing delimiter keeps the composition alive (the user may still
    /// add a syllable), so it must not commit either.
    #[test]
    fn trailing_apostrophe_does_not_commit() {
        let mut engine = PinyinEngine::new(make_test_dictionary());
        for ch in "nihao".chars() {
            engine.process_key(ch as u32, 0, true);
        }
        assert!(matches!(
            engine.process_key(b'\'' as u32, 0, true),
            KeyAction::Update { .. }
        ));
        assert_eq!(engine.input, "nihao'");
    }

    /// Punctuation keys are left to the frontend while composing. rime's
    /// `express_editor` direct-commit used to turn `ni` + `,` into `ni`
    /// (the half-typed code), which is exactly the auto-fill the frontend is
    /// supposed to prevent.
    #[test]
    fn punctuation_does_not_commit_the_composition() {
        let mut schema = Schema::default_pinyin();
        schema.engine_processors = vec![
            "speller".to_string(),
            "punctuator".to_string(),
            "selector".to_string(),
            "navigator".to_string(),
            "express_editor".to_string(),
        ];
        schema.engine_segmentors = vec![
            "abc_segmentor".to_string(),
            "fallback_segmentor".to_string(),
        ];
        schema.engine_translators = vec!["script_translator".to_string()];
        schema.engine_filters = vec!["uniquifier".to_string()];
        let mut engine = PinyinEngine::with_schema(Some(make_test_dictionary()), schema);

        for ch in "ni".chars() {
            engine.process_key(ch as u32, 0, true);
        }
        assert!(matches!(
            engine.process_key(b',' as u32, 0, true),
            KeyAction::Forward
        ));
        assert_eq!(engine.input, "ni");
    }

    /// Mojia is a mixed input method: a capital letter is the user's own
    /// text, not pinyin, so it joins the composition instead of committing
    /// the code and swallowing the key.
    #[test]
    fn uppercase_letter_stays_in_the_composition() {
        let mut engine = PinyinEngine::new(make_test_dictionary());
        for ch in "ni".chars() {
            engine.process_key(ch as u32, 0, true);
        }
        assert!(matches!(
            engine.process_key(b'A' as u32, 0, true),
            KeyAction::Update { .. }
        ));
        assert_eq!(engine.input, "niA");
    }

    /// Capital letters start a composition instead of going straight to the
    /// application: the panel offers the letter itself, so nothing reaches
    /// the application unless the user picks it.
    #[test]
    fn capital_letter_opens_the_panel_with_itself() {
        let mut engine = PinyinEngine::new(make_test_dictionary());
        match engine.process_key(b'A' as u32, 0, true) {
            KeyAction::Update {
                preedit,
                candidates,
                ..
            } => {
                assert_eq!(preedit, "A");
                assert_eq!(candidates, vec!["A".to_string()]);
            }
            other => panic!("expected the letter itself in the panel, got {other:?}"),
        }

        // A capitalised word stays selectable as a whole.
        for ch in "BC".chars() {
            engine.process_key(ch as u32, 0, true);
        }
        assert_eq!(engine.candidate_texts, vec!["ABC".to_string()]);
        match engine.process_key(0x20, 0, true) {
            KeyAction::Commit(text) => assert_eq!(text, "ABC"),
            other => panic!("Space should commit the literal word, got {other:?}"),
        }
    }

    /// Digits and symbols with nothing composing are the application's: they
    /// must not open a panel (`1password` is not typed through the IME).
    #[test]
    fn digits_and_symbols_alone_do_not_open_a_panel() {
        let mut engine = PinyinEngine::new(make_test_dictionary());
        for key in [b'1' as u32, b'0' as u32, b'@' as u32, b'/' as u32] {
            assert!(
                matches!(engine.process_key(key, 0, true), KeyAction::Forward),
                "key {key:#x} must be forwarded"
            );
            assert!(engine.input.is_empty());
            assert!(engine.candidate_texts.is_empty());
        }
    }

    /// The panel is never empty while composing: input no translator knows is
    /// offered as itself, so it can still be picked.
    #[test]
    fn unmatched_input_offers_itself() {
        let mut engine = PinyinEngine::new(make_test_dictionary());
        for ch in "zzzz".chars() {
            engine.process_key(ch as u32, 0, true);
        }
        assert_eq!(engine.candidate_texts, vec!["zzzz".to_string()]);
        match engine.process_key(0x20, 0, true) {
            KeyAction::Commit(text) => assert_eq!(text, "zzzz"),
            other => panic!("Space should commit the typed text, got {other:?}"),
        }
    }

    /// A digit past the last candidate is literal text too: the key must
    /// neither select nor be swallowed.
    #[test]
    fn digit_past_the_last_candidate_is_literal() {
        let mut engine = PinyinEngine::new(make_test_dictionary());
        for ch in "ni".chars() {
            engine.process_key(ch as u32, 0, true);
        }
        let candidates = engine.candidate_texts.len();
        assert!(candidates < 5, "candidates: {candidates}");

        let action = engine.process_key(b'5' as u32, 0, true);
        assert!(
            !matches!(action, KeyAction::Commit(_)),
            "digit 5 must not commit: {action:?}"
        );
        assert_eq!(engine.input, "ni5");
    }

    /// Return commits what the user already chose plus the raw code. A
    /// highlighted (but unselected) candidate must not win: `1` commits `1`,
    /// not the English completion `1password` that heads the candidate list.
    #[test]
    fn return_commits_raw_input_not_the_highlighted_candidate() {
        let dict = make_word_dictionary(&["1password"]);
        let mut schema = Schema::default_pinyin();
        schema.engine_processors = vec![
            "recognizer".to_string(),
            "key_binder".to_string(),
            "speller".to_string(),
            "punctuator".to_string(),
            "selector".to_string(),
            "navigator".to_string(),
            "express_editor".to_string(),
        ];
        schema.engine_segmentors = vec![
            "abc_segmentor".to_string(),
            "fallback_segmentor".to_string(),
        ];
        schema.engine_translators = vec!["table_translator".to_string()];
        schema.engine_filters = vec!["uniquifier".to_string()];
        schema.translator_options.enable_completion = true;
        let mut engine = PinyinEngine::with_schema(Some(dict), schema);

        // A digit typed with nothing composing belongs to the application
        // (see `digit_alone_does_not_open_a_panel`), so the input is built
        // directly here: the rule under test is what Return does.
        engine.append_text("1");
        assert_eq!(
            engine.candidate_texts.first().map(String::as_str),
            Some("1password"),
            "the English word heads the list: {:?}",
            engine.candidate_texts
        );

        match engine.process_key(0xFF0D, 0, true) {
            KeyAction::Commit(text) => assert_eq!(text, "1"),
            other => panic!("Return must commit the raw input, got {other:?}"),
        }
    }

    /// The frontend appends punctuation to the composition instead of
    /// committing the phrase: typing after the mark keeps composing
    /// (`ni，hao`), so a queued mark never fills in a half-typed code.
    #[test]
    fn punctuation_mark_joins_the_composition() {
        let mut engine = PinyinEngine::new(make_test_dictionary());
        for ch in "ni".chars() {
            engine.process_key(ch as u32, 0, true);
        }
        assert!(matches!(engine.append_text("，"), KeyAction::Update { .. }));
        assert_eq!(engine.input, "ni，");

        for ch in "hao".chars() {
            let action = engine.process_key(ch as u32, 0, true);
            assert!(
                !matches!(action, KeyAction::Commit(_)),
                "typing {ch:?} must not commit: {action:?}"
            );
        }
        assert_eq!(engine.input, "ni，hao");
        assert!(
            engine.context().get_preedit().text.contains('，'),
            "the mark stays visible: {:?}",
            engine.context().get_preedit().text
        );
    }
}
