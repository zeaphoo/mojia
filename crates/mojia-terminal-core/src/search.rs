//! 搜索：把用户输入当**字面量**，转成 PCRE2 模式。
//!
//! VTE 的搜索接口吃的是 PCRE2 模式 + **PCRE2 标志位**（不是 GLib 的 GRegex 标志），
//! 而且有两个硬性要求（实测见 `docs/19-terminal-plan.md` §7.2）：
//! 1. 必须用 `Regex::for_search()` 而不是 `for_match()`（后者是 URL/OSC8 检测专用，
//!    传错会被 `_vte_regex_has_purpose` 断言拦下）；
//! 2. 标志位**必须含 `PCRE2_MULTILINE`**，否则 VTE 只警告不生效。

/// PCRE2 的「忽略大小写」
pub const PCRE2_CASELESS: u32 = 0x0000_0008;

/// PCRE2 的「多行」——VTE 要求搜索正则必须带这个
pub const PCRE2_MULTILINE: u32 = 0x0000_0400;

/// 把字面量转义成 PCRE2 模式（用户输入 `a.b` 应该只匹配 `a.b` 而不是 `axb`）
pub fn literal_pattern(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for ch in text.chars() {
        if matches!(
            ch,
            '\\' | '.' | '*' | '+' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '|' | '^' | '$'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// 给 `Terminal::search_set_regex` 用的标志位
pub fn flags(match_case: bool) -> u32 {
    if match_case {
        PCRE2_MULTILINE
    } else {
        PCRE2_MULTILINE | PCRE2_CASELESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_is_untouched() {
        assert_eq!(literal_pattern("hello"), "hello");
        assert_eq!(literal_pattern("中文测试"), "中文测试");
        assert_eq!(literal_pattern(""), "");
    }

    #[test]
    fn metacharacters_are_escaped() {
        assert_eq!(literal_pattern("a.b"), r"a\.b");
        assert_eq!(literal_pattern("a*b+c?d"), r"a\*b\+c\?d");
        assert_eq!(literal_pattern("(x)[y]{z}"), r"\(x\)\[y\]\{z\}");
        assert_eq!(literal_pattern("a|b"), r"a\|b");
        assert_eq!(literal_pattern("^start$"), r"\^start\$");
        assert_eq!(literal_pattern(r"back\slash"), r"back\\slash");
    }

    #[test]
    fn flags_always_include_multiline() {
        assert_eq!(flags(true) & PCRE2_MULTILINE, PCRE2_MULTILINE);
        assert_eq!(flags(false) & PCRE2_MULTILINE, PCRE2_MULTILINE);
        // 区分大小写时不带 CASELESS
        assert_eq!(flags(true) & PCRE2_CASELESS, 0);
        assert_eq!(flags(false) & PCRE2_CASELESS, PCRE2_CASELESS);
    }

    #[test]
    fn escaped_pattern_matches_literally() {
        // 用最朴素的方式验证转义语义：'.' 不再是通配
        let pattern = literal_pattern("a.b");
        assert_eq!(pattern, r"a\.b");
        assert!(!pattern.starts_with("a.b"));
    }
}
