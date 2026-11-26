//! `org.freedesktop.IBus.Engine` — one object per input context.
//!
//! The object is a thin adapter: it converts IBus key events into
//! `yunshu_core` calls and turns the resulting `KeyAction` into IBus signals.
//! No input-method logic lives here.

use std::sync::{Arc, Mutex, MutexGuard};

use yunshu_core::Dictionary;
use yunshu_core::{Engine as _, KeyAction, PinyinEngine};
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
pub struct EngineState {
    engine: Mutex<PinyinEngine>,
    menu_cursor: Mutex<u32>,
    /// Cursor rectangle reported by the client, kept for future use.
    #[allow(dead_code)]
    cursor_rect: Mutex<(i32, i32, i32, i32)>,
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

impl YunshuEngine {
    pub fn new(dictionary: Option<Arc<Dictionary>>) -> Self {
        let schema = yunshu_core::Schema::default_pinyin();
        let engine = PinyinEngine::with_schema_shared(dictionary, schema);
        Self {
            state: Arc::new(EngineState {
                engine: Mutex::new(engine),
                menu_cursor: Mutex::new(0),
                cursor_rect: Mutex::new((0, 0, 0, 0)),
            }),
        }
    }

    fn engine(&self) -> MutexGuard<'_, PinyinEngine> {
        self.engine.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Convert a `KeyAction` into the events the panel needs.
    fn events_for(action: KeyAction) -> (bool, Vec<UiEvent>) {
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
                    let caret = preedit.chars().take(caret.max(0) as usize).count() as u32;
                    (
                        true,
                        vec![
                            UiEvent::Preedit { text: preedit, caret, visible: true },
                            UiEvent::Candidates { items: candidates, cursor: 0 },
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
        *self.menu_cursor.lock().unwrap_or_else(|e| e.into_inner()) = 0;
        let _ = Self::emit(emitter, [UiEvent::Hide]).await;
    }

    /// Re-emit the current preedit/candidates (used by page/cursor moves).
    async fn resync(&self, emitter: &SignalEmitter<'_>) {
        let (preedit, candidates, cursor) = {
            let engine = self.engine();
            let preedit = engine.context().get_preedit();
            (preedit.text, engine.candidate_strings(), *self.menu_cursor.lock().unwrap())
        };

        let mut events = Vec::new();
        if preedit.is_empty() && candidates.is_empty() {
            events.push(UiEvent::Hide);
        } else {
            if !preedit.is_empty() {
                events.push(UiEvent::Preedit {
                    caret: preedit.chars().count() as u32,
                    text: preedit,
                    visible: true,
                });
            }
            events.push(UiEvent::Candidates { items: candidates, cursor });
        }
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
        // Key releases are not interesting to the engine.
        if state & wire::IBUS_RELEASE_MASK != 0 {
            return false;
        }
        // Ctrl/Alt + letter is an application shortcut, not composition input.
        let chord = state & (wire::IBUS_CONTROL_MASK | wire::IBUS_MOD1_MASK);
        if chord != 0 && keyval < 0x100 && (keyval as u8).is_ascii_graphic() {
            return false;
        }

        let action = self.engine().process_key(keyval, state, true);
        let (handled, events) = Self::events_for(action);

        if handled {
            if matches!(events.first(), Some(UiEvent::Hide)) {
                *self.menu_cursor.lock().unwrap_or_else(|e| e.into_inner()) = 0;
            }
            if let Err(err) = Self::emit(&emitter, events).await {
                tracing::warn!(error = %err, "failed to emit IBus signals");
            }
        }
        handled
    }

    async fn focus_in(&self, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        self.resync(&emitter).await;
    }

    async fn focus_out(&self) {}

    async fn reset(&self, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        self.reset_and_hide(&emitter).await;
    }

    async fn enable(&self) {}

    async fn disable(&self, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        self.reset_and_hide(&emitter).await;
    }

    async fn page_up(&self, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        // Candidates are sent in a single page for now.
        self.resync(&emitter).await;
    }

    async fn page_down(&self, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        self.resync(&emitter).await;
    }

    async fn cursor_up(&self, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        {
            let mut cursor = self.menu_cursor.lock().unwrap_or_else(|e| e.into_inner());
            *cursor = cursor.saturating_sub(1);
        }
        self.resync(&emitter).await;
    }

    async fn cursor_down(&self, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        let total = self.engine().candidate_strings().len() as u32;
        {
            let mut cursor = self.menu_cursor.lock().unwrap_or_else(|e| e.into_inner());
            if *cursor + 1 < total {
                *cursor += 1;
            }
        }
        self.resync(&emitter).await;
    }

    async fn set_cursor_location(&self, x: i32, y: i32, w: i32, h: i32) {
        *self.cursor_rect.lock().unwrap_or_else(|e| e.into_inner()) = (x, y, w, h);
    }

    async fn set_capabilities(&self, _caps: u32) {}

    async fn property_activate(&self, _name: String, _state: u32) {}

    async fn candidate_clicked(
        &self,
        index: u32,
        _button: u32,
        _state: u32,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) {
        let action = self.engine().choose_candidate(index as usize);
        let (_, events) = Self::events_for(action);
        *self.menu_cursor.lock().unwrap_or_else(|e| e.into_inner()) = 0;
        let _ = Self::emit(&emitter, events).await;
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
