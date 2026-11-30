//! 一条输入上下文的前端无关实现。
//!
//! `Session` 是一个 `PinyinEngine` + 配置 + 密码框/全角/标点这些“前端也要懂”的
//! 状态的组合，对外只暴露**按键进、动作出**：
//!
//! ```text
//! 前端（IBus / Wayland / 未来的 macOS-IMK）
//!        │  key(keyval, state, is_press)
//!        ▼
//!     Session ──► PinyinEngine（唯一权威状态）
//!        │
//!        └─► Action::Forward / Consumed / Commit(text)
//!             + view()  ← 预编辑 + 当前页候选，纯投影
//! ```
//!
//! 为什么要有这一层：IBus 前端和 Wayland 前端要保证**同一个按键产生同一个结果**
//! （同样的 Shift 切换、同样的全角标点、同样的密码框保护）。任何一处复制粘贴
//! 都会让两边的行为慢慢漂移，而这类 bug 用户会立刻发现。

pub mod dict;

use std::sync::{Arc, Mutex, MutexGuard};

use mojia_ime_config::Config;
use mojia_ime_core::algo::punctuation::{punctuation, to_full_width, QuoteState};
use mojia_ime_core::dict::user_dictionary::UserDictionary;
use mojia_ime_core::gear::SharedPersonalGrammar;
use mojia_ime_core::{DictionarySet, Engine as _, KeyAction, PinyinEngine};

// `IBusInputPurpose` / `IBusInputHints` values we care about (ibus 1.5).
// Wayland's `zwp_text_input_v3.content_hint` uses the *same* numbers for
// `PASSWORD`/`PIN`-equivalent semantics only by coincidence, so frontends pass
// their own (purpose, hints) pair through [`Session::set_content_type`].
pub const INPUT_PURPOSE_PASSWORD: u32 = 8;
pub const INPUT_PURPOSE_PIN: u32 = 9;
pub const INPUT_HINT_PRIVATE: u32 = 1 << 11;

/// Password/PIN fields: the client asked us not to compose or remember
/// anything. GTK/Qt report this through `SetContentType` (IBus) or
/// `zwp_text_input_v3.set_content_type` (Wayland).
pub fn is_sensitive_content(purpose: u32, hints: u32) -> bool {
    matches!(purpose, INPUT_PURPOSE_PASSWORD | INPUT_PURPOSE_PIN) || hints & INPUT_HINT_PRIVATE != 0
}

/// What a key press asks the frontend to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Not ours: let the application have the key.
    Forward,
    /// Swallowed; re-render the UI.
    Consumed,
    /// Insert this text, then re-render.
    Commit(String),
}

/// One coherent snapshot of what the candidate panel should display.
///
/// Produced by [`Session::view`] from the core context. Frontends compare
/// consecutive snapshots and only send what changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct View {
    /// Inline preedit text (raw input or composition preedit).
    pub preedit: String,
    /// Caret position inside `preedit`, in characters.
    pub caret: u32,
    pub preedit_visible: bool,
    /// Candidates of the *current page*, with comments appended.
    pub items: Vec<String>,
    /// Highlighted candidate inside `items`.
    pub cursor: u32,
    pub lookup_visible: bool,
}

impl View {
    /// Whether anything is being displayed at all.
    pub fn is_empty(&self) -> bool {
        self.preedit.is_empty() && self.items.is_empty()
    }
}

/// A single input context: the only authoritative state of one focus owner.
pub struct Session {
    engine: PinyinEngine,
    config: Arc<Mutex<Config>>,
    /// Alternating state for “ ” / ‘ ’.
    quotes: QuoteState,
    /// `(purpose, hints)` as reported by the focused field (IBus frontend).
    content_type: (u32, u32),
    /// Explicit override used by the Wayland frontend, whose enums differ.
    sensitive_override: Option<bool>,
    /// Mode to restore once a password field loses focus.
    ascii_before_sensitive: Option<bool>,
}

