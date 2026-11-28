use std::collections::HashMap;

/// Manages toggle options (switches) like ascii_mode, full_shape, etc.
///
/// In librime, switches are defined in the schema and managed by the Switcher
/// processor. Each switch can be a toggle, a radio group, or a list.
#[derive(Debug, Clone)]
pub struct Switches {
    options: HashMap<String, bool>,
}

impl Switches {
    pub fn new() -> Self {
        let mut s = Switches {
            options: HashMap::new(),
        };
        // Default options
        s.options.insert("ascii_mode".to_string(), false);
        s.options.insert("full_shape".to_string(), false);
        s.options.insert("simplification".to_string(), false);
        s.options.insert("extended_charset".to_string(), false);
        s
    }

    pub fn toggle(&mut self, name: &str) {
        let current = self.options.get(name).copied().unwrap_or(false);
        self.options.insert(name.to_string(), !current);
    }

    pub fn set(&mut self, name: &str, value: bool) {
        self.options.insert(name.to_string(), value);
    }

    pub fn get(&self, name: &str) -> bool {
        self.options.get(name).copied().unwrap_or(false)
    }

    pub fn is_ascii_mode(&self) -> bool {
        self.get("ascii_mode")
    }

    pub fn set_ascii_mode(&mut self, value: bool) {
        self.set("ascii_mode", value);
    }

    pub fn is_full_shape(&self) -> bool {
        self.get("full_shape")
    }

    pub fn is_simplification(&self) -> bool {
        self.get("simplification")
    }
}

impl Default for Switches {
    fn default() -> Self {
        Self::new()
    }
}
