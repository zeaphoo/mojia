//! Service: top-level input method service managing session lifecycle.
//!
//! Mirrors librime's `rime/service.h` and `rime/service.cc`
//!
//! Provides:
//! - Service singleton (global instance)
//! - Session management (create, destroy, cleanup stale)
//! - Key event processing through session engines
//! - Notification handler for commit/message events

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::dict_loader::Dictionary;
use crate::engine::PinyinEngine;
use crate::key_event::KeyEvent;
use crate::schema::Schema;
use crate::{Engine, KeyAction};

/// Session ID type. Mirrors librime's `uintptr_t SessionId`.
pub type SessionId = u64;

/// Invalid session ID constant.
pub const INVALID_SESSION_ID: SessionId = 0;

/// Session lifespan in seconds (5 minutes of inactivity).
pub const SESSION_LIFESPAN: u64 = 5 * 60;

/// A session wraps an Engine and tracks activity / commit text.
///
/// Mirrors librime's `Session` class.
pub struct Session {
    engine: Option<PinyinEngine>,
    last_active_time: u64,
    commit_text: String,
}

impl Session {
    /// Create a new session with a fresh engine.
    pub fn new() -> Self {
        let engine = PinyinEngine::new(Dictionary::empty());
        Session {
            engine: Some(engine),
            last_active_time: current_time(),
            commit_text: String::new(),
        }
    }

    /// Get a reference to the engine.
    pub fn engine(&self) -> Option<&PinyinEngine> {
        self.engine.as_ref()
    }

    /// Get a mutable reference to the engine.
    pub fn get_engine_mut(&mut self) -> &mut PinyinEngine {
        self.engine.get_or_insert_with(|| PinyinEngine::new(Dictionary::empty()))
    }
    pub fn process_key(&mut self, key_event: &KeyEvent) -> KeyAction {
        match &mut self.engine {
            Some(engine) => {
                engine.process_key(key_event.keycode, key_event.modifier.bits(), true)
            }
            None => KeyAction::Forward,
        }
    }

    /// Update last active timestamp.
    pub fn activate(&mut self) {
        self.last_active_time = current_time();
    }

    /// Reset accumulated commit text.
    pub fn reset_commit_text(&mut self) {
        self.commit_text.clear();
    }

    /// Commit the current composition and return whether text was generated.
    pub fn commit_composition(&mut self) -> bool {
        if let Some(engine) = &mut self.engine {
            // Send Enter key to commit
            let key = KeyEvent::default();
            let action = engine.process_key(key.keycode, key.modifier.bits(), true);
            match action {
                KeyAction::Commit(text) => {
                    self.commit_text.push_str(&text);
                    true
                }
                _ => false,
            }
        } else {
            false
        }
    }

    /// Clear (abort) the current composition.
    pub fn clear_composition(&mut self) {
        if let Some(engine) = &mut self.engine {
            engine.reset();
        }
    }

    /// Apply a new schema to the engine.
    pub fn apply_schema(&mut self, _schema: &Schema) {
        // In librime: engine_->ApplySchema(schema)
    }

    /// Time of last user activity.
    pub fn last_active_time(&self) -> u64 {
        self.last_active_time
    }

    /// Accumulated commit text since last reset.
    pub fn commit_text(&self) -> &str {
        &self.commit_text
    }
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

/// The global Service singleton.
///
/// Mirrors librime's `Service` class.
/// Manages multiple concurrent input sessions (one per text field).
pub struct Service {
    sessions: HashMap<SessionId, Session>,
    next_session_id: SessionId,
    started: bool,
}

impl Service {
    /// Create a new Service instance.
    pub fn new() -> Self {
        Service {
            sessions: HashMap::new(),
            next_session_id: 1,
            started: false,
        }
    }

    // ── Lifecycle ───────────────────────────────────────────────────

    /// Start the service.
    pub fn start(&mut self) {
        self.started = true;
    }

    /// Stop the service and clean up all sessions.
    pub fn stop(&mut self) {
        self.started = false;
        self.cleanup_all_sessions();
    }

    /// Whether the service is running.
    pub fn is_started(&self) -> bool {
        self.started
    }

