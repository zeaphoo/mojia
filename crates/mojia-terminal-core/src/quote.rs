//! 往终端里「粘贴」路径时的 shell 转义。
//!
//! 拖文件到终端等于把路径敲进去：必须转义，否则带空格/引号的文件名会被拆成多个参数，
//! 甚至能注入命令。这里只做 POSIX shell 的单引号转义（和 `g_shell_quote` 一个思路）。

/// 不需要引号的字符（保守集合：字母数字 + 常见路径字符）
fn is_safe(ch: char) -> bool {
    ch.is_ascii_alphanumeric()
        || matches!(
            ch,
            '.' | '_' | '-' | '/' | '+' | '=' | ':' | ',' | '@' | '%'
        )
}

/// 把单个参数转成 shell 安全的字面量
pub fn shell_quote(text: &str) -> String {
    if text.is_empty() {
        return "''".to_string();
    }
    if text.chars().all(is_safe) {
        return text.to_string();
    }
    // 单引号里一切原样，唯一的麻烦是单引号本身：'\''
    let mut out = String::with_capacity(text.len() + 2);
    out.push('\'');
    for ch in text.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

/// 一串路径 → 用空格分隔的、可以直接喂给终端的字符串（末尾带一个空格）
pub fn quote_paths<'a>(paths: impl IntoIterator<Item = &'a str>) -> String {
    let mut out = String::new();
    for path in paths {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&shell_quote(path));
    }
    if !out.is_empty() {
        out.push(' ');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_strings_stay_bare() {
        assert_eq!(shell_quote("/tmp/foo.txt"), "/tmp/foo.txt");
        assert_eq!(shell_quote("file-1_2.log"), "file-1_2.log");
        assert_eq!(shell_quote("a+b=c,d@e%f:g"), "a+b=c,d@e%f:g");
    }

    #[test]
    fn spaces_are_quoted() {
        assert_eq!(shell_quote("/tmp/my file.txt"), "'/tmp/my file.txt'");
        assert_eq!(shell_quote("a b"), "'a b'");
    }

    #[test]
    fn single_quotes_are_escaped() {
        // 关键用例：名字里带单引号也不能破壳
        assert_eq!(shell_quote("it's"), r#"'it'\''s'"#);
        assert_eq!(shell_quote("'"), r#"''\'''"#);
    }

    #[test]
    fn shell_metacharacters_are_quoted() {
        for text in [
            "$(rm -rf /)",
            "`id`",
            "a;b",
            "a|b",
            "a&b",
            "*",
            "?",
            "~",
            "$HOME",
            "a\nb",
        ] {
            let quoted = shell_quote(text);
            assert!(quoted.starts_with('\''), "{text} → {quoted}");
            assert!(quoted.ends_with('\''), "{text} → {quoted}");
        }
    }

    #[test]
    fn empty_is_quoted() {
        assert_eq!(shell_quote(""), "''");
    }

    #[test]
    fn cjk_paths_are_quoted() {
        assert_eq!(shell_quote("/tmp/中文 文件.txt"), "'/tmp/中文 文件.txt'");
    }

    #[test]
    fn multiple_paths_are_space_separated_with_trailing_space() {
        assert_eq!(quote_paths(["/tmp/a", "/tmp/b c"]), "/tmp/a '/tmp/b c' ");
        assert_eq!(quote_paths(std::iter::empty()), "");
        assert_eq!(quote_paths(["/tmp/a"]), "/tmp/a ");
    }
}
