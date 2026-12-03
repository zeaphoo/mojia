//! 账户信息：解析 `gdbus` 对 accountsservice 的调用结果。
//!
//! 只解析、不调用：真正的 `gdbus` 调用在设置面板里（那里才有 `std::process`），
//! 这样解析可以纯函数测试，也方便以后换 D-Bus 绑定而不动 UI。
//!
//! **只用 `Properties.Get` 单取一个属性**：`GetAll` 返回的是嵌套的 GVariant 文本
//! （`{'InputSources': <[{'xkb': 'us'}...]>}`），用正则啃它迟早出错；
//! 单取的输出永远是 `(<值>,)` 这一种形状。

/// `(<'ubuntu'>,)` → `Some("ubuntu")`；`(<''>,)` → `None`（空字符串当成没设）。
pub fn parse_gdbus_string(raw: &str) -> Option<String> {
    let inner = parse_single(raw)?;
    let inner = inner.trim();
    let unquoted = inner.strip_prefix('\'')?.strip_suffix('\'')?;
    let unquoted = unescape(unquoted);
    (!unquoted.is_empty()).then_some(unquoted)
}

/// `(<uint64 415>,)` / `(<int64 1796288401>,)` / `(<1>,)` → `Some(415)`。
pub fn parse_gdbus_int(raw: &str) -> Option<i64> {
    let inner = parse_single(raw)?;
    // 去掉类型名：`uint64 415` → `415`
    let digits = inner.split_whitespace().last()?;
    digits.parse::<i64>().ok()
}

/// 取出 `(<值>,)` 里唯一的值。不是这个形状就返回 `None`。
///
/// `Properties.Get` 返回的是 variant，所以值外面还套一层 `<>`。
fn parse_single(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    let inner = trimmed.strip_prefix('(')?.strip_suffix(",)")?;
    let inner = inner.trim();
    let inner = inner.strip_prefix('<')?.strip_suffix('>')?;
    Some(inner.trim())
}

/// GVariant 里的 `\'` `\\` 转义。
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some(next) => out.push(next),
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// accountsservice 的 `AccountType`：0 = 标准用户，1 = 管理员，2 = 管理员（非交互）。
pub fn account_type_zh(kind: i64) -> &'static str {
    match kind {
        1 | 2 => "管理员",
        _ => "标准用户",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_strings() {
        assert_eq!(parse_gdbus_string("(<'ubuntu'>,)").as_deref(), Some("ubuntu"));
        assert_eq!(parse_gdbus_string("(<'张三'>,)\n").as_deref(), Some("张三"));
        assert_eq!(parse_gdbus_string("(<'',)"), None, "空字符串当没设");
    }

    #[test]
    fn parses_ints_with_type_prefix() {
        assert_eq!(parse_gdbus_int("(<uint64 415>,)"), Some(415));
        assert_eq!(parse_gdbus_int("(<int64 1796288401>,)"), Some(1_796_288_401));
        assert_eq!(parse_gdbus_int("(<1>,)"), Some(1));
    }

    #[test]
    fn rejects_other_shapes() {
        // GetAll 的嵌套输出不能被当成单值
        assert_eq!(parse_gdbus_int("({'Uid': <uint64 1000>},)"), None);
        assert_eq!(parse_gdbus_string("[('a',)]"), None);
        assert_eq!(parse_gdbus_string(""), None);
    }

    #[test]
    fn unescapes_quotes() {
        assert_eq!(
            parse_gdbus_string(r"(<'it\'s'>,)").as_deref(),
            Some("it's")
        );
    }

    #[test]
    fn account_type_names() {
        assert_eq!(account_type_zh(1), "管理员");
        assert_eq!(account_type_zh(0), "标准用户");
        assert_eq!(account_type_zh(2), "管理员");
    }
}