impl Session {
    pub fn new(
        dictionaries: Option<Arc<DictionarySet>>,
        user_dict: Option<Arc<std::sync::RwLock<UserDictionary>>>,
        personal_grammar: Option<SharedPersonalGrammar>,
        config: Arc<Mutex<Config>>,
    ) -> Self {
        let config_snapshot = lock(&config).clone();
        let mut engine = match dictionaries {
            Some(dictionaries) => {
                PinyinEngine::with_dictionaries_shared(dictionaries, schema_from_config(&config_snapshot))
            }
            None => PinyinEngine::with_schema_shared(None, schema_from_config(&config_snapshot)),
        };
        apply_context_options(&mut engine, &config_snapshot);
        if let Some(user_dict) = &user_dict {
            engine.set_user_dictionary(Arc::clone(user_dict));
        }
        if let Some(model) = &personal_grammar {
            engine.set_personal_grammar(Arc::clone(model));
        }

        Self {
            engine,
            config,
            quotes: QuoteState::default(),
            content_type: (0, 0),
            sensitive_override: None,
            ascii_before_sensitive: None,
        }
    }

    // ── Configuration ──────────────────────────────────────────────────

    pub fn config(&self) -> Arc<Mutex<Config>> {
        Arc::clone(&self.config)
    }

    pub fn page_size(&self) -> usize {
        lock(&self.config).menu.page_size.max(1)
    }

    pub fn full_width(&self) -> bool {
        lock(&self.config).full_width()
    }

    pub fn full_punct(&self) -> bool {
        lock(&self.config).full_punct()
    }

    pub fn update_config(&self, update: impl FnOnce(&mut Config)) -> Config {
        let snapshot = {
            let mut config = lock(&self.config);
            update(&mut config);
            config.clone()
        };
        if let Err(err) = snapshot.save() {
            tracing::warn!(error = %err, "failed to save config");
        }
        snapshot
    }

    /// Pick up changes written by the settings dialog.
    pub fn reload_config(&mut self) {
        let loaded = Config::load();
        *lock(&self.config) = loaded.clone();
        apply_context_options(&mut self.engine, &loaded);
    }

    /// Flip between 中 and A (the panel's `InputMode` property).
    pub fn toggle_ascii(&mut self) -> (bool, String) {
        let ascii = !self.engine.context().get_option("ascii_mode");
        self.engine.context_mut().set_option("ascii_mode", ascii);
        (ascii, self.engine.schema().schema_name.clone())
    }

    /// `(ascii_mode, schema_name)` as currently known to the core.
    pub fn mode(&self) -> (bool, String) {
        (
            self.engine.context().get_option("ascii_mode"),
            self.engine.schema().schema_name.clone(),
        )
    }

    // ── Sensitive fields ───────────────────────────────────────────────

    /// `(purpose, hints)` as last reported by the focused field.
    pub fn content_type(&self) -> (u32, u32) {
        self.content_type
    }

    /// Whether the focused field asked for no composition (password/PIN).
    pub fn is_sensitive(&self) -> bool {
        self.sensitive_override
            .unwrap_or_else(|| is_sensitive_content(self.content_type.0, self.content_type.1))
    }

    /// Force ASCII while a sensitive field has focus, then restore the user's
    /// own mode. The user's preference (Shift/CapsLock/`InputMode`) is saved
    /// and put back when the field goes away.
    pub fn apply_forced_ascii(&mut self) {
        let sensitive = self.is_sensitive();
        let ctx = self.engine.context_mut();
        if sensitive {
            if self.ascii_before_sensitive.is_none() {
                self.ascii_before_sensitive = Some(ctx.get_option("ascii_mode"));
            }
            ctx.set_option("ascii_mode", true);
        } else if let Some(previous) = self.ascii_before_sensitive.take() {
            ctx.set_option("ascii_mode", previous);
        }
    }

    /// Record a new content type and apply its mode. Returns `true` when the
    /// field just became sensitive (any pending composition was dropped).
    pub fn set_content_type(&mut self, purpose: u32, hints: u32) -> bool {
        let was_sensitive = self.is_sensitive();
        self.content_type = (purpose, hints);
        self.apply_sensitive(is_sensitive_content(purpose, hints), was_sensitive)
    }

    /// Same, for frontends whose "is this a secret field" bit does not map to
    /// IBus' `(purpose, hints)` pair (Wayland's `zwp_text_input_v3` has its own
    /// enums).
    pub fn set_sensitive(&mut self, sensitive: bool) -> bool {
        let was_sensitive = self.is_sensitive();
        self.sensitive_override = Some(sensitive);
        self.apply_sensitive(sensitive, was_sensitive)
    }

    fn apply_sensitive(&mut self, sensitive: bool, was_sensitive: bool) -> bool {
        self.apply_forced_ascii();
        if sensitive && !was_sensitive {
            // Never commit a half-typed composition into a password field.
            self.engine.reset();
            true
        } else {
            false
        }
    }

