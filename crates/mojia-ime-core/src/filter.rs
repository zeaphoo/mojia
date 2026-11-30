/// Everything a filter may need to know about the context it runs in.
///
/// Filters are instantiated once per engine and shared by every segment, so
/// the per-keystroke state (input code, option switches) travels with the
/// menu instead of living inside the filter. A snapshot is needed rather
/// than `&Context` because the menu itself is stored inside the context.
#[derive(Debug, Default, Clone)]
pub struct FilterEnv {
    /// Input code of the whole composition.
    pub input: String,
    /// Option switches as of this keystroke (`emoji`, `traditionalization`, ...).
    pub options: std::collections::HashMap<String, bool>,
    /// Text committed before this composition, for the personal n-gram.
    pub last_commit: String,
}

impl FilterEnv {
    pub fn option(&self, name: &str) -> bool {
        self.options.get(name).copied().unwrap_or(false)
    }
}

/// Filter trait — re-exported from processor for clarity.
pub use crate::processor::Filter;
