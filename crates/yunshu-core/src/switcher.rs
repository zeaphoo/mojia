//! Switcher: schema switching and option management processor.
//!
//! Mirrors librime's `rime/switcher.h` and `rime/switcher.cc`
//!
//! Handles:
//! - Schema switching via keyboard shortcuts (Ctrl+`, F4)
//! - Option toggling (traditional/simplified, full/half, etc.)
//! - Option persistence to user config
//! - Schema list management

use crate::config::config_component::Config;
use crate::config::config_types::*;
use crate::context::Context;
use crate::key_event::KeyEvent;
use crate::processor::{ProcessResult, Processor};
use crate::ticket::Ticket;

/// Switcher: handles schema switching via keyboard shortcuts.
///
/// When activated (e.g. Ctrl+`), the switcher intercepts key events
/// and presents schema/option choices as candidates.
#[derive(Debug)]
pub struct Switcher {
    ticket: Ticket,
    caption: String,
    active: bool,
    /// Available schema IDs.
    schema_list: Vec<String>,
    /// Currently selected schema index.
    current_schema_index: usize,
    /// Options that should be auto-saved.
    save_options: Vec<String>,
}

impl Switcher {
    pub fn new(ticket: Ticket) -> Self {
        Switcher {
            ticket,
            caption: "方案选单".to_string(),
            active: false,
            schema_list: Vec::new(),
            current_schema_index: 0,
            save_options: vec![
                "ascii_mode".to_string(),
                "full_shape".to_string(),
                "ascii_punct".to_string(),
                "simplification".to_string(),
            ],
        }
    }

    // ── Schema list ─────────────────────────────────────────────────

    /// Iterate over schema list entries in a config.
    /// Returns count of entries processed.
    pub fn for_each_schema_list_entry<F>(config: &Config, mut process_entry: F) -> usize
    where
        F: FnMut(&str) -> bool,
    {
        let mut count = 0;
        if let Some(schema_list) = config.get_list("schema_list") {
            for item in &schema_list.seq {
                if let ConfigItem::Map(map) = item {
                    if let Some(ConfigItem::Scalar(schema_prop)) = map.get("schema") {
                        if process_entry(&schema_prop.value) {
                            count += 1;
                        }
                    }
                }
            }
        }
        count
    }

    /// Load available schema IDs from config.
    pub fn load_schema_list(&mut self, config: &Config) {
        self.schema_list.clear();
        Self::for_each_schema_list_entry(config, |schema_id| {
            self.schema_list.push(schema_id.to_string());
            true
        });
    }

    // ── Schema switching ────────────────────────────────────────────

    /// Set the active schema by ID.
    pub fn set_active_schema(&mut self, schema_id: &str) {
        for (i, id) in self.schema_list.iter().enumerate() {
            if id == schema_id {
                self.current_schema_index = i;
                return;
            }
        }
    }

    /// Select the next schema in the list.
    pub fn select_next_schema(&mut self) -> bool {
        if self.schema_list.is_empty() {
            return false;
        }
        self.current_schema_index =
            (self.current_schema_index + 1) % self.schema_list.len();
        true
    }

    /// Get the current schema ID.
    pub fn current_schema_id(&self) -> Option<&str> {
        self.schema_list.get(self.current_schema_index).map(|s| s.as_str())
    }

    /// Get the schema list.
    pub fn schema_list(&self) -> &[String] {
        &self.schema_list
    }

    // ── Option management ───────────────────────────────────────────

    /// Check if an option should be auto-saved to user config.
    pub fn is_auto_save(&self, option: &str) -> bool {
        self.save_options.iter().any(|o| o == option)
    }

    /// Add an option to the auto-save list.
    pub fn add_save_option(&mut self, option: &str) {
        if !self.is_auto_save(option) {
            self.save_options.push(option.to_string());
        }
    }

    // ── Activation ──────────────────────────────────────────────────

    /// Activate the switcher (enter schema/option selection mode).
    pub fn activate(&mut self) {
        self.active = true;
    }

    /// Deactivate the switcher.
    pub fn deactivate(&mut self) {
        self.active = false;
    }

    /// Check if the switcher is active.
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Get the caption shown when switcher is active.
    pub fn caption(&self) -> &str {
        &self.caption
    }

    /// Set the caption.
    pub fn set_caption(&mut self, caption: &str) {
        self.caption = caption.to_string();
    }
}

impl Processor for Switcher {
    fn process_key_event(&self, key_event: &KeyEvent, ctx: &mut Context) -> ProcessResult {
        // Handle Ctrl+` or F4 for schema switching
        if key_event.ctrl() && key_event.keycode == 0x60 {
            // ` key with Ctrl → toggle switcher
            ProcessResult::Accepted
        } else if key_event.keycode == 0xFFC7 {
            // F4 key
            ProcessResult::Accepted
        } else {
            ProcessResult::Noop
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_switcher_new() {
        let ticket = Ticket::null();
        let switcher = Switcher::new(ticket);
        assert!(!switcher.is_active());
        assert_eq!(switcher.caption(), "方案选单");
    }

    #[test]
    fn test_activation() {
        let ticket = Ticket::null();
        let mut switcher = Switcher::new(ticket);
        assert!(!switcher.is_active());
        switcher.activate();
        assert!(switcher.is_active());
        switcher.deactivate();
        assert!(!switcher.is_active());
    }

    #[test]
    fn test_auto_save_options() {
        let ticket = Ticket::null();
        let switcher = Switcher::new(ticket);
        assert!(switcher.is_auto_save("ascii_mode"));
        assert!(switcher.is_auto_save("full_shape"));
        assert!(!switcher.is_auto_save("unknown_option"));
    }

    #[test]
    fn test_select_next_schema_empty() {
        let ticket = Ticket::null();
        let mut switcher = Switcher::new(ticket);
        assert!(!switcher.select_next_schema());
        assert_eq!(switcher.current_schema_id(), None);
    }

    #[test]
    fn test_select_next_schema() {
        let ticket = Ticket::null();
        let mut switcher = Switcher::new(ticket);
        switcher.schema_list = vec![
            "luna_pinyin".to_string(),
            "bopomofo".to_string(),
            "cangjie5".to_string(),
        ];
        assert_eq!(switcher.current_schema_id(), Some("luna_pinyin"));
        switcher.select_next_schema();
        assert_eq!(switcher.current_schema_id(), Some("bopomofo"));
        switcher.select_next_schema();
        assert_eq!(switcher.current_schema_id(), Some("cangjie5"));
        switcher.select_next_schema();
        assert_eq!(switcher.current_schema_id(), Some("luna_pinyin"));
    }

    #[test]
    fn test_set_active_schema() {
        let ticket = Ticket::null();
        let mut switcher = Switcher::new(ticket);
        switcher.schema_list = vec![
            "luna_pinyin".to_string(),
            "bopomofo".to_string(),
        ];
        switcher.set_active_schema("bopomofo");
        assert_eq!(switcher.current_schema_id(), Some("bopomofo"));
    }
}
