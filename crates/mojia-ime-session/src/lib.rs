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
mod mode_switch;

use std::sync::{Arc, Mutex, MutexGuard};

use mojia_ime_config::Config;
use mojia_ime_core::algo::punctuation::{punctuation, to_full_width, QuoteState};
use mojia_ime_core::dict::user_dictionary::UserDictionary;
use mojia_ime_core::gear::SharedPersonalGrammar;
use mojia_ime_core::{DictionarySet, Engine as _, KeyAction, PinyinEngine};

use mode_switch::{ModeSwitch, Observation};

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

/// A punctuation key typed while composing.
///
/// Nothing is committed yet: rime's punctuator commits the composition as
/// soon as a punctuation key arrives, which turns a half-typed code into text
/// the user never asked for. Mojia holds the punctuation here and appends it
/// when the user commits the composition (digit, Space, Return or a click).
#[derive(Debug, Clone)]
struct PendingPunct {
    /// The text to append to the committed composition.
    text: String,
    /// Quote alternation state *before* this key: a queued `'` that gets
    /// dropped (Backspace/Escape) must not flip the next quote to `’`.
    quotes: QuoteState,
}

/// A single input context: the only authoritative state of one focus owner.
pub struct Session {
    engine: PinyinEngine,
    config: Arc<Mutex<Config>>,
    /// Alternating state for “ ” / ‘ ’.
    quotes: QuoteState,
    /// Punctuation waiting for the composition to be committed.
    pending_punct: Option<PendingPunct>,
    /// `(purpose, hints)` as reported by the focused field (IBus frontend).
    content_type: (u32, u32),
    /// Explicit override used by the Wayland frontend, whose enums differ.
    sensitive_override: Option<bool>,
    /// Mode to restore once a password field loses focus.
    ascii_before_sensitive: Option<bool>,
    /// High-priority Shift-tap detector (independent of composition).
    mode_switch: ModeSwitch,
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
        engine
            .context_mut()
            .set_option("ascii_mode", config_snapshot.switches.ascii_mode);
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
            pending_punct: None,
            content_type: (0, 0),
            sensitive_override: None,
            ascii_before_sensitive: None,
            mode_switch: ModeSwitch::default(),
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
    ///
    /// The runtime Chinese/ASCII mode is session state, not a config option:
    /// reloading settings must not reset a mode the user switched with Shift.
    pub fn reload_config(&mut self) {
        let loaded = Config::load();
        *lock(&self.config) = loaded.clone();
        apply_context_options(&mut self.engine, &loaded);
    }

    /// Set the runtime Chinese/ASCII mode. The context option is kept in sync
    /// for the core's processors, but `Session` is where the mode lives.
    pub fn set_ascii_mode(&mut self, ascii: bool) {
        self.engine.context_mut().set_option("ascii_mode", ascii);
    }

    /// Flip between 中 and A (the panel's `InputMode` property).
    pub fn toggle_ascii(&mut self) -> (bool, String) {
        let ascii = !self.engine.context().get_option("ascii_mode");
        self.set_ascii_mode(ascii);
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
        if sensitive {
            if self.ascii_before_sensitive.is_none() {
                self.ascii_before_sensitive = Some(self.engine.context().get_option("ascii_mode"));
            }
            self.set_ascii_mode(true);
        } else if let Some(previous) = self.ascii_before_sensitive.take() {
            self.set_ascii_mode(previous);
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
            self.reset();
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
        // Mode switching is deliberately first: it must not be affected by
        // pending punctuation, composition, the processor chain or config.
        let mode = self.observe_mode_event(keyval, state, is_press);
        if mode.handled {
            // Keep the application seeing the Shift key itself; the mode
            // change is projected through `mode()` / `InputMode`.
            return Action::Forward;
        }

        // A queued punctuation only makes sense at the end of the pending text:
        // selection keys commit it through the normal path, anything that would
        // add to the input commits the phrase first (see `finalize_pending`).
        if is_press && self.pending_punct.is_some() {
            match keyval {
                // Backspace takes the queued punctuation back first.
                0xFF08 | 0x0008 => {
                    self.drop_pending_punct();
                    return Action::Consumed;
                }
                0xFF1B => self.drop_pending_punct(),
                // Selection keys: the core commits, `post_process` appends.
                0x0020 | 0xFF20 | 0x000D | 0xFF0D => {}
                // A digit past the last candidate becomes literal text in the
                // composition, so it finishes the queued phrase first.
                0x0030..=0x0039 if self.digit_selects(keyval) => {}
                // `-` / `=` page the menu; they are punctuation only without one.
                0x002D | 0x003D if self.engine.context().has_menu() => {}
                // Navigation and modifier keys leave the composition alone.
                keyval if keeps_pending_punct(keyval) => {}
                _ => return self.finalize_pending(keyval, state, is_press),
            }
        }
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
            KeyAction::Commit(text) => Action::Commit(self.append_pending(text)),
            KeyAction::Forward => Action::Forward,
            _ => Action::Consumed,
        }
    }

