//! `org.freedesktop.IBus.Engine` — one object per input context.
//!
//! The object is a thin adapter: it converts IBus key events into
//! `yunshu_core` calls and turns the resulting `KeyAction` into IBus signals.
//! No input-method logic lives here.

use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex, MutexGuard};

use yunshu_config::Config;
use yunshu_core::algo::punctuation::{punctuation, to_full_width, QuoteState};
use yunshu_core::Dictionary;
use yunshu_core::{ComposeSnapshot, Engine as _, KeyAction, PinyinEngine};
use zbus::object_server::SignalEmitter;
use zvariant::Value;

use super::wire;

/// What should be sent to the IBus panel after a key or action.
#[derive(Debug, Clone)]
pub enum UiEvent {
    Commit(String),
    Preedit { text: String, caret: u32, visible: bool },
    Candidates { items: Vec<String>, cursor: u32 },
    /// Hide preedit + candidate window.
    Hide,
}

/// Mutable state of one engine object.
///
/// Kept separately from `YunshuEngine` so that other interfaces (notably
/// `org.freedesktop.IBus.Service`) can live at the same object path without
/// zbus' one-`#[interface]`-per-type restriction.
#[derive(Debug)]
struct ComposeJob {
    generation: u64,
    input: String,
}

#[derive(Debug)]
struct Composed {
    generation: u64,
    snapshot: ComposeSnapshot,
}

#[derive(Debug, Default)]
struct ViewState {
    generation: u64,
    preedit: String,
    caret: i32,
    items: Vec<(String, String)>,
    selected: usize,
}

/// Slice a composed candidate list into a page and append comments.
fn view_events(
    preedit: &str,
    caret: i32,
    items: &[(String, String)],
    selected: usize,
    page_size: usize,
) -> Vec<UiEvent> {
    let page_size = page_size.max(1);
    let selected = selected.min(items.len().saturating_sub(1));
    let page = selected / page_size;
    let start = (page * page_size).min(items.len());
    let end = (start + page_size).min(items.len());
    let display: Vec<String> = items[start..end]
        .iter()
        .map(|(text, comment)| {
            if comment.is_empty() || comment == text {
                text.clone()
            } else {
                format!("{text}  {comment}")
            }
        })
        .collect();

    let mut events = Vec::new();
    if preedit.is_empty() && display.is_empty() {
        events.push(UiEvent::Hide);
    } else {
        if !preedit.is_empty() {
            events.push(UiEvent::Preedit {
                text: preedit.to_string(),
                caret: preedit.chars().count() as u32,
                visible: true,
            });
        }
        events.push(UiEvent::Candidates {
            items: display,
            cursor: (selected % page_size) as u32,
        });
    }
    let _ = caret;
    events
}

pub struct EngineState {
    engine: Mutex<PinyinEngine>,
    menu_cursor: Mutex<u32>,
    /// Current candidate page (zero-based).
    page: Mutex<usize>,
    /// Mirrors the core's `ascii_mode` option so we only emit `UpdateProperty`
    /// when it actually changes.
    ascii_mode: Mutex<bool>,
    /// `full_width` / `full_punct`, shared with the settings dialog via the
    /// config file.
    config: Arc<Mutex<Config>>,
    /// Alternating state for “ ” / ‘ ’.
    quotes: Mutex<QuoteState>,
    /// Cursor rectangle reported by the client, kept for future use.
    #[allow(dead_code)]
    cursor_rect: Mutex<(i32, i32, i32, i32)>,
    /// Latest candidate snapshot from the background composer.
    view: Mutex<ViewState>,
    /// Jobs for the background composer.
    compose_tx: std::sync::mpsc::Sender<ComposeJob>,
}

/// The per-context engine object.
pub struct YunshuEngine {
    state: Arc<EngineState>,
}

impl std::ops::Deref for YunshuEngine {
    type Target = EngineState;

    fn deref(&self) -> &Self::Target {
        &self.state
    }
}

fn apply_context_options(engine: &mut PinyinEngine, config: &Config) {
    let ctx = engine.context_mut();
    ctx.set_option("ascii_mode", config.switches.ascii_mode);
    ctx.set_option("full_shape", config.switches.full_shape);
    ctx.set_option("ascii_punct", config.switches.ascii_punct);
    ctx.set_option("traditionalization", config.switches.traditionalization);
    ctx.set_option("simplification", config.switches.traditionalization);
    ctx.set_option("emoji", config.switches.emoji);
}