    // ── Key path ───────────────────────────────────────────────────────

    /// One key event from the frontend.
    ///
    /// * `keyval`  – X11/IBus style keysym (`0x20..0x7e` for ASCII)
    /// * `state`   – IBus modifier bits (`1<<0` shift, `1<<2` control, …)
    /// * `is_press`– releases matter: `ascii_composer` toggles on lone Shift
    pub fn key(&mut self, keyval: u32, state: u32, is_press: bool) -> Action {
        let action = self.engine.process_key(keyval, state, is_press);
        self.post_process(keyval, is_press, action)
    }

    /// Run a synthetic key through the core (panel paging, arrow keys).
    pub fn key_synthetic(&mut self, keyval: u32) -> Action {
        let action = self.engine.process_key(keyval, 0, true);
        self.post_process(keyval, true, action)
    }

    /// Select a candidate by its index inside the current page.
    pub fn select_in_page(&mut self, page_index: usize) -> Action {
        let page_size = self.page_size();
        let highlighted = self.engine.selected_candidate_index();
        let page_start = (highlighted / page_size) * page_size;
        match self.engine.choose_candidate(page_start + page_index) {
            KeyAction::Commit(text) => Action::Commit(text),
            KeyAction::Forward => Action::Forward,
            _ => Action::Consumed,
        }
    }

    pub fn reset(&mut self) {
        self.engine.reset();
    }

    // ── Read-only access for tests and advanced frontends ──────────────

    pub fn context(&self) -> &mojia_ime_core::Context {
        self.engine.context()
    }

    pub fn context_mut(&mut self) -> &mut mojia_ime_core::Context {
        self.engine.context_mut()
    }

    pub fn highlight_candidate(&mut self, index: usize) -> bool {
        self.engine.highlight_candidate(index)
    }

    pub fn selected_candidate_index(&self) -> usize {
        self.engine.selected_candidate_index()
    }

    pub fn candidate_strings(&self) -> Vec<String> {
        self.engine.candidate_strings()
    }

    /// The whole UI state, projected from the core.
    pub fn view(&self) -> View {
        render(&self.engine)
    }

    // ── Internals ──────────────────────────────────────────────────────

    /// Apply the full-width transformation to committed text, and turn keys
    /// the core rejected into explicit commits (full-width/punctuation).
    fn post_process(&mut self, keyval: u32, is_press: bool, action: KeyAction) -> Action {
        let action = if is_press && matches!(action, KeyAction::Forward) {
            match self.direct_commit(keyval) {
                Some(text) => KeyAction::Commit(text),
                None => action,
            }
        } else {
            action
        };
        match action {
            KeyAction::Forward => Action::Forward,
            KeyAction::Commit(text) => Action::Commit(if self.full_width() {
                to_full_width(&text)
            } else {
                text
            }),
            // `Update` payloads are ignored on purpose: the frontend renders
            // from `view()`, not from whatever the core happened to return.
            KeyAction::Consumed | KeyAction::Update { .. } => Action::Consumed,
        }
    }