    /// Whether the service is disabled (not started or in maintenance).
    pub fn disabled(&self) -> bool {
        !self.started
    }

    // ── Session management ──────────────────────────────────────────

    /// Create a new session and return its ID.
    /// Returns INVALID_SESSION_ID if the service is disabled.
    pub fn create_session(&mut self) -> SessionId {
        if self.disabled() {
            return INVALID_SESSION_ID;
        }

        let mut session = Session::new();
        session.activate();
        let id = self.next_session_id;
        self.next_session_id += 1;
        self.sessions.insert(id, session);
        id
    }

    /// Get a mutable reference to a session by ID.
    pub fn get_session(&mut self, session_id: SessionId) -> Option<&mut Session> {
        if self.disabled() {
            return None;
        }
        self.sessions.get_mut(&session_id).map(|s| {
            s.activate();
            s
        })
    }

    /// Destroy a session by ID.
    /// Returns true if the session was found and removed.
    pub fn destroy_session(&mut self, session_id: SessionId) -> bool {
        self.sessions.remove(&session_id).is_some()
    }

    /// Remove sessions that have been inactive for SESSION_LIFESPAN seconds.
    pub fn cleanup_stale_sessions(&mut self) -> usize {
        let now = current_time();
        let count = self.sessions.len();
        self.sessions.retain(|_, session| {
            session.last_active_time() + SESSION_LIFESPAN > now
        });
        count - self.sessions.len()
    }

    /// Remove all sessions.
    pub fn cleanup_all_sessions(&mut self) {
        self.sessions.clear();
    }

    /// Get the number of active sessions.
    pub fn session_count(&self) -> usize {
        self.sessions.len()
    }

    // ── Notifications ───────────────────────────────────────────────

    /// Send a notification (placeholder for notification handler).
    pub fn notify(&self, _session_id: SessionId, _message_type: &str, _message_value: &str) {
        // In full implementation: call registered notification handler
    }

    // ── Singleton ───────────────────────────────────────────────────

    /// Create a new global-style Service instance.
    /// Since PinyinEngine is not Send, each caller creates its own instance.
    pub fn instance() -> Service {
        Service::new()
    }
}

impl Default for Service {
    fn default() -> Self {
        Self::new()
    }
}

// ── Helpers ────────────────────────────────────────────────────────

/// Get current time in seconds since UNIX epoch (for session timestamps).
fn current_time() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_service_lifecycle() {
        let mut svc = Service::new();
        assert!(!svc.is_started());
        svc.start();
        assert!(svc.is_started());
        svc.stop();
        assert!(!svc.is_started());
    }

    #[test]
    fn test_create_and_destroy_session() {
        let mut svc = Service::new();
        svc.start();

        let id = svc.create_session();
        assert_ne!(id, INVALID_SESSION_ID);
        assert_eq!(svc.session_count(), 1);

        assert!(svc.get_session(id).is_some());
        assert!(svc.destroy_session(id));
        assert_eq!(svc.session_count(), 0);
    }

    #[test]
    fn test_create_session_disabled() {
        let mut svc = Service::new();
        let id = svc.create_session();
        assert_eq!(id, INVALID_SESSION_ID);
    }

    #[test]
    fn test_cleanup_all_sessions() {
        let mut svc = Service::new();
        svc.start();
        svc.create_session();
        svc.create_session();
        assert_eq!(svc.session_count(), 2);
        svc.cleanup_all_sessions();
        assert_eq!(svc.session_count(), 0);
    }

    #[test]
    fn test_destroy_nonexistent_session() {
        let mut svc = Service::new();
        svc.start();
        assert!(!svc.destroy_session(999));
    }

    #[test]
    fn test_session_activate() {
        let mut session = Session::new();
        let before = session.last_active_time();
        std::thread::sleep(std::time::Duration::from_millis(10));
        session.activate();
        assert!(session.last_active_time() >= before);
    }

    #[test]
    fn test_session_reset_commit_text() {
        let mut session = Session::new();
        assert_eq!(session.commit_text(), "");
        session.reset_commit_text();
        assert_eq!(session.commit_text(), "");
    }
}
