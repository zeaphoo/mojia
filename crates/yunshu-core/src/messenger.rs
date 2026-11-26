//! Messenger: signal/message broadcasting system.
//!
//! Mirrors librime's `rime/messenger.h`
//!
//! librime uses `signal<void(const string&, const string&)>` — a signal that
//! can have multiple connected slots, each receiving (message_type, message_value).

use std::sync::{Arc, Mutex};

/// The callback type for a single handler: receives (message_type, message_value).
type Handler = Arc<dyn Fn(&str, &str) + Send + Sync>;

/// Broadcasts messages to registered handlers.
///
/// In librime, `Messenger` is a base class mixed into components that need
/// to emit signals. The `message_sink()` returns a reference to the internal
/// `signal`, which callers connect to.
///
/// Multiple handlers can be registered; each receives every message.
#[derive(Default)]
pub struct Messenger {
    handlers: Mutex<Vec<Handler>>,
}

impl Messenger {
    pub fn new() -> Self {
        Self {
            handlers: Mutex::new(Vec::new()),
        }
    }

    /// Add a message handler. Multiple handlers are supported.
    pub fn connect(&self, handler: Handler) {
        self.handlers.lock().unwrap().push(handler);
    }

    /// Send (broadcast) a message to all registered handlers.
    pub fn send(&self, msg_type: &str, msg_value: &str) {
        let handlers = self.handlers.lock().unwrap();
        for handler in handlers.iter() {
            handler(msg_type, msg_value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_messenger_send() {
        let m = Messenger::new();
        let received = Arc::new(Mutex::new(Vec::new()));
        let r = received.clone();
        m.connect(Arc::new(move |t, v| {
            r.lock().unwrap().push((t.to_string(), v.to_string()));
        }));
        m.send("deploy", "start");
        m.send("deploy", "success");

        let msgs = received.lock().unwrap();
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0], ("deploy".to_string(), "start".to_string()));
        assert_eq!(msgs[1], ("deploy".to_string(), "success".to_string()));
    }

    #[test]
    fn test_messenger_no_handler() {
        let m = Messenger::new();
        // Should not panic
        m.send("test", "value");
    }

    #[test]
    fn test_messenger_multiple_handlers() {
        let m = Messenger::new();
        let received1 = Arc::new(Mutex::new(Vec::new()));
        let received2 = Arc::new(Mutex::new(Vec::new()));
        let r1 = received1.clone();
        let r2 = received2.clone();
        m.connect(Arc::new(move |t, v| {
            r1.lock().unwrap().push((t.to_string(), v.to_string()));
        }));
        m.connect(Arc::new(move |t, v| {
            r2.lock().unwrap().push((t.to_string(), v.to_string()));
        }));
        m.send("deploy", "start");

        assert_eq!(received1.lock().unwrap().len(), 1);
        assert_eq!(received2.lock().unwrap().len(), 1);
    }
}