    /// Convert a printable key the core rejected into an explicit commit
    /// (full-width ASCII or full-width punctuation).
    fn direct_commit(&mut self, keyval: u32) -> Option<String> {
        if !(0x20..=0x7e).contains(&keyval) {
            return None;
        }
        let ch = char::from_u32(keyval)?;
        let key = ch.to_string();
        let (full_width, full_punct, half_override, full_override) = {
            let config = lock(&self.config);
            (
                config.full_width(),
                config.full_punct(),
                config.punctuator.half_shape.get(&key).cloned(),
                config.punctuator.full_shape.get(&key).cloned(),
            )
        };
        let ascii_mode = self.engine.context().get_option("ascii_mode");

        if ascii_mode {
            if full_width {
                return Some(to_full_width(&ch.to_string()));
            }
            return None;
        }

        if !full_punct {
            return None;
        }
        let mapped = if let Some(extra) = if full_width { full_override } else { half_override } {
            // User override from `punctuator.half_shape` / `full_shape`.
            extra
        } else if ch == '\'' || ch == '"' {
            // Quotes alternate (open/close) and keep their own state.
            punctuation(ch, full_width, &mut self.quotes)?.to_string()
        } else {
            let table = mojia_ime_core::resource::shared_punct_table();
            punctuation_commit(&table, ch, full_width)?
        };

        let mut text = String::new();
        if self.engine.context().is_composing() {
            // Commit the pending selection (or the raw code) first, like
            // rime's punctuator does.
            if let Some(first) = self.engine.candidate_strings().first().cloned() {
                text.push_str(&first);
            } else {
                text.push_str(&self.engine.context().input);
            }
            self.engine.reset();
        }
        text.push_str(&mapped);
        Some(text)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Caret position in characters, clamped to a character boundary.
fn caret_chars(text: &str, byte_pos: usize) -> u32 {
    let mut end = byte_pos.min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].chars().count() as u32
}

/// Text a punctuation key commits, from the loaded punctuation table.
///
/// Quotes alternate between open and close and are handled separately (they
/// own a [`QuoteState`]); an alternating definition commits its first variant,
/// as rime does for a key without a candidate window.
pub fn punctuation_commit(
    table: &mojia_ime_core::gear::PunctTable,
    ch: char,
    full_shape: bool,
) -> Option<String> {
    use mojia_ime_core::gear::Punctuation;
    match table.shape(full_shape).get(&ch.to_string()) {
        Some(Punctuation::Commit(text)) => Some(text.clone()),
        Some(Punctuation::Alternate(items)) => items.first().cloned(),
        Some(Punctuation::Pair(open, _)) => Some(open.clone()),
        None => None,
    }
}

/// Project the core state onto the panel's model.
///
/// The page is derived from the highlighted candidate, which the core's
/// selector keeps inside the current page, so no frontend needs paging state
/// of its own.
pub fn render(engine: &PinyinEngine) -> View {
    let ctx = engine.context();
    let preedit = ctx.get_preedit();
    let (text, caret_bytes) = if preedit.text.is_empty() {
        (ctx.input.clone(), ctx.input.len())
    } else {
        let caret = preedit.caret_pos.min(preedit.text.len());
        (preedit.text, caret)
    };
    if text.is_empty() {
        return View::default();
    }

    let candidates = engine.candidate_strings();
    let comments = engine.candidate_comments();
    let highlighted = engine.selected_candidate_index();
    let highlighted = if candidates.is_empty() {
        0
    } else {
        highlighted.min(candidates.len() - 1)
    };

    // The whole candidate list, not just the current page: both GNOME Shell's
    // IBus panel and our own popup compute pages from `page_size`, and sending
    // a single page made GNOME's pager disappear even though the engine could
    // page. Frontends slice it themselves.
    let items: Vec<String> = candidates
        .iter()
        .enumerate()
        .map(|(index, text)| {
            let comment = comments.get(index).map(String::as_str).unwrap_or("");
            if comment.is_empty() || comment == text {
                text.clone()
            } else {
                format!("{text}  {comment}")
            }
        })
        .collect();

    View {
        caret: caret_chars(&text, caret_bytes),
        preedit: text,
        preedit_visible: true,
        cursor: highlighted as u32,
        lookup_visible: !items.is_empty(),
        items,
    }
}

pub fn apply_context_options(engine: &mut PinyinEngine, config: &Config) {
    let ctx = engine.context_mut();
    ctx.set_option("ascii_mode", config.switches.ascii_mode);
    ctx.set_option("full_shape", config.switches.full_shape);
    ctx.set_option("ascii_punct", config.switches.ascii_punct);
    ctx.set_option("traditionalization", config.switches.traditionalization);
    // librime's own name for the same switch; kept so a config that uses
    // `option_name: simplification` keeps working.
    ctx.set_option("simplification", config.switches.traditionalization);
    ctx.set_option("emoji", config.switches.emoji);
}

fn bool_str(value: bool) -> &'static str {
    if value {
        "true"
    } else {
        "false"
    }
}

