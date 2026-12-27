//! `org.freedesktop.IBus.Engine` — one object per input context.
//!
//! The object is a thin adapter: it converts IBus key events into
//! `mojia_ime_session` calls and renders the resulting state as IBus signals.
//! **No input-method logic lives here** — the session crate is shared with the
//! Wayland frontend, so both frontends cannot drift apart.
//!
//! # Design
//!
//! Exactly **one** `PinyinEngine` per input context is the single source of
//! truth. Every method that can change input state (key, paging, click,
//! property, focus) forwards to the core and then re-renders the whole UI
//! state — preedit and lookup table — from that same engine
//! ([`render`]). The panel therefore always shows one coherent snapshot.
//!
//! This replaces the previous "fast path + background composer" split, where
//! two engines produced a stream of incremental diff events. That design could
//! not be made correct: candidates and preedit came from different engines,
//! stale results were emitted after commits, the paging cursor lived only in
//! the adapter, and the composer thread blocked the key path through the
//! shared user-dictionary lock. See `docs/linux-frontend-decision.md`.
//!
//! Rendering is idempotent but *differential*: only the parts that actually
//! changed since the last emission are sent, so a keystroke costs at most one
//! `UpdatePreeditText` plus one `UpdateLookupTable`.

use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex, MutexGuard};

use mojia_ime_config::Config;
use mojia_ime_core::dict::user_dictionary::UserDictionary;
use mojia_ime_core::DictionarySet;
use mojia_ime_session::{Action, Session, View};
use zbus::object_server::SignalEmitter;
use zvariant::Value;

use super::wire;

/// Vertical candidate list (`horizontal: false` in rime's `ibus_rime.yaml`).
///
/// GNOME Shell's candidate popup draws its page-up/page-down pager only for
/// the vertical orientation; with the horizontal flag it renders the list but
/// no pager, which is why paging looked impossible in the panel even though
/// the engine handled `Page_Down` and the arrow keys.
const ORIENTATION_VERTICAL: i32 = 1;

/// One coherent snapshot of what the panel should display.
///
/// `View` lives in `mojia-ime-session` because the Wayland frontend draws the
/// very same snapshot; the IBus adapter only renders it as signals.
type Rendered = View;

/// Mutable state of one engine object.
///
/// Kept separately from `MojiaEngine` so that other interfaces (notably
/// `org.freedesktop.IBus.Service`) can live at the same object path without
/// zbus' one-`#[interface]`-per-type restriction.
pub struct EngineState {
    /// The only authoritative input state of this input context.
    ///
    /// `Session` owns the engine, the config and the password-field/quote
    /// state; this adapter never touches the core directly.
    session: Mutex<Session>,
    /// Mirrors the core's `ascii_mode` option so we only emit `UpdateProperty`
    /// when it actually changes.
    ascii_mode: Mutex<bool>,
    /// Cursor rectangle reported by the client, kept for future use.
    #[allow(dead_code)]
    cursor_rect: Mutex<(i32, i32, i32, i32)>,
    /// Last snapshot sent to the panel (for differential updates).
    rendered: Mutex<View>,
    /// Serializes "mutate core + render + emit" sequences.
    ///
    /// zbus dispatches method calls concurrently, so a panel `PageDown` could
    /// otherwise interleave with a key and emit an older snapshot last.
    gate: tokio::sync::Mutex<()>,
    /// Learned dictionary, shared by every input context of the process.
    user_dict: Option<Arc<std::sync::RwLock<UserDictionary>>>,
}

/// The per-context engine object.
pub struct MojiaEngine {
    state: Arc<EngineState>,
}

impl std::ops::Deref for MojiaEngine {
    type Target = EngineState;

    fn deref(&self) -> &Self::Target {
        &self.state
    }
}

impl MojiaEngine {
    pub fn new(
        dictionaries: Option<Arc<DictionarySet>>,
        user_dict: Option<Arc<std::sync::RwLock<UserDictionary>>>,
        personal_grammar: Option<mojia_ime_core::gear::SharedPersonalGrammar>,
        config: Arc<Mutex<Config>>,
    ) -> Self {
        let session = Session::new(dictionaries, user_dict.clone(), personal_grammar, config);

        let state = Arc::new(EngineState {
            session: Mutex::new(session),
            ascii_mode: Mutex::new(false),
            cursor_rect: Mutex::new((0, 0, 0, 0)),
            rendered: Mutex::new(View::default()),
            gate: tokio::sync::Mutex::new(()),
            user_dict,
        });

        Self { state }
    }