    pub fn reset(&mut self) {
        self.mode_switch.reset();
        self.drop_pending_punct();
        self.engine.reset();
    }

    /// Focus left this input context: drop any half-finished Shift tap so it
    /// cannot leak into the next field/window.
    pub fn focus_out(&mut self) {
        self.mode_switch.reset();
    }

    /// Feed a key event to the high-priority mode detector without running the
    /// composition pipeline. Used by frontends for events they already know
    /// belong to the application (shortcuts, ignored modifiers).
    /// Returns `true` when the mode changed.
    pub fn observe_key(&mut self, keyval: u32, state: u32, is_press: bool) -> bool {
        self.observe_mode_event(keyval, state, is_press).toggled
    }

    /// Drop a pending Shift tap without toggling (e.g. while a sensitive field
    /// has focus and keys are not passed to the engine at all).
    pub fn cancel_mode_gesture(&mut self) {
        self.mode_switch.reset();
    }

    fn observe_mode_event(&mut self, keyval: u32, state: u32, is_press: bool) -> Observation {
        let observation = self.mode_switch.observe(keyval, state, is_press);
        if observation.toggled {
            let next = !self.engine.context().get_option("ascii_mode");
            self.set_ascii_mode(next);
        }
        observation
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

    /// Whether a digit key picks an existing candidate, as opposed to joining
    /// the composition as literal text.
    fn digit_selects(&self, keyval: u32) -> bool {
        let index = match keyval {
            0x0030 => 9,
            digit => (digit - 0x0031) as usize,
        };
        index < self.engine.candidate_strings().len()
    }

    /// The whole UI state, projected from the core.
    pub fn view(&self) -> View {
        render(
            &self.engine,
            self.pending_punct
                .as_ref()
                .map(|pending| pending.text.as_str()),
        )
    }

    // ── Internals ──────────────────────────────────────────────────────

    /// Turn keys the core rejected into punctuation, and attach a queued
    /// punctuation to whatever the core committed.
    fn post_process(&mut self, keyval: u32, is_press: bool, action: KeyAction) -> Action {
        let action = if is_press && matches!(action, KeyAction::Forward) {
            let quoting = self.engine.context().is_composing();
            let quotes_before = self.quotes;
            match self.punctuation_text(keyval, quoting) {
                Some(text) if quoting => {
                    // No auto-fill: hold the punctuation until the user picks
                    // a candidate. The view shows it behind the composition.
                    self.pending_punct = Some(PendingPunct {
                        text,
                        quotes: quotes_before,
                    });
                    return Action::Consumed;
                }
                Some(text) => KeyAction::Commit(text),
                None => action,
            }
        } else {
            action
        };
        match action {
            KeyAction::Forward => Action::Forward,
            KeyAction::Commit(text) => Action::Commit(self.append_pending(text)),
            // `Update` payloads are ignored on purpose: the frontend renders
            // from `view()`, not from whatever the core happened to return.
            KeyAction::Consumed | KeyAction::Update { .. } => Action::Consumed,
        }
    }

    /// Text a printable key the core rejected stands for: full-width ASCII in
    /// ASCII mode, an ASCII mark when punctuation is set to `ascii`, otherwise
    /// the Chinese mark from the punctuation table.
    ///
    /// `composing` tells whether there is a composition to queue the mark
    /// behind. Without one, ASCII punctuation is left to the application.
    fn punctuation_text(&mut self, keyval: u32, composing: bool) -> Option<String> {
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
            return full_width.then(|| to_full_width(&ch.to_string()));
        }

        if !full_punct {
            if !composing {
                // ASCII punctuation is the application's: pass the key along.
                return None;
            }
            // While composing it is queued like a Chinese mark, keeping its
            // ASCII shape (letters and digits are never marks).
            let table = mojia_ime_core::resource::shared_punct_table();
            return table.contains_key(ch).then_some(ch.to_string());
        }
        let mapped = if let Some(extra) = if full_width {
            full_override
        } else {
            half_override
        } {
            // User override from `punctuator.half_shape` / `full_shape`.
            extra
        } else if ch == '\'' || ch == '"' {
            // Quotes alternate (open/close) and keep their own state.
            punctuation(ch, full_width, &mut self.quotes)?.to_string()
        } else {
            let table = mojia_ime_core::resource::shared_punct_table();
            punctuation_commit(&table, ch, full_width)?
        };
        if !composing && mapped == ch.to_string() {
            // Nothing to convert (`@` stays `@`): leave the key to the
            // application instead of committing the same byte back. Anything
            // shaped differently (`,` → `，`, `a` → `ａ`) still goes through.
            return None;
        }
        Some(mapped)
    }

