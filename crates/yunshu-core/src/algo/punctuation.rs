//! Punctuation shape conversion and full-width ASCII, mirroring rime's
//! `symbols.yaml` (`punctuation:/half_shape` and `/full_shape`) and
//! ibus-pinyin's half/full-width converter.
//!
//! Only the first mapping of each rime list is used: rime shows the
//! alternatives in a candidate window, which the panel-driven IBus frontend
//! does not support yet.

/// Alternating state for paired quotes.
#[derive(Debug, Clone, Copy)]
pub struct QuoteState {
    single_open: bool,
    double_open: bool,
}

impl Default for QuoteState {
    fn default() -> Self {
        Self {
            single_open: true,
            double_open: true,
        }
    }
}

/// Convert ASCII to full-width forms: `!`..`~` → U+FF01..U+FF5E,
/// space → U+3000. Non-ASCII characters are left untouched.
pub fn to_full_width(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            ' ' => '\u{3000}',
            '\u{21}'..='\u{7e}' => {
                char::from_u32(c as u32 + 0xfee0).unwrap_or(c)
            }
            other => other,
        })
        .collect()
}

/// Map one character according to rime's punctuation table.
///
/// `full_shape` selects the `full_shape` table (used when full-width mode is
/// on); otherwise `half_shape` is used. Returns `None` for characters that
/// should be passed through to the application.
pub fn punctuation(
    ch: char,
    full: bool,
    quotes: &mut QuoteState,
) -> Option<&'static str> {
    let mapped = match ch {
        '\'' => {
            let open = quotes.single_open;
            quotes.single_open = !open;
            return Some(if open { "‘" } else { "’" });
        }
        '"' => {
            let open = quotes.double_open;
            quotes.double_open = !open;
            return Some(if open { "“" } else { "”" });
        }
        _ if full => full_shape_table(ch)?,
        _ => half_shape_table(ch)?,
    };
    Some(mapped)
}

fn half_shape_table(ch: char) -> Option<&'static str> {
    Some(match ch {
        ',' => "，",
        '.' => "。",
        '<' => "《",
        '>' => "》",
        '/' => "、",
        '?' => "？",
        ';' => "；",
        ':' => "：",
        '\\' => "、",
        '|' => "·",
        '`' => "`",
        '~' => "~",
        '!' => "！",
        '@' => "@",
        '#' => "#",
        '%' => "%",
        '$' => "￥",
        '^' => "……",
        '&' => "&",
        '*' => "*",
        '(' => "（",
        ')' => "）",
        '-' => "-",
        '_' => "——",
        '+' => "+",
        '=' => "=",
        '[' => "「",
        ']' => "」",
        '{' => "『",
        '}' => "』",
        _ => return None,
    })
}

fn full_shape_table(ch: char) -> Option<&'static str> {
    Some(match ch {
        ' ' => "\u{3000}",
        ',' => "，",
        '.' => "。",
        '<' => "《",
        '>' => "》",
        '/' => "／",
        '?' => "？",
        ';' => "；",
        ':' => "：",
        '\\' => "、",
        '|' => "·",
        '`' => "｀",
        '~' => "～",
        '!' => "！",
        '@' => "＠",
        '#' => "＃",
        '%' => "％",
        '$' => "￥",
        '^' => "……",
        '&' => "＆",
        '*' => "＊",
        '(' => "（",
        ')' => "）",
        '-' => "－",
        '_' => "——",
        '+' => "＋",
        '=' => "＝",
        '[' => "「",
        ']' => "」",
        '{' => "『",
        '}' => "』",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_width_ascii() {
        assert_eq!(to_full_width("abc 123!"), "ａｂｃ　１２３！");
        assert_eq!(to_full_width("你好"), "你好");
    }

    #[test]
    fn half_shape_punctuation() {
        let mut q = QuoteState::default();
        assert_eq!(punctuation(',', false, &mut q), Some("，"));
        assert_eq!(punctuation('.', false, &mut q), Some("。"));
        assert_eq!(punctuation('/', false, &mut q), Some("、"));
        assert_eq!(punctuation('a', false, &mut q), None);
    }

    #[test]
    fn full_shape_punctuation() {
        let mut q = QuoteState::default();
        assert_eq!(punctuation('/', true, &mut q), Some("／"));
        assert_eq!(punctuation('@', true, &mut q), Some("＠"));
        assert_eq!(punctuation(' ', true, &mut q), Some("\u{3000}"));
    }

    #[test]
    fn quotes_alternate() {
        let mut q = QuoteState::default();
        assert_eq!(punctuation('"', false, &mut q), Some("“"));
        assert_eq!(punctuation('"', false, &mut q), Some("”"));
        assert_eq!(punctuation('"', false, &mut q), Some("“"));
        assert_eq!(punctuation('\'', false, &mut q), Some("‘"));
        assert_eq!(punctuation('\'', false, &mut q), Some("’"));
    }
}