/// Translate Mojia's own configuration into the core's component schema.
pub fn schema_from_config(config: &Config) -> mojia_ime_core::Schema {
    use mojia_ime_core::gear::TranslatorOptions;


    let mut schema = mojia_ime_core::Schema::new("pinyin");
    schema.schema_name = "拼音".to_string();
    schema.page_size = config.menu.page_size;
    schema.max_candidates = config.menu.max_candidates;
    schema.grammar = config.script_translator.grammar;
    schema.select_keys = config.menu.select_keys.clone();
    schema.engine_processors = config.engine.processors.clone();
    schema.engine_segmentors = config.engine.segmentors.clone();
    schema.engine_translators = config.engine.translators.clone();
    schema.engine_filters = config.engine.filters.clone();
    schema.speller_alphabet = config.speller.alphabet.clone();
    schema.speller_initials = config.speller.initials.clone();
    schema.speller_delimiter = config.speller.delimiter.clone();
    schema.speller_algebra = config.speller.algebra.clone();
    schema.date_triggers = Some(mojia_ime_core::gear::DateTriggers {
        date: config.date_translator.date.clone(),
        time: config.date_translator.time.clone(),
        week: config.date_translator.week.clone(),
        datetime: config.date_translator.datetime.clone(),
        timestamp: config.date_translator.timestamp.clone(),
        date_zh: config.date_translator.date_zh.clone(),
        date_en: config.date_translator.date_en.clone(),
    });
    schema.lunar_trigger = config.lunar.trigger.clone();
    schema.lunar_template = config.lunar.template.clone();
    schema.pin_candidates = config.pin_candidate.pins.clone();
    schema.reduce_english_index = config.reduce_english.index;
    schema.reduce_english_words = config.reduce_english.words.clone();
    // Conversion filters read `<instance>/<key>`; the instance names are the
    // same ones rime-ice uses (`simplifier`, `emoji`).
    for (instance, conversion) in [("simplifier", &config.simplifier), ("emoji", &config.emoji)] {
        schema.set(
            &format!("{instance}/opencc_config"),
            &conversion.opencc_config,
        );
        schema.set(&format!("{instance}/option_name"), &conversion.option_name);
        schema.set(&format!("{instance}/tips"), &conversion.tips);
        schema.set(
            &format!("{instance}/show_in_comment"),
            bool_str(conversion.show_in_comment),
        );
        schema.set(
            &format!("{instance}/inherit_comment"),
            bool_str(conversion.inherit_comment),
        );
        schema.set(&format!("{instance}/random"), bool_str(conversion.random));
        if !conversion.tags.is_empty() {
            schema.set(&format!("{instance}/tags"), &conversion.tags.join(" "));
        }
        if !conversion.excluded_types.is_empty() {
            schema.set(
                &format!("{instance}/excluded_types"),
                &conversion.excluded_types.join(" "),
            );
        }
    }
    schema.translator_options = TranslatorOptions {
        enable_completion: config.script_translator.enable_completion,
        enable_sentence: config.script_translator.enable_sentence,
        enable_user_dict: config.script_translator.enable_user_dict,
        initial_quality: config.script_translator.initial_quality,
        word_penalty: config.script_translator.word_penalty,
        spelling_hints: config.script_translator.spelling_hints,
        algebra: config.speller.algebra.clone(),
        delimiters: config.speller.delimiter.clone(),
        ..TranslatorOptions::default()
    };
    // `table_translator@melt_eng` / `table_translator@custom_phrase`: each one
    // queries its own dictionary with its own quality, and the menu merges the
    // results by candidate quality.
    for (name, instance) in &config.translators {
        schema.translator_instances.insert(
            name.clone(),
            mojia_ime_core::TranslatorInstance {
                dictionary: Some(instance.dictionary.clone()),
                options: TranslatorOptions {
                    enable_completion: instance.enable_completion,
                    enable_sentence: instance.enable_sentence,
                    enable_user_dict: instance.enable_user_dict,
                    initial_quality: instance.initial_quality,
                    algebra: config.speller.algebra.clone(),
                    delimiters: config.speller.delimiter.clone(),
                    ..TranslatorOptions::default()
                },
            },
        );
    }
    schema
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensitive_content_matches_ibus_constants() {
        assert!(is_sensitive_content(INPUT_PURPOSE_PASSWORD, 0));
        assert!(is_sensitive_content(INPUT_PURPOSE_PIN, 0));
        assert!(is_sensitive_content(0, INPUT_HINT_PRIVATE));
        assert!(!is_sensitive_content(0, 0));
        assert!(!is_sensitive_content(1, 0));
    }

    #[test]
    fn caret_is_counted_in_characters() {
        assert_eq!(caret_chars("ni hao", 6), 6);
        assert_eq!(caret_chars("你好", 3), 1);
        // Mid-character: clamped back to the previous boundary instead of
        // panicking (a caret inside a 3-byte CJK glyph reports 0).
        assert_eq!(caret_chars("你好", 2), 0);
        assert_eq!(caret_chars("你好", 4), 1);
    }
}