    /// Attach the queued punctuation to a text the user just committed.
    fn append_pending(&mut self, text: String) -> String {
        let mut text = if self.full_width() {
            to_full_width(&text)
        } else {
            text
        };
        if let Some(pending) = self.pending_punct.take() {
            text.push_str(&pending.text);
        }
        text
    }

    /// Drop the queued punctuation without committing anything (Backspace,
    /// Escape, reset).
    fn drop_pending_punct(&mut self) {
        if let Some(pending) = self.pending_punct.take() {
            self.quotes = pending.quotes;
        }
    }

    /// The user typed something after the queued punctuation: the mark joins
    /// the composition and the key is processed normally.
    ///
    /// Nothing is committed — the phrase and the mark stay in the composition
    /// until the user picks a candidate (digit, Space, Return or a click).
    fn finalize_pending(&mut self, keyval: u32, state: u32, is_press: bool) -> Action {
        if let Some(pending) = self.pending_punct.take() {
            // The mark is real input now, so the quote alternation stays
            // advanced (it is only rolled back when the mark is dropped).
            self.engine.append_text(&pending.text);
        }
        let action = self.engine.process_key(keyval, state, is_press);
        self.post_process(keyval, is_press, action)
    }
}

/// Keys that never touch the composition text: navigation, editing, function
/// and modifier keys. Return, Space, Backspace and Escape are handled by the
/// caller (commit or cancel) and are listed here only for completeness.
fn keeps_pending_punct(keyval: u32) -> bool {
    const COMMIT_KEYS: &[u32] = &[
        0xFF08, // BackSpace
        0xFF0A, // Linefeed
        0xFF0D, // Return
        0xFF1B, // Escape
        0xFF20, // Space (IBus' keysym for Space)
    ];
    keyval >= 0xFF00 && !COMMIT_KEYS.contains(&keyval)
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
/// of its own. `pending_punct` is the punctuation queued behind the
/// composition (see [`Session::key`]): it is shown at the end of the preedit
/// and after every candidate, which is exactly what a selection will commit.
pub fn render(engine: &PinyinEngine, pending_punct: Option<&str>) -> View {
    let ctx = engine.context();
    let preedit = ctx.get_preedit();
    let (mut text, mut caret_bytes) = if preedit.text.is_empty() {
        (ctx.input.clone(), ctx.input.len())
    } else {
        let caret = preedit.caret_pos.min(preedit.text.len());
        (preedit.text, caret)
    };
    if let Some(punct) = pending_punct {
        text.push_str(punct);
        caret_bytes = text.len();
    }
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
            let mut display = text.clone();
            if let Some(punct) = pending_punct {
                display.push_str(punct);
            }
            let comment = comments.get(index).map(String::as_str).unwrap_or("");
            if comment.is_empty() || comment == text {
                display
            } else {
                format!("{display}  {comment}")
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
    // `ascii_mode` is runtime session state, initialized once in `Session::new`
    // and owned by Shift / the InputMode property; reloading config must not
    // overwrite it (see `Session::reload_config`).
    let ctx = engine.context_mut();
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

    // ── Punctuation waits for the user ────────────────────────────────

    use std::sync::atomic::{AtomicU64, Ordering};

    const MINI_DICT: &str = include_str!("../../../data/ime/mini.dict.yaml");
    static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

    /// A session backed by the bundled mini dictionary; `ascii_punct` picks
    /// ASCII marks instead of Chinese ones.
    fn mini_session(ascii_punct: bool) -> Session {
        use mojia_ime_core::Dictionary;
        use std::sync::Arc;

        let unique = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "mojia-session-test-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("mini.dict.yaml");
        std::fs::write(&source, MINI_DICT).unwrap();
        let compiled = mojia_ime_core::compile_dict(&source, &dir).unwrap();
        let dictionary = Arc::new(Dictionary::from_compiled(&compiled));
        let dictionaries = Arc::new(DictionarySet::single(dictionary));
        let _ = std::fs::remove_dir_all(&dir);

        let mut config = Config::default();
        config.set_full_punct(!ascii_punct);
        Session::new(
            Some(dictionaries),
            None,
            None,
            Arc::new(std::sync::Mutex::new(config)),
        )
    }

    fn type_keys(session: &mut Session, keys: &str) -> Vec<Action> {
        keys.chars()
            .map(|ch| session.key(ch as u32, 0, true))
            .collect()
    }

    /// Typing `,` while composing must not fill in the half-typed code: the
    /// mark is queued, shown behind the composition, and committed together
    /// with the candidate the user picks.
    #[test]
    fn punctuation_waits_for_the_composition() {
        let mut session = mini_session(false);
        let actions = type_keys(&mut session, "nihao,");
        assert!(
            actions
                .iter()
                .all(|action| !matches!(action, Action::Commit(_))),
            "nothing may be committed while typing: {actions:?}"
        );

        let view = session.view();
        assert_eq!(view.preedit, "ni hao，");
        assert_eq!(view.items.first().map(String::as_str), Some("你好，"));

        assert_eq!(
            session.key(0x20, 0, true), // Space
            Action::Commit("你好，".into())
        );
        assert!(session.view().is_empty());
    }

    // ── Nothing composes on its own ──────────────────────────────────

    /// A capital letter opens the panel with the letter itself; a digit or a
    /// symbol at the start is the application's.
    #[test]
    fn capital_letters_compose_and_digits_do_not() {
        let mut session = mini_session(false);

        assert_eq!(session.key(b'5' as u32, 0, true), Action::Forward);
        assert_eq!(session.key(b'@' as u32, 0, true), Action::Forward);
        assert!(session.view().is_empty());

        assert_eq!(session.key(b'A' as u32, 0, true), Action::Consumed);
        let view = session.view();
        assert_eq!(view.preedit, "A");
        assert_eq!(view.items.first().map(String::as_str), Some("A"));

        assert_eq!(
            session.key(0x20, 0, true),
            Action::Commit("A".into()),
            "Space picks the letter the user typed"
        );
        assert!(session.view().is_empty());
    }

    /// A second queued mark ends up *inside* the input, so the composition is
    /// no longer ASCII. Backspace must remove a whole character there: a byte
    /// count panicked inside the D-Bus method, the caller waited 15 s for a
    /// reply, and the input context stayed dead for every later key.
    #[test]
    fn backspace_over_multibyte_marks_removes_one_character() {
        let mut session = mini_session(false);
        type_keys(&mut session, "sp[[[");
        assert_eq!(session.view().preedit, "sp【【【");

        for expected in ["sp【【", "sp【", "sp", "s", ""] {
            assert_eq!(session.key(0xFF08, 0, true), Action::Consumed);
            assert_eq!(session.view().preedit, expected);
        }
        assert!(session.view().is_empty());
        assert_eq!(session.key(0xFF08, 0, true), Action::Forward);
    }

    /// Backspace takes the queued mark back first, then the code.
    #[test]
    fn backspace_takes_the_queued_punctuation_back() {
        let mut session = mini_session(false);
        type_keys(&mut session, "nihao,");
        assert_eq!(session.key(0xFF08, 0, true), Action::Consumed);
        let view = session.view();
        assert_eq!(view.preedit, "ni hao");
        assert_eq!(view.items.first().map(String::as_str), Some("你好"));
    }

    /// Continuing to type after the mark keeps everything in the composition:
    /// the mark moves into the input and the next key extends it. Nothing is
    /// committed until the user picks a candidate.
    #[test]
    fn typing_after_punctuation_keeps_the_composition() {
        let mut session = mini_session(false);
        type_keys(&mut session, "nihao,");
        for ch in "hao".chars() {
            assert_eq!(session.key(ch as u32, 0, true), Action::Consumed);
        }
        let view = session.view();
        assert_eq!(view.preedit, "ni hao，hao");
        assert!(
            !view.items.is_empty(),
            "candidates for the first run stay open"
        );

        // Pick 你好, then 好: one commit with the mark in between.
        assert_eq!(session.key(0x20, 0, true), Action::Consumed);
        assert_eq!(session.view().preedit, "你好，hao");
        assert_eq!(
            session.key(0x20, 0, true),
            Action::Commit("你好，好".into())
        );
    }

    /// Without a composition there is nothing to hold back, so the mark (and
    /// nothing else) is committed right away.
    #[test]
    fn punctuation_without_a_composition_is_committed() {
        let mut session = mini_session(false);
        assert_eq!(
            session.key(b',' as u32, 0, true),
            Action::Commit("，".into())
        );
        // Quotes alternate and keep their state across commits.
        assert_eq!(
            session.key(b'\'' as u32, 0, true),
            Action::Commit("‘".into())
        );
        assert_eq!(
            session.key(b'\'' as u32, 0, true),
            Action::Commit("’".into())
        );
    }

    /// A dropped quote restores the alternation state, so Backspace does not
    /// silently flip the next quote to the closing one.
    #[test]
    fn dropped_quote_does_not_advance_the_alternation() {
        let mut session = mini_session(false);
        type_keys(&mut session, "ni");
        // `"` is not a speller delimiter: while composing it is queued.
        assert_eq!(session.key(b'"' as u32, 0, true), Action::Consumed);
        assert_eq!(session.view().preedit, "ni“");

        assert_eq!(session.key(0xFF08, 0, true), Action::Consumed);
        assert_eq!(session.view().preedit, "ni");

        // The next quote typed is still the opening one.
        assert_eq!(session.key(0x20, 0, true), Action::Commit("你".into()));
        assert_eq!(
            session.key(b'"' as u32, 0, true),
            Action::Commit("“".into())
        );
    }

    /// `ascii_punct` keeps the ASCII mark, queued exactly the same way.
    #[test]
    fn ascii_punctuation_is_queued_too() {
        let mut session = mini_session(true);
        type_keys(&mut session, "nihao,");
        let view = session.view();
        assert_eq!(view.preedit, "ni hao,");
        assert_eq!(view.items.first().map(String::as_str), Some("你好,"));
        assert_eq!(session.key(0x20, 0, true), Action::Commit("你好,".into()));
    }

    // ── Mixed input: the user's own characters are never rewritten ────

    /// A capital letter is literal text: it enters the composition as typed
    /// and is committed with it (never lowercased, committed behind the
    /// user's back or swallowed).
    #[test]
    fn uppercase_letter_stays_in_the_composition() {
        let mut session = mini_session(false);
        type_keys(&mut session, "ni");
        assert_eq!(session.key(b'A' as u32, 0, true), Action::Consumed);
        assert_eq!(session.view().preedit, "ni A");

        // Space picks 你; the `A` keeps composing; the next Space commits it.
        assert_eq!(session.key(0x20, 0, true), Action::Consumed);
        assert_eq!(session.view().preedit, "你 A");
        assert_eq!(session.key(0x20, 0, true), Action::Commit("你A".into()));
    }

    /// A digit past the last candidate is shown as literal text instead of
    /// being swallowed by the selector.
    #[test]
    fn digit_past_the_candidates_is_shown() {
        let mut session = mini_session(false);
        type_keys(&mut session, "ni");
        assert_eq!(session.key(b'5' as u32, 0, true), Action::Consumed);
        assert_eq!(session.view().preedit, "ni 5");

        assert_eq!(session.key(0x20, 0, true), Action::Consumed);
        assert_eq!(session.key(0x20, 0, true), Action::Commit("你5".into()));
    }

    /// Without a composition, ASCII punctuation belongs to the application
    /// (the IME must not swallow the key just to commit the same character).
    #[test]
    fn ascii_punctuation_without_a_composition_goes_to_the_app() {
        let mut session = mini_session(true);
        assert_eq!(session.key(b',' as u32, 0, true), Action::Forward);
    }

    // ── Shift mode switch is a high-priority, self-healing machine ────

    const SHIFT_L: u32 = 0xffe1;
    const SHIFT_MASK: u32 = 1 << 0;

    fn shift_tap(session: &mut Session) {
        assert_eq!(session.key(SHIFT_L, 0, true), Action::Forward);
        assert_eq!(session.key(SHIFT_L, SHIFT_MASK, false), Action::Forward);
    }

    #[test]
    fn shift_tap_toggles_mode_without_time_limit() {
        let mut session = mini_session(false);
        assert!(!session.mode().0);

        assert_eq!(session.key(SHIFT_L, 0, true), Action::Forward);
        // Holding Shift for a while and releasing without typing anything is
        // still a lone tap; there is no 500 ms timeout.
        std::thread::sleep(std::time::Duration::from_millis(550));
        assert_eq!(session.key(SHIFT_L, SHIFT_MASK, false), Action::Forward);
        assert!(session.mode().0);

        shift_tap(&mut session);
        assert!(!session.mode().0);
    }

    #[test]
    fn shift_mode_switch_runs_before_composition_and_punctuation() {
        let mut session = mini_session(false);
        type_keys(&mut session, "nihao");
        assert_eq!(session.key(b',' as u32, 0, true), Action::Consumed);
        assert_eq!(session.view().preedit, "ni hao，");

        shift_tap(&mut session);
        assert!(session.mode().0, "Shift must switch even while composing");
        assert_eq!(
            session.view().preedit,
            "ni hao，",
            "the composition and queued punctuation stay editable"
        );
    }

    #[test]
    fn shift_plus_letter_does_not_toggle_mode() {
        let mut session = mini_session(false);
        assert_eq!(session.key(SHIFT_L, 0, true), Action::Forward);
        session.key(b'a' as u32, SHIFT_MASK, true);
        session.key(b'a' as u32, SHIFT_MASK, false);
        assert_eq!(session.key(SHIFT_L, 0, false), Action::Forward);
        assert!(!session.mode().0);
        // The next lone tap is unaffected by the cancelled one.
        shift_tap(&mut session);
        assert!(session.mode().0);
    }

    #[test]
    fn lost_shift_release_is_reconciled_by_the_next_key() {
        let mut session = mini_session(false);
        // Shift goes down, its release event never arrives, then the user
        // types the next key whose modifier state reports Shift is up.
        assert_eq!(session.key(SHIFT_L, 0, true), Action::Forward);
        let action = session.key(b'a' as u32, 0, true);
        assert!(session.mode().0, "the pending tap must complete");
        assert_eq!(action, Action::Forward, "'a' goes to the app in ASCII mode");
    }

    #[test]
    fn duplicate_shift_press_and_stray_release_do_not_poison_state() {
        let mut session = mini_session(false);
        assert_eq!(session.key(SHIFT_L, 0, true), Action::Forward);
        assert_eq!(session.key(SHIFT_L, 0, true), Action::Forward);
        assert_eq!(session.key(SHIFT_L, SHIFT_MASK, false), Action::Forward);
        assert!(session.mode().0);

        // A stray release with no pending press must be harmless.
        assert_eq!(session.key(SHIFT_L, 0, false), Action::Forward);
        assert!(session.mode().0);
        shift_tap(&mut session);
        assert!(!session.mode().0);
    }

    #[test]
    fn focus_out_cancels_pending_shift_tap() {
        let mut session = mini_session(false);
        assert_eq!(session.key(SHIFT_L, 0, true), Action::Forward);
        session.focus_out();
        assert_eq!(session.key(SHIFT_L, 0, false), Action::Forward);
        assert!(!session.mode().0, "focus change must not leak a tap");

        shift_tap(&mut session);
        assert!(session.mode().0);
    }

    #[test]
    fn context_option_reload_does_not_reset_runtime_mode() {
        let mut session = mini_session(false);
        shift_tap(&mut session);
        assert!(session.mode().0);

        let default_config = Config::default();
        assert!(!default_config.switches.ascii_mode);
        apply_context_options(&mut session.engine, &default_config);
        assert!(
            session.mode().0,
            "config reload must keep the mode the user switched to"
        );
    }
}