    fn session(&self) -> MutexGuard<'_, Session> {
        self.session.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn page_size(&self) -> usize {
        self.session().page_size()
    }

    fn full_width(&self) -> bool {
        self.session().full_width()
    }

    fn update_config(&self, update: impl FnOnce(&mut Config)) {
        self.session().update_config(update);
    }

    fn reload_config(&self) {
        self.session().reload_config();
    }

    /// Flush learned entries, if the background flusher has not done it yet.
    /// Uses `try_write` so an in-flight composition never blocks a reset.
    fn flush_user_dictionary(&self) {
        let Some(user_dict) = &self.user_dict else {
            return;
        };
        if let Ok(mut dict) = user_dict.try_write() {
            if dict.is_dirty() {
                let _ = dict.flush_if_dirty();
            }
        }
    }

    /// Whether the focused field asked for no composition (password/PIN).
    fn is_sensitive(&self) -> bool {
        self.session().is_sensitive()
    }

    /// Force ASCII while a sensitive field has focus, then restore the user's
    /// own mode.
    fn apply_forced_ascii(&self) {
        self.session().apply_forced_ascii();
    }

    /// Record a new content type. Returns `true` when the field just became
    /// sensitive (any pending composition was dropped).
    fn update_content_type(&self, purpose: u32, hints: u32) -> bool {
        self.session().set_content_type(purpose, hints)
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
        self.session().mode()
    }

