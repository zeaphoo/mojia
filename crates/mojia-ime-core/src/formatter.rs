//! Formatter: formats text for display.
//!
//! Mirrors librime's `rime/formatter.h`

/// Formats text in-place (mirrors librime's `Formatter::Format(string* text)`).
pub trait Formatter: Send + Sync {
    /// Format the given text string in-place.
    fn format(&self, text: &mut String);
}

/// A no-op formatter that leaves text unchanged.
#[derive(Debug, Clone, Default)]
pub struct EmptyFormatter;

impl Formatter for EmptyFormatter {
    fn format(&self, _text: &mut String) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_formatter_preserves_text() {
        let f = EmptyFormatter;
        let mut s = "hello".to_string();
        f.format(&mut s);
        assert_eq!(s, "hello");
    }
}