/// Translate Yunshu's own configuration into the core's component schema.
fn schema_from_config(config: &Config) -> yunshu_core::Schema {
    use yunshu_core::gear::TranslatorOptions;

    let mut schema = yunshu_core::Schema::new("pinyin");
    schema.schema_name = "拼音".to_string();
    schema.page_size = config.menu.page_size;
    schema.select_keys = config.menu.select_keys.clone();
    schema.engine_processors = config.engine.processors.clone();
    schema.engine_segmentors = config.engine.segmentors.clone();
    schema.engine_translators = config.engine.translators.clone();
    schema.engine_filters = config.engine.filters.clone();
    schema.speller_alphabet = config.speller.alphabet.clone();
    schema.speller_initials = config.speller.initials.clone();
    schema.speller_delimiter = config.speller.delimiter.clone();
    schema.speller_algebra = config.speller.algebra.clone();
    schema.date_triggers = Some(yunshu_core::gear::DateTriggers {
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
    schema.translator_options = TranslatorOptions {
        enable_completion: config.script_translator.enable_completion,
        enable_sentence: config.script_translator.enable_sentence,
        enable_user_dict: config.script_translator.enable_user_dict,
        initial_quality: config.script_translator.initial_quality,
        spelling_hints: config.script_translator.spelling_hints,
        algebra: config.speller.algebra.clone(),
        delimiters: config.speller.delimiter.clone(),
        ..TranslatorOptions::default()
    };
    schema
}

impl YunshuEngine {
    fn view_selected(&self) -> Option<(usize, String)> {
        let view = self.view.lock().unwrap_or_else(|e| e.into_inner());
        if view.items.is_empty() || view.preedit.is_empty() {
            return None;
        }
        let index = view.selected.min(view.items.len() - 1);
        view.items.get(index).map(|(text, _)| (index, text.clone()))
    }

    fn commit_view_index(&self, index: usize) -> Option<KeyAction> {
        let items = {
            let view = self.view.lock().unwrap_or_else(|e| e.into_inner());
            if index >= view.items.len() {
                return None;
            }
            view.items.clone()
        };
        let mut engine = self.engine();
        engine.set_composed_candidates(&items);
        let action = engine.choose_candidate(index);
        drop(engine);
        let mut view = self.view.lock().unwrap_or_else(|e| e.into_inner());
        view.generation = view.generation.wrapping_add(1);
        view.items.clear();
        view.selected = 0;
        Some(action)
    }

    fn move_view_selection(&self, delta: isize) -> bool {
        let mut view = self.view.lock().unwrap_or_else(|e| e.into_inner());
        if view.items.is_empty() {
            return false;
        }
        let last = view.items.len() - 1;
        let next = if delta < 0 {
            view.selected.saturating_sub((-delta) as usize)
        } else {
            (view.selected + delta as usize).min(last)
        };
        view.selected = next;
        true
    }

    fn invalidate_view(&self) {
        let mut view = self.view.lock().unwrap_or_else(|e| e.into_inner());
        view.generation = view.generation.wrapping_add(1);
        view.items.clear();
        view.preedit.clear();
        view.selected = 0;
    }

    fn schedule_compose(&self) {
        let (generation, input) = {
            let mut view = self.view.lock().unwrap_or_else(|e| e.into_inner());
            view.generation = view.generation.wrapping_add(1);
            view.items.clear();
            view.selected = 0;
            let input = self.engine().context().input.clone();
            (view.generation, input)
        };
        if input.is_empty() {
            return;
        }
        let _ = self
            .compose_tx
            .send(ComposeJob { generation, input });
    }


    pub fn new(
        dictionary: Option<Arc<Dictionary>>,
        config: Arc<Mutex<Config>>,
        connection: zbus::Connection,
        object_path: zbus::zvariant::ObjectPath<'static>,
    ) -> Self {
        let (schema, config_snapshot) = {
            let config = config.lock().unwrap_or_else(|e| e.into_inner());
            (schema_from_config(&config), config.clone())
        };
        let mut engine = PinyinEngine::with_schema_shared(dictionary.clone(), schema);
        apply_context_options(&mut engine, &config_snapshot);
        if config_snapshot.user_dict.enabled {
            let path = yunshu_config::paths::userdb_dir().join("pinyin.userdb");
            if !engine.load_user_dictionary(&path) {
                tracing::warn!(path = %path.display(), "failed to load user dictionary");
            }
        }

        // The D-Bus object only processes input state quickly. Candidate
        // composition runs on a dedicated thread with its own engine state so
        // a slow lookup never blocks ProcessKeyEvent.
        let mut composer = PinyinEngine::with_schema_shared(
            dictionary,
            schema_from_config(&config_snapshot),
        );
        apply_context_options(&mut composer, &config_snapshot);
        if let Some(user_dict) = engine.user_dictionary() {
            composer.set_user_dictionary(user_dict);
        }

        let (compose_tx, compose_rx) = std::sync::mpsc::channel::<ComposeJob>();
        let (result_tx, mut result_rx) = tokio::sync::mpsc::unbounded_channel::<Composed>();

        std::thread::Builder::new()
            .name("yunshu-compose".to_string())
            .spawn(move || {
                let mut composer = composer;
                const SHORT_INPUT: usize = 10;
                const DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(60);
                const MAX_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(140);

                while let Ok(mut job) = compose_rx.recv() {
                    // Short inputs compose immediately. Longer inputs wait
                    // briefly for typing to settle so a whole sentence is not
                    // recomputed for every keystroke.
                    if job.input.len() > SHORT_INPUT {
                        let started = std::time::Instant::now();
                        loop {
                            let elapsed = started.elapsed();
                            let remaining = MAX_DEBOUNCE.saturating_sub(elapsed);
                            if remaining.is_zero() {
                                break;
                            }
                            let wait = DEBOUNCE.min(remaining);
                            match compose_rx.recv_timeout(wait) {
                                Ok(next) => {
                                    job = next;
                                    if job.input.len() <= SHORT_INPUT {
                                        break;
                                    }
                                }
                                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => break,
                                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                            }
                        }
                    }

                    // Drop jobs superseded while debouncing.
                    while let Ok(next) = compose_rx.try_recv() {
                        job = next;
                    }
                    let snapshot = composer.compose_input(&job.input);
                    if result_tx
                        .send(Composed {
                            generation: job.generation,
                            snapshot,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .expect("spawning composer thread");

        let state = Arc::new(EngineState {
            engine: Mutex::new(engine),
            menu_cursor: Mutex::new(0),
            page: Mutex::new(0),
            ascii_mode: Mutex::new(false),
            config: Arc::clone(&config),
            quotes: Mutex::new(QuoteState::default()),
            cursor_rect: Mutex::new((0, 0, 0, 0)),
            view: Mutex::new(ViewState::default()),
            compose_tx,
        });

        // Emit composer results from a Tokio task (never the composer thread).
        let weak_state = Arc::downgrade(&state);
        let emitter = zbus::object_server::SignalEmitter::from_parts(connection, object_path);
        tokio::spawn(async move {
            while let Some(result) = result_rx.recv().await {
                let Some(state) = weak_state.upgrade() else {
                    break;
                };
                let page_size = state
                    .config
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .menu
                    .page_size
                    .max(1);
                let events = {
                    let mut view = state.view.lock().unwrap_or_else(|e| e.into_inner());
                    if result.generation < view.generation {
                        continue;
                    }
                    view.generation = result.generation;
                    // The preedit always comes from the live input state.
                    // Using the composer's (possibly older) snapshot made the
                    // caret/text jump backwards or disappear.
                    let (preedit, caret) = {
                        let mut engine = state
                            .engine
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        engine.set_composed_candidates(&result.snapshot.candidates);
                        let preedit = engine.context().get_preedit();
                        if preedit.text.is_empty() {
                            let input = engine.context().input.clone();
                            (input.clone(), input.len() as i32)
                        } else {
                            (preedit.text, preedit.caret_pos as i32)
                        }
                    };
                    view.preedit = preedit.clone();
                    view.caret = caret;
                    view.items = result.snapshot.candidates.clone();
                    view.selected = view.selected.min(view.items.len().saturating_sub(1));
                    view_events(
                        &view.preedit,
                        view.caret,
                        &view.items,
                        view.selected,
                        page_size,
                    )
                };
                let _ = YunshuEngine::emit(&emitter, events).await;
            }
        });

        Self { state }
    }

    fn config(&self) -> Config {
        self.config.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn update_config(&self, update: impl FnOnce(&mut Config)) {
        let snapshot = {
            let mut config = self.config.lock().unwrap_or_else(|e| e.into_inner());
            update(&mut config);
            config.clone()
        };
        if let Err(err) = snapshot.save() {
            tracing::warn!(error = %err, "failed to save config");
        }
    }

    /// Reload `~/.config/yunshu/config.yaml` (e.g. after the settings dialog
    /// wrote it). Called on focus/enable.
    fn reload_config(&self) {
        let loaded = Config::load();
        *self.config.lock().unwrap_or_else(|e| e.into_inner()) = loaded.clone();
        apply_context_options(&mut self.engine(), &loaded);
    }

    fn engine(&self) -> MutexGuard<'_, PinyinEngine> {
        self.engine.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Update the cached mode; returns `true` when it changed.
    fn set_ascii_mode(&self, mode: bool) -> bool {
        let mut cached = self.ascii_mode.lock().unwrap_or_else(|e| e.into_inner());
        let changed = *cached != mode;
        *cached = mode;
        changed
    }

    /// (ascii_mode, schema_name) as currently known to the core.
    fn mode_snapshot(&self) -> (bool, String) {
        let engine = self.engine();
        (
            engine.context().get_option("ascii_mode"),
            engine.schema().schema_name.clone(),
        )
    }

    /// The `InputMode` property shown by the panel and by GNOME Shell's input
    /// source indicator.
    ///
    /// The indicator shows the property *symbol*: 「书」 for Chinese mode
    /// (matching the component's `<symbol>`) and 「A」 for ASCII mode. The
    /// label carries the schema name so the menu still reads 「拼音」.
    fn input_mode_property(ascii_mode: bool, schema_name: &str) -> Value<'static> {
        let label = if ascii_mode {
            "Abc".to_string()
        } else if !schema_name.is_empty() {
            schema_name.to_string()
        } else {
            "中文".to_string()
        };
        let symbol = if ascii_mode { "A" } else { "书" }.to_string();

        wire::property(&wire::Property {
            key: "InputMode",
            prop_type: 0, // PROP_TYPE_NORMAL
            label: &label,
            icon: "",
            tooltip: "中 ↔ A",
            sensitive: true,
            visible: true,
            state: 0, // PROP_STATE_UNCHECKED
            symbol: &symbol,
        })
    }

    fn full_width_property(full_width: bool) -> Value<'static> {
        let label = if full_width { "Ａａ" } else { "Aa" };
        wire::property(&wire::Property {
            key: "mode.full",
            prop_type: 0,
            label,
            icon: "",
            tooltip: "全角/半角",
            sensitive: true,
            visible: true,
            state: 0,
            symbol: "",
        })
    }

    fn full_punct_property(full_punct: bool, sensitive: bool) -> Value<'static> {
        let label = if full_punct { "，。" } else { ",." };
        wire::property(&wire::Property {
            key: "mode.full_punct",
            prop_type: 0,
            label,
            icon: "",
            tooltip: "全角/半角标点",
            sensitive,
            visible: true,
            state: 0,
            symbol: "",
        })
    }

    fn setup_property() -> Value<'static> {
        wire::property(&wire::Property {
            key: "setup",
            prop_type: 0,
            label: "首选项",
            icon: "",
            tooltip: "首选项",
            sensitive: true,
            visible: true,
            state: 0,
            symbol: "",
        })
    }

    async fn emit_register_properties(
        &self,
        emitter: &SignalEmitter<'_>,
        ascii_mode: bool,
        schema_name: &str,
    ) {
        let config = self.config();
        let props = wire::prop_list(vec![
            Self::input_mode_property(ascii_mode, schema_name),
            Self::full_width_property(config.full_width()),
            Self::full_punct_property(config.full_punct(), !ascii_mode),
            Self::setup_property(),
        ]);
        if let Err(err) = Self::register_properties(emitter.clone(), props).await {
            tracing::warn!(error = %err, "failed to register IBus properties");
        }
    }

    async fn emit_property(&self, emitter: &SignalEmitter<'_>, prop: Value<'static>) {
        if let Err(err) = Self::update_property(emitter.clone(), prop).await {
            tracing::warn!(error = %err, "failed to update IBus property");
        }
    }

    async fn emit_input_mode(&self, emitter: &SignalEmitter<'_>, ascii_mode: bool, schema_name: &str) {
        let config = self.config();
        self.emit_property(emitter, Self::input_mode_property(ascii_mode, schema_name))
            .await;
        // ibus-pinyin disables the punctuation toggle in ASCII mode.
        self.emit_property(
            emitter,
            Self::full_punct_property(config.full_punct(), !ascii_mode),
        )
        .await;
    }

    /// Convert a printable key the core rejected into an explicit commit
    /// (full-width ASCII or full-width punctuation).
    fn direct_commit(&self, keyval: u32) -> Option<String> {
        if !(0x20..=0x7e).contains(&keyval) {
            return None;
        }
        let ch = char::from_u32(keyval)?;
        let config = self.config();
        let ascii_mode = self.engine().context().get_option("ascii_mode");

        if ascii_mode {
            if config.full_width() {
                return Some(to_full_width(&ch.to_string()));
            }
            return None;
        }

        if !config.full_punct() {
            return None;
        }
        let mapped = {
            let mut quotes = self.quotes.lock().unwrap_or_else(|e| e.into_inner());
            punctuation(ch, config.full_width(), &mut quotes)?
        };

        let mut text = String::new();
        {
            let mut engine = self.engine();
            if engine.context().is_composing() {
                // Commit the pending selection (or the raw code) first, like
                // rime's punctuator does.
                if let Some(first) = engine.candidate_strings().first().cloned() {
                    text.push_str(&first);
                } else {
                    text.push_str(&engine.context().input);
                }
                engine.reset();
            }
        }
        text.push_str(mapped);
        Some(text)
    }

    /// Spawn the preferences dialog (a separate GUI program, mirroring
    /// ibus-pinyin's `ibus-setup-pinyin`).
    fn spawn_settings() {
        let program = std::env::var("YUNSHU_SETTINGS")
            .ok()
            .map(PathBuf::from)
            .or_else(|| {
                std::env::current_exe()
                    .ok()
                    .map(|exe| exe.with_file_name("yunshu-settings"))
            })
            .filter(|path| path.exists())
            .unwrap_or_else(|| PathBuf::from("yunshu-settings"));

        tracing::info!(program = %program.display(), "spawning settings");
        match Command::new(&program).spawn() {
            Ok(child) => tracing::info!(
                program = %program.display(),
                pid = child.id(),
                "opened settings"
            ),
            Err(err) => tracing::warn!(
                program = %program.display(),
                error = %err,
                "failed to open settings"
            ),
        }
    }

    /// Slice the full candidate list into the current page and append
    /// candidate comments to the display text (IBus lookup tables have no
    /// separate comment column).
    fn page_items(&self, candidates: &[String], comments: &[String]) -> Vec<String> {
        let page_size = self.config().menu.page_size.max(1);
        let page = *self.page.lock().unwrap_or_else(|e| e.into_inner());
        let start = page.saturating_mul(page_size).min(candidates.len());
        let end = (start + page_size).min(candidates.len());
        candidates[start..end]
            .iter()
            .enumerate()
            .map(|(offset, text)| {
                let comment = comments.get(start + offset).map(String::as_str).unwrap_or("");
                if comment.is_empty() || comment == text {
                    text.clone()
                } else {
                    format!("{text}  {comment}")
                }
            })
            .collect()
    }

    /// Convert a `KeyAction` into the events the panel needs.
    fn events_for(&self, action: KeyAction) -> (bool, Vec<UiEvent>) {
        match action {
            KeyAction::Forward => (false, Vec::new()),
            KeyAction::Consumed => (true, vec![UiEvent::Hide]),
            KeyAction::Commit(text) => {
                (true, vec![UiEvent::Commit(text), UiEvent::Hide])
            }
            KeyAction::Update { preedit, caret, candidates } => {
                if preedit.is_empty() && candidates.is_empty() {
                    (true, vec![UiEvent::Hide])
                } else {
                    let page_size = self.config().menu.page_size.max(1);
                    let selected = self.engine().selected_candidate_index();
                    *self.page.lock().unwrap_or_else(|e| e.into_inner()) = selected / page_size;
                    *self.menu_cursor.lock().unwrap_or_else(|e| e.into_inner()) =
                        (selected % page_size) as u32;
                    let comments = self.engine().candidate_comments();
                    let items = self.page_items(&candidates, &comments);
                    let cursor = (selected % page_size) as u32;
                    let caret = preedit.chars().take(caret.max(0) as usize).count() as u32;
                    (
                        true,
                        vec![
                            UiEvent::Preedit { text: preedit, caret, visible: true },
                            UiEvent::Candidates { items, cursor },
                        ],
                    )
                }
            }
        }
    }

    /// Emit the signals for a batch of UI events, in order.
    async fn emit(
        emitter: &SignalEmitter<'_>,
        events: impl IntoIterator<Item = UiEvent>,
    ) -> zbus::Result<()> {
        for event in events {
            match event {
                UiEvent::Commit(text) => {
                    Self::commit_text(emitter.clone(), wire::text(&text)).await?;
                }
                UiEvent::Preedit { text, caret, visible } => {
                    let attrs_end = text.chars().count() as u32;
                    let value = if visible && !text.is_empty() {
                        wire::text_with_underline(&text, Some((0, attrs_end)))
                    } else {
                        wire::text(&text)
                    };
                    Self::update_preedit_text(emitter.clone(), value, caret, visible, 0).await?;
                }
                UiEvent::Candidates { items, cursor } => {
                    if items.is_empty() {
                        Self::update_lookup_table(
                            emitter.clone(),
                            wire::lookup_table(&[], 0, 1, ORIENTATION_HORIZONTAL),
                            false,
                        )
                        .await?;
                    } else {
                        let page_size = items.len().min(40) as u32;
                        let cursor = cursor.min(page_size.saturating_sub(1));
                        Self::update_lookup_table(
                            emitter.clone(),
                            wire::lookup_table(&items, cursor, page_size, ORIENTATION_HORIZONTAL),
                            true,
                        )
                        .await?;
                    }
                }
                UiEvent::Hide => {
                    Self::update_preedit_text(
                        emitter.clone(),
                        wire::text(""),
                        0,
                        false,
                        0,
                    )
                    .await?;
                    Self::update_lookup_table(
                        emitter.clone(),
                        wire::lookup_table(&[], 0, 1, ORIENTATION_HORIZONTAL),
                        false,
                    )
                    .await?;
                }
            }
        }
        Ok(())
    }

    /// Reset the composition and hide all UI.
    async fn reset_and_hide(&self, emitter: &SignalEmitter<'_>) {
        self.engine().reset();
        self.invalidate_view();
        *self.menu_cursor.lock().unwrap_or_else(|e| e.into_inner()) = 0;
        *self.page.lock().unwrap_or_else(|e| e.into_inner()) = 0;
        let _ = Self::emit(emitter, [UiEvent::Hide]).await;
    }

    /// Re-emit the current preedit/candidates (used by page/cursor moves).
    async fn resync(&self, emitter: &SignalEmitter<'_>) {
        let page_size = self.config().menu.page_size.max(1);
        let events = {
            let view = self.view.lock().unwrap_or_else(|e| e.into_inner());
            view_events(
                &view.preedit,
                view.caret,
                &view.items,
                view.selected,
                page_size,
            )
        };
        let _ = Self::emit(emitter, events).await;
    }
}

/// Horizontal candidate layout, matching the ibus-rime default.
const ORIENTATION_HORIZONTAL: i32 = 0;

// ── D-Bus interface ────────────────────────────────────────────────────

#[zbus::interface(name = "org.freedesktop.IBus.Engine")]
impl YunshuEngine {
    async fn process_key_event(
        &self,
        keyval: u32,
        _keycode: u32,
        state: u32,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> bool {
        // Super/Hyper/Meta shortcuts always belong to the application.
        if state & wire::IBUS_IGNORED_MODIFIERS != 0 {
            return false;
        }
        // Ctrl/Alt + letter is an application shortcut, not composition input.
        let chord = state & (wire::IBUS_CONTROL_MASK | wire::IBUS_MOD1_MASK);
        if chord != 0 && keyval < 0x100 && (keyval as u8).is_ascii_graphic() {
            return false;
        }

        // Releases are passed to the core: ascii_composer toggles on the
        // release of a lone Shift/CapsLock key.
        let is_press = state & wire::IBUS_RELEASE_MASK == 0;

        // Candidate selection/navigation is handled from the latest async
        // snapshot. It must not depend on the (intentionally not composed)
        // main engine context.
        if is_press {
            if keyval == 0x20 {
                if let Some((index, _)) = self.view_selected() {
                    if let Some(action) = self.commit_view_index(index) {
                        let (_, events) = self.events_for(action);
                        let _ = Self::emit(&emitter, events).await;
                        return true;
                    }
                }
                // Candidates are still being composed. Space is an explicit
                // commit action, so compute this one synchronously and commit
                // the first candidate instead of swallowing the space (which
                // made consecutive phrases concatenate into one input).
                let input = self.engine().context().input.clone();
                if !input.is_empty() {
                    let action = {
                        let mut engine = self.engine();
                        let _ = engine.compose_now();
                        engine.choose_candidate(0)
                    };
                    {
                        let mut view = self.view.lock().unwrap_or_else(|e| e.into_inner());
                        view.generation = view.generation.wrapping_add(1);
                        view.items.clear();
                        view.selected = 0;
                    }
                    let (_, events) = self.events_for(action);
                    let _ = Self::emit(&emitter, events).await;
                    return true;
                }
            } else if keyval == 0xFF52 || keyval == 0xFF54 {
                let delta = if keyval == 0xFF52 { -1 } else { 1 };
                if self.move_view_selection(delta) {
                    let events = {
                        let view = self.view.lock().unwrap_or_else(|e| e.into_inner());
                        view_events(
                            &view.preedit,
                            view.caret,
                            &view.items,
                            view.selected,
                            self.config().menu.page_size.max(1),
                        )
                    };
                    let _ = Self::emit(&emitter, events).await;
                    return true;
                }
            } else if (b'1' as u32..=b'9' as u32).contains(&keyval)
                || keyval == b'0' as u32
            {
                let page_size = self.config().menu.page_size.max(1);
                let page = *self.page.lock().unwrap_or_else(|e| e.into_inner());
                let offset = if keyval == b'0' as u32 {
                    9
                } else {
                    (keyval - b'1' as u32) as usize
                };
                if let Some(action) = self.commit_view_index(page * page_size + offset) {
                    let (_, events) = self.events_for(action);
                    let _ = Self::emit(&emitter, events).await;
                    return true;
                }
            }
        }

        let mut action = self.engine().process_key_fast(keyval, state, is_press);

        // Full-width punctuation / full-width ASCII are handled in the
        // adapter: the core rejected the key and has no pending composition
        // that depends on it.
        if is_press && matches!(action, KeyAction::Forward) {
            if let Some(text) = self.direct_commit(keyval) {
                action = KeyAction::Commit(text);
            }
        }

        // In full-width mode, committed ASCII (code, inline ASCII, ...) is
        // converted too.
        if let KeyAction::Commit(text) = action {
            let config = self.config();
            action = KeyAction::Commit(if config.full_width() {
                to_full_width(&text)
            } else {
                text
            });
        }

        let needs_compose = matches!(action, KeyAction::Consumed);
        if matches!(action, KeyAction::Commit(_)) {
            // Drop any in-flight composition result: otherwise the worker can
            // re-show candidates for text that was just committed (e.g. after
            // pressing Enter to commit an English word).
            self.invalidate_view();
        }
        let (handled, events) = if needs_compose {
            let (preedit_text, preedit_caret) = {
                let engine = self.engine();
                let preedit = engine.context().get_preedit();
                if preedit.text.is_empty() {
                    let input = engine.context().input.clone();
                    (input.clone(), input.len() as u32)
                } else {
                    (preedit.text, preedit.caret_pos as u32)
                }
            };
            let events = if preedit_text.is_empty() {
                vec![UiEvent::Hide]
            } else {
                // Only update the preedit. Hiding the lookup table here made
                // the candidate window flicker/disappear on every keystroke.
                vec![UiEvent::Preedit {
                    text: preedit_text,
                    caret: preedit_caret,
                    visible: true,
                }]
            };
            (true, events)
        } else {
            self.events_for(action)
        };

        if handled {
            if matches!(events.first(), Some(UiEvent::Hide)) {
                *self.menu_cursor.lock().unwrap_or_else(|e| e.into_inner()) = 0;
            }
            if let Err(err) = Self::emit(&emitter, events).await {
                tracing::warn!(error = %err, "failed to emit IBus signals");
            }
        }
        if needs_compose {
            self.schedule_compose();
        }

        let (ascii_mode, schema_name) = self.mode_snapshot();
        if self.set_ascii_mode(ascii_mode) {
            self.emit_input_mode(&emitter, ascii_mode, &schema_name).await;
        }
        handled
    }

    async fn focus_in(&self, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        // Pick up changes written by the settings dialog.
        self.reload_config();
        let (ascii_mode, schema_name) = self.mode_snapshot();
        self.set_ascii_mode(ascii_mode);
        self.emit_register_properties(&emitter, ascii_mode, &schema_name)
            .await;
        self.resync(&emitter).await;
    }

    async fn focus_out(&self) {}

    async fn reset(&self, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        self.reset_and_hide(&emitter).await;
    }

    async fn enable(&self, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        self.reload_config();
        let (ascii_mode, schema_name) = self.mode_snapshot();
        self.set_ascii_mode(ascii_mode);
        self.emit_register_properties(&emitter, ascii_mode, &schema_name)
            .await;
    }

    async fn disable(&self, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        self.reset_and_hide(&emitter).await;
    }

    async fn page_up(&self, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        let page_size = self.config().menu.page_size.max(1) as isize;
        self.move_view_selection(-page_size);
        self.resync(&emitter).await;
    }

    async fn page_down(&self, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        let page_size = self.config().menu.page_size.max(1) as isize;
        self.move_view_selection(page_size);
        self.resync(&emitter).await;
    }

    async fn cursor_up(&self, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        self.move_view_selection(-1);
        self.resync(&emitter).await;
    }

    async fn cursor_down(&self, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        self.move_view_selection(1);
        self.resync(&emitter).await;
    }

    async fn set_cursor_location(&self, x: i32, y: i32, w: i32, h: i32) {
        *self.cursor_rect.lock().unwrap_or_else(|e| e.into_inner()) = (x, y, w, h);
    }

    async fn set_capabilities(&self, _caps: u32) {}

    async fn property_activate(
        &self,
        name: String,
        _state: u32,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) {
        match name.as_str() {
            "InputMode" => {
                let (ascii_mode, schema_name) = {
                    let mut engine = self.engine();
                    let new_mode = !engine.context().get_option("ascii_mode");
                    engine.context_mut().set_option("ascii_mode", new_mode);
                    (new_mode, engine.schema().schema_name.clone())
                };
                self.set_ascii_mode(ascii_mode);
                self.emit_input_mode(&emitter, ascii_mode, &schema_name).await;
                self.resync(&emitter).await;
            }
            "mode.full" => {
                self.update_config(|config| config.set_full_width(!config.full_width()));
                let config = self.config();
                self.emit_property(&emitter, Self::full_width_property(config.full_width()))
                    .await;
            }
            "mode.full_punct" => {
                self.update_config(|config| config.set_full_punct(!config.full_punct()));
                let config = self.config();
                let ascii_mode = self.engine().context().get_option("ascii_mode");
                self.emit_property(
                    &emitter,
                    Self::full_punct_property(config.full_punct(), !ascii_mode),
                )
                .await;
            }
            "setup" => {
                // Fork/exec can briefly block in a multi-threaded process;
                // keep the D-Bus method responsive by doing it off-thread.
                std::thread::spawn(Self::spawn_settings);
            }
            other => tracing::debug!(property = other, "unhandled property"),
        }
    }

    async fn candidate_clicked(
        &self,
        index: u32,
        _button: u32,
        _state: u32,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) {
        let page_size = self.config().menu.page_size.max(1);
        let page = *self.page.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(action) = self.commit_view_index(page * page_size + index as usize) {
            let (_, events) = self.events_for(action);
            let _ = Self::emit(&emitter, events).await;
        }
    }

    async fn set_surrounding_text(
        &self,
        _text: Value<'_>,
        _cursor_pos: u32,
        _anchor_pos: u32,
    ) {
    }

    async fn process_hand_writing_event(&self, _coordinates: Vec<f64>) {}

    async fn cancel_hand_writing(&self, _n_strokes: u32) {}

    // ── Signals ────────────────────────────────────────────────────────

    #[zbus(signal)]
    async fn commit_text(
        emitter: SignalEmitter<'_>,
        text: Value<'_>,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn update_preedit_text(
        emitter: SignalEmitter<'_>,
        text: Value<'_>,
        cursor_pos: u32,
        visible: bool,
        mode: u32,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn update_auxiliary_text(
        emitter: SignalEmitter<'_>,
        text: Value<'_>,
        visible: bool,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn update_lookup_table(
        emitter: SignalEmitter<'_>,
        table: Value<'_>,
        visible: bool,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn register_properties(
        emitter: SignalEmitter<'_>,
        props: Value<'_>,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn update_property(
        emitter: SignalEmitter<'_>,
        prop: Value<'_>,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn forward_key_event(
        emitter: SignalEmitter<'_>,
        keyval: u32,
        keycode: u32,
        state: u32,
    ) -> zbus::Result<()>;
}