    /// The `InputMode` property shown by the panel and by GNOME Shell's input
    /// source indicator.
    ///
    /// The indicator shows the property *symbol*: 「墨」 for Chinese mode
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
        let symbol = if ascii_mode { "A" } else { "墨" }.to_string();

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
        let (full_width, full_punct) = {
            let session = self.session();
            (session.full_width(), session.full_punct())
        };
        let props = wire::prop_list(vec![
            Self::input_mode_property(ascii_mode, schema_name),
            Self::full_width_property(full_width),
            Self::full_punct_property(full_punct, !ascii_mode),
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

    async fn emit_input_mode(
        &self,
        emitter: &SignalEmitter<'_>,
        ascii_mode: bool,
        schema_name: &str,
    ) {
        let full_punct = self.session().full_punct();
        self.emit_property(emitter, Self::input_mode_property(ascii_mode, schema_name))
            .await;
        // ibus-pinyin disables the punctuation toggle in ASCII mode.
        self.emit_property(emitter, Self::full_punct_property(full_punct, !ascii_mode))
            .await;
    }

    /// Send the current core state to the panel, emitting only differences.
    ///
    /// The baseline is only advanced when the signals could be written, so a
    /// transient bus error cannot leave the panel permanently stale.
    async fn sync_ui(&self, emitter: &SignalEmitter<'_>) {
        let page_size = self.page_size() as u32;
        let next = self.session().view();
        let previous = self
            .rendered
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Err(err) = Self::emit_delta(emitter.clone(), &previous, &next, page_size).await {
            tracing::warn!(error = %err, "failed to emit IBus signals");
            return;
        }
        *self.rendered.lock().unwrap_or_else(|e| e.into_inner()) = next;
    }

    /// Emit the signals needed to go from `previous` to `next`.
    async fn emit_delta(
        emitter: SignalEmitter<'_>,
        previous: &Rendered,
        next: &Rendered,
        page_size: u32,
    ) -> zbus::Result<()> {
        let preedit_changed = previous.preedit != next.preedit
            || previous.preedit_visible != next.preedit_visible
            || (next.preedit_visible && previous.caret != next.caret);
        if preedit_changed {
            if next.preedit_visible {
                let end = next.preedit.chars().count() as u32;
                Self::update_preedit_text(
                    emitter.clone(),
                    wire::text_with_underline(&next.preedit, Some((0, end))),
                    next.caret,
                    true,
                    0,
                )
                .await?;
            } else {
                Self::update_preedit_text(emitter.clone(), wire::text(""), 0, false, 0).await?;
            }
        }

        let lookup_changed = previous.items != next.items
            || previous.cursor != next.cursor
            || previous.lookup_visible != next.lookup_visible;
        if lookup_changed {
            if next.lookup_visible {
                Self::update_lookup_table(
                    emitter,
                    wire::lookup_table(
                        &next.items,
                        next.cursor,
                        page_size.max(1),
                        ORIENTATION_VERTICAL,
                    ),
                    true,
                )
                .await?;
            } else {
                Self::update_lookup_table(
                    emitter,
                    wire::lookup_table(&[], 0, 1, ORIENTATION_VERTICAL),
                    false,
                )
                .await?;
            }
        }
        Ok(())
    }

    /// Emit the signals for a session [`Action`] and re-render the UI state.
    async fn apply_action(&self, emitter: &SignalEmitter<'_>, action: Action) -> bool {
        match action {
            Action::Forward => false,
            Action::Consumed => {
                self.sync_ui(emitter).await;
                true
            }
            Action::Commit(text) => {
                if let Err(err) = Self::commit_text(emitter.clone(), wire::text(&text)).await {
                    tracing::warn!(error = %err, "failed to emit CommitText");
                }
                self.sync_ui(emitter).await;
                true
            }
        }
    }

    /// Keep the `InputMode` / punctuation properties in sync with the core
    /// (Shift/CapsLock toggles `ascii_mode`).
    async fn sync_properties(&self, emitter: &SignalEmitter<'_>) {
        let (ascii_mode, schema_name) = self.mode_snapshot();
        if self.set_ascii_mode(ascii_mode) {
            self.emit_input_mode(emitter, ascii_mode, &schema_name)
                .await;
        }
    }

    /// Run a key through the core and update the UI (used by the panel's
    /// page/cursor methods, which IBus delivers as method calls, not keys).
    async fn forward_synthetic_key(&self, emitter: &SignalEmitter<'_>, keyval: u32) {
        let _gate = self.gate.lock().await;
        let action = self.session().key_synthetic(keyval);
        let _ = self.apply_action(emitter, action).await;
        self.sync_properties(emitter).await;
    }

    /// Reset the composition and hide all UI.
    async fn reset_and_hide(&self, emitter: &SignalEmitter<'_>) {
        let _gate = self.gate.lock().await;
        self.session().reset();
        self.sync_ui(emitter).await;
    }

    /// Spawn the preferences dialog (a separate GUI program, mirroring
    /// ibus-pinyin's `ibus-setup-pinyin`).
    fn spawn_settings() {
        let program = std::env::var("MOJIA_IME_SETTINGS")
            .or_else(|_| std::env::var("MOJIA_SETTINGS"))
            .ok()
            .map(PathBuf::from)
            .or_else(|| {
                std::env::current_exe()
                    .ok()
                    .map(|exe| exe.with_file_name("mojia-ime-settings"))
            })
            .filter(|path| path.exists())
            .unwrap_or_else(|| PathBuf::from("mojia-ime-settings"));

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
}

// ── D-Bus interface ────────────────────────────────────────────────────

/// The key path, kept out of the `#[zbus::interface]` block so the macro does
/// not export it as a D-Bus method.
impl MojiaEngine {
    /// Handles one key event. The caller must hold `self.gate` so key events,
    /// focus changes and resets are processed strictly in arrival order.
    async fn handle_key_event(&self, keyval: u32, state: u32, emitter: &SignalEmitter<'_>) -> bool {
        let is_press = state & wire::IBUS_RELEASE_MASK == 0;

        // Super/Hyper/Meta shortcuts always belong to the application, but
        // the mode state machine still observes them so a Shift release can
        // never leave a stale pending tap behind.
        if state & wire::IBUS_IGNORED_MODIFIERS != 0 {
            if self.session().observe_key(keyval, state, is_press) {
                self.sync_properties(emitter).await;
            }
            return false;
        }
        // Ctrl/Alt + letter is an application shortcut, not composition input.
        let chord = state & (wire::IBUS_CONTROL_MASK | wire::IBUS_MOD1_MASK);
        if chord != 0 && keyval < 0x100 && (keyval as u8).is_ascii_graphic() {
            if self.session().observe_key(keyval, state, is_press) {
                self.sync_properties(emitter).await;
            }
            return false;
        }

        // Password / PIN fields: let the application insert the character.
        // Composing there would both leak the reading to the panel and give
        // the user Chinese text in a field that expects a password.
        if self.is_sensitive() {
            self.session().cancel_mode_gesture();
            self.sync_ui(emitter).await;
            self.sync_properties(emitter).await;
            return false;
        }

        // The session owns the whole key path (core + full-width/punctuation
        // post-processing), so the Wayland frontend behaves identically.
        let action = self.session().key(keyval, state, is_press);
        let handled = self.apply_action(emitter, action).await;
        // Mode switches happen on key *releases* (which the core reports as
        // "forwarded"), so properties must be checked regardless of `handled`.
        self.sync_properties(emitter).await;
        handled
    }
}

#[zbus::interface(name = "org.freedesktop.IBus.Engine")]
impl MojiaEngine {
    async fn process_key_event(
        &self,
        keyval: u32,
        _keycode: u32,
        state: u32,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> bool {
        // The caller blocks until this method answers. A panic in the key path
        // would kill this D-Bus task instead: the application then waits for a
        // reply that never comes (GDBus gives up after 15 s, Chromium sooner),
        // which the user experiences as "按键没反应，过几秒才动"，and the input
        // context stays dead for every later key. Answer anyway.
        use futures_util::FutureExt as _;
        let body = async {
            // Acquire the gate before looking at any part of the event: this
            // preserves press/release event order even if zbus dispatches the
            // two method calls as concurrent tasks.
            let _gate = self.gate.lock().await;
            self.handle_key_event(keyval, state, &emitter).await
        };
        match std::panic::AssertUnwindSafe(body).catch_unwind().await {
            Ok(handled) => handled,
            Err(_) => {
                tracing::error!(keyval, "panic in the key path; dropping the composition");
                let _gate = self.gate.lock().await;
                self.session().reset();
                let _ = self.sync_ui(&emitter).await;
                false
            }
        }
    }

    async fn focus_in(&self, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        let _gate = self.gate.lock().await;
        // Pick up changes written by the settings dialog. Runtime mode is
        // owned by the session and is not overwritten by config reload.
        self.reload_config();
        // A password field that still has focus must stay in ASCII.
        self.apply_forced_ascii();
        let (ascii_mode, schema_name) = self.mode_snapshot();
        self.set_ascii_mode(ascii_mode);
        self.emit_register_properties(&emitter, ascii_mode, &schema_name)
            .await;

        // Force a full re-render: the panel may have lost track of our state
        // while another application had focus.
        *self.rendered.lock().unwrap_or_else(|e| e.into_inner()) = Rendered::default();
        self.sync_ui(&emitter).await;
    }

    async fn focus_out(&self) {
        let _gate = self.gate.lock().await;
        // A Shift tap interrupted by focus change must not leak into the next
        // input context.
        self.session().focus_out();
    }

    async fn reset(&self, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        self.reset_and_hide(&emitter).await;
        self.flush_user_dictionary();
    }

    async fn enable(&self, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        let _gate = self.gate.lock().await;
        self.reload_config();
        self.apply_forced_ascii();
        let (ascii_mode, schema_name) = self.mode_snapshot();
        self.set_ascii_mode(ascii_mode);
        self.emit_register_properties(&emitter, ascii_mode, &schema_name)
            .await;
    }

    async fn disable(&self, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        self.reset_and_hide(&emitter).await;
        self.flush_user_dictionary();
    }

    async fn page_up(&self, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        self.forward_synthetic_key(&emitter, wire::keyval::PAGE_UP)
            .await;
    }

    async fn page_down(&self, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        self.forward_synthetic_key(&emitter, wire::keyval::PAGE_DOWN)
            .await;
    }

    async fn cursor_up(&self, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        self.forward_synthetic_key(&emitter, wire::keyval::UP).await;
    }

    async fn cursor_down(&self, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        self.forward_synthetic_key(&emitter, wire::keyval::DOWN)
            .await;
    }

    /// `IBusEngine.ContentType` — `(purpose, hints)` from the focused widget.
    ///
    /// ibus-daemon writes this through `org.freedesktop.DBus.Properties.Set`
    /// whenever the client reports a new purpose (GTK/Qt do it for password
    /// entries). Without it the engine cannot know it is typing a secret.
    #[zbus(property(emits_changed_signal = "false"))]
    fn content_type(&self) -> (u32, u32) {
        self.session().content_type()
    }

    #[zbus(property)]
    fn set_content_type(&self, value: (u32, u32)) {
        // Property writes cannot emit signals; the next key (or focus event)
        // re-renders with the forced mode. Entering a password field always
        // involves focus and at least one key, so nothing is lost.
        self.update_content_type(value.0, value.1);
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
        let _gate = self.gate.lock().await;
        if self.is_sensitive() && name == "InputMode" {
            // Stays ASCII while a password field has focus.
            return;
        }
        match name.as_str() {
            "InputMode" => {
                let (ascii_mode, schema_name) = self.session().toggle_ascii();
                self.set_ascii_mode(ascii_mode);
                self.emit_input_mode(&emitter, ascii_mode, &schema_name)
                    .await;
                self.sync_ui(&emitter).await;
            }
            "mode.full" => {
                self.update_config(|config| config.set_full_width(!config.full_width()));
                self.emit_property(&emitter, Self::full_width_property(self.full_width()))
                    .await;
            }
            "mode.full_punct" => {
                self.update_config(|config| config.set_full_punct(!config.full_punct()));
                let (full_punct, ascii_mode) = {
                    let session = self.session();
                    (session.full_punct(), session.mode().0)
                };
                self.emit_property(&emitter, Self::full_punct_property(full_punct, !ascii_mode))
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

    /// The panel reports the index inside the current page. The page is
    /// derived from the core's highlighted candidate, so no adapter state can
    /// go stale here.
    async fn candidate_clicked(
        &self,
        index: u32,
        _button: u32,
        _state: u32,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) {
        let _gate = self.gate.lock().await;
        // The panel reports an index inside the current page; the session
        // knows where that page starts (it is derived from the highlighted
        // candidate, so no paging state can go stale here).
        let action = self.session().select_in_page(index as usize);
        let _ = self.apply_action(&emitter, action).await;
        self.sync_properties(&emitter).await;
    }

    async fn set_surrounding_text(&self, _text: Value<'_>, _cursor_pos: u32, _anchor_pos: u32) {}

    async fn process_hand_writing_event(&self, _coordinates: Vec<f64>) {}

    async fn cancel_hand_writing(&self, _n_strokes: u32) {}

    // ── Signals ────────────────────────────────────────────────────────

    #[zbus(signal)]
    async fn commit_text(emitter: SignalEmitter<'_>, text: Value<'_>) -> zbus::Result<()>;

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
    async fn register_properties(emitter: SignalEmitter<'_>, props: Value<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn update_property(emitter: SignalEmitter<'_>, prop: Value<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn forward_key_event(
        emitter: SignalEmitter<'_>,
        keyval: u32,
        keycode: u32,
        state: u32,
    ) -> zbus::Result<()>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use mojia_ime_core::{compile_dict, save_compiled_dict};
    use mojia_ime_session::{
        is_sensitive_content, punctuation_commit, schema_from_config, INPUT_HINT_PRIVATE,
        INPUT_PURPOSE_PASSWORD, INPUT_PURPOSE_PIN,
    };
    use std::sync::atomic::{AtomicU64, Ordering};

    const MINI_DICT: &str = include_str!("../../../../data/ime/mini.dict.yaml");
    static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

    fn mini_dictionary() -> Arc<mojia_ime_core::Dictionary> {
        let unique = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "mojia-ime-ibus-test-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("mini.dict.yaml");
        std::fs::write(&source, MINI_DICT).unwrap();
        let compiled = compile_dict(&source, &dir).unwrap();
        let prism = dir.join("pinyin.prism.bin");
        let table = dir.join("pinyin.table.bin");
        save_compiled_dict(&compiled, &prism, &table).unwrap();
        Arc::new(mojia_ime_core::Dictionary::load(&prism, &table).unwrap())
    }

    fn mini_dictionary_set() -> Arc<DictionarySet> {
        Arc::new(DictionarySet::single(mini_dictionary()))
    }

    fn test_engine(user_dict: Option<Arc<std::sync::RwLock<UserDictionary>>>) -> MojiaEngine {
        let config = Arc::new(Mutex::new(Config::default()));
        MojiaEngine::new(Some(mini_dictionary_set()), user_dict, None, config)
    }

    fn in_memory_user_dict() -> Arc<std::sync::RwLock<UserDictionary>> {
        Arc::new(std::sync::RwLock::new(UserDictionary::in_memory()))
    }

    fn type_str(engine: &MojiaEngine, input: &str) {
        let mut guard = engine.session();
        for ch in input.chars() {
            guard.key(ch as u32, 0, true);
        }
    }

    fn key(engine: &MojiaEngine, keyval: u32) -> Action {
        engine.session().key(keyval, 0, true)
    }

    fn render_now(engine: &MojiaEngine) -> View {
        engine.session().view()
    }

    #[test]
    fn punctuation_comes_from_the_table() {
        let table = mojia_ime_core::resource::shared_punct_table();
        // rime-ice's half shape commits everything directly.
        assert_eq!(
            punctuation_commit(&table, ',', false).as_deref(),
            Some("，")
        );
        assert_eq!(
            punctuation_commit(&table, '[', false).as_deref(),
            Some("【")
        );
        assert_eq!(
            punctuation_commit(&table, '{', false).as_deref(),
            Some("「")
        );
        assert_eq!(
            punctuation_commit(&table, '^', false).as_deref(),
            Some("……")
        );
        assert_eq!(
            punctuation_commit(&table, '\\', false).as_deref(),
            Some("、")
        );
        assert_eq!(punctuation_commit(&table, '`', false).as_deref(), Some("·"));
        // Full shape keeps rime's lists; the first variant is committed.
        assert_eq!(punctuation_commit(&table, '<', true).as_deref(), Some("《"));
        assert_eq!(punctuation_commit(&table, '@', true).as_deref(), Some("＠"));
        // A key the table does not know goes to the application.
        assert_eq!(punctuation_commit(&table, 'z', false), None);
    }

    #[test]
    fn render_projects_preedit_and_candidates() {
        let engine = test_engine(None);
        type_str(&engine, "nihao");
        let rendered = render_now(&engine);
        assert_eq!(rendered.preedit, "ni hao", "syllables are separated");
        assert!(rendered.preedit_visible);
        assert_eq!(rendered.caret, 6);
        assert!(rendered.lookup_visible);
        assert_eq!(rendered.items.first().map(String::as_str), Some("你好"));
        assert_eq!(rendered.cursor, 0);
    }

    /// Some users separate syllables with `'` (`ni'hao`). The apostrophe is
    /// part of the input code: it must neither commit the preceding text nor
    /// be swallowed as punctuation. `express_editor`'s direct-commit used to
    /// do exactly that once the speller had rejected the key.
    #[test]
    fn apostrophe_separates_syllables() {
        for (typed, expected) in [("ni'hao", "你好"), ("zhong'guo", "中国")] {
            let engine = test_engine(None);
            let mut guard = engine.session();
            for ch in typed.chars() {
                let action = guard.key(ch as u32, 0, true);
                assert!(
                    !matches!(action, Action::Commit(_)),
                    "typing {ch:?} of {typed:?} committed the composition: {action:?}"
                );
            }
            drop(guard);

            let rendered = render_now(&engine);
            assert!(rendered.preedit_visible, "composition stays open");
            assert_eq!(
                rendered.items.first().map(String::as_str),
                Some(expected),
                "{typed:?} → {expected:?}"
            );
        }
    }

    #[test]
    fn punctuation_waits_for_the_user() {
        let engine = test_engine(None);
        type_str(&engine, "nihao,");

        // The mark is shown behind the composition instead of committing the
        // half-typed code (express_editor's direct commit is off for it).
        let rendered = render_now(&engine);
        assert_eq!(rendered.preedit, "ni hao，");
        assert_eq!(rendered.items.first().map(String::as_str), Some("你好，"));

        assert_eq!(
            key(&engine, wire::keyval::SPACE),
            Action::Commit("你好，".into())
        );
    }

    #[test]
    fn render_is_empty_after_reset() {
        let engine = test_engine(None);
        type_str(&engine, "nihao");
        engine.session().reset();
        assert_eq!(render_now(&engine), Rendered::default());
    }

    #[test]
    fn render_sends_the_whole_list_with_a_global_cursor() {
        // GNOME Shell's panel slices pages itself and only draws its pager when
        // the table holds more than one page, so the engine must not pre-slice.
        let engine = test_engine(None);
        type_str(&engine, "nihao");
        let rendered = render_now(&engine);
        assert_eq!(rendered.items.len(), 2, "mini dictionary has 你好 and 你");
        assert_eq!(rendered.cursor, 0);

        assert!(engine.session().highlight_candidate(1));
        let moved = render_now(&engine);
        assert_eq!(moved.cursor, 1, "the cursor indexes the whole list");
        assert_eq!(moved.items, rendered.items);
    }

    #[test]
    fn raw_commit_is_not_learned_but_candidate_is() {
        let user_dict = in_memory_user_dict();
        let engine = test_engine(Some(Arc::clone(&user_dict)));

        // Return commits the raw code; that must never become a candidate.
        type_str(&engine, "nihao");
        assert!(matches!(
            key(&engine, wire::keyval::RETURN),
            Action::Commit(_)
        ));
        assert!(
            user_dict.read().unwrap().lookup_prefix("", 10).is_empty(),
            "raw input must not be memorised"
        );

        // Selecting a genuine candidate does learn a phrase.
        type_str(&engine, "nihao");
        assert!(matches!(
            key(&engine, wire::keyval::SPACE),
            Action::Commit(_)
        ));
        let learned = user_dict.read().unwrap().lookup("ni hao");
        assert_eq!(learned.first().map(|e| e.text.as_str()), Some("你好"));
    }

    #[test]
    fn user_dictionary_is_shared_between_contexts() {
        let user_dict = in_memory_user_dict();
        let context_a = test_engine(Some(Arc::clone(&user_dict)));
        // Second context created *before* anything is learned; it must still
        // see the entries learned by the first one.
        let context_b = test_engine(Some(Arc::clone(&user_dict)));

        type_str(&context_a, "nihao");
        assert!(matches!(
            key(&context_a, wire::keyval::SPACE),
            Action::Commit(_)
        ));

        type_str(&context_b, "nihao");
        let rendered = render_now(&context_b);
        assert_eq!(
            rendered.items.first().map(String::as_str),
            Some("你好"),
            "learned phrase should rank first in every context"
        );
    }

    #[test]
    fn sensitive_fields_force_ascii_and_drop_the_composition() {
        let engine = test_engine(None);
        assert!(!engine.is_sensitive());

        type_str(&engine, "nihao");
        assert!(!render_now(&engine).preedit.is_empty());

        // GTK/Qt report IBUS_INPUT_PURPOSE_PASSWORD for password entries.
        assert!(engine.update_content_type(INPUT_PURPOSE_PASSWORD, 0));
        assert!(engine.is_sensitive());
        let state = engine.session();
        assert!(state.context().get_option("ascii_mode"), "must be ASCII");
        assert!(
            state.context().input.is_empty(),
            "composition must be dropped"
        );
        assert!(state.candidate_strings().is_empty());
        drop(state);

        // Leaving the field restores the mode the user had.
        assert!(!engine.update_content_type(0, 0));
        assert!(!engine.is_sensitive());
        assert!(!engine.session().context().get_option("ascii_mode"));
    }

    #[test]
    fn pin_and_private_hint_are_sensitive_too() {
        assert!(is_sensitive_content(INPUT_PURPOSE_PIN, 0));
        assert!(is_sensitive_content(0, INPUT_HINT_PRIVATE));
        assert!(is_sensitive_content(
            INPUT_PURPOSE_PASSWORD,
            INPUT_HINT_PRIVATE
        ));
        assert!(!is_sensitive_content(0, 0));
        assert!(!is_sensitive_content(1, 0)); // ALPHA
        assert!(!is_sensitive_content(2, 0)); // DIGITS (still an IME field)
    }

    #[test]
    fn sensitive_mode_does_not_clobber_the_users_ascii_preference() {
        let engine = test_engine(None);
        // User switched to ASCII, then focuses a password field and a normal
        // field again: the ASCII preference must survive.
        engine
            .session()
            .context_mut()
            .set_option("ascii_mode", true);
        assert!(engine.update_content_type(INPUT_PURPOSE_PASSWORD, 0));
        assert!(!engine.update_content_type(0, 0));
        assert!(engine.session().context().get_option("ascii_mode"));
    }

    #[test]
    fn schema_from_config_keeps_components() {
        let config = Config::default();
        let schema = schema_from_config(&config);
        assert_eq!(schema.page_size, config.menu.page_size);
        assert_eq!(schema.engine_processors, config.engine.processors);
    }
}
