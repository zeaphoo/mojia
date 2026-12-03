//! 会话级区域设置：`org.mojia.session` 的 `language` / `timezone` → `LANG` / `TZ`。
//!
//! 为什么由会话启动器来做：语言和时区必须在**进程环境**里，而不是某个应用的配置里。
//! 设置中心只写 dconf，这里在启动时读一次、导出给合成器和之后从 D-Bus 激活的应用。
//!
//! 读 dconf 用 `gsettings` 子进程而不是链接 glib：这个 crate 目前零 glib 依赖
//! （docs/22 §5.1 的"CLI 封装"原则，同样的理由：`gio::Settings` 不是 `Sync`，
//! 而且 schema 缺失时 `Settings::new` 会 abort 进程）。

use std::process::Command;

pub const SCHEMA: &str = "org.mojia.session";

/// 读出来的环境变量（值是原始 ID，不是 UI 上的显示文字）。
pub fn load() -> Vec<(&'static str, String)> {
    let mut vars = Vec::new();
    if let Some(language) = read("language") {
        vars.push(("LANG", language));
    }
    if let Some(timezone) = read("timezone") {
        vars.push(("TZ", timezone));
    }
    vars
}

fn read(key: &str) -> Option<String> {
    let output = Command::new("gsettings").args(["get", SCHEMA, key]).output().ok()?;
    if !output.status.success() {
        return None;
    }
    parse_gvariant_string(&String::from_utf8_lossy(&output.stdout))
}

/// `gsettings get <schema> <s 型键>` 输出 `'en_US.UTF-8'`（带单引号）。
///
/// `'auto'`、空串、以及任何不是字符串字面量的输出都返回 `None`：
/// "auto" 的语义是"别设这个变量，跟着系统走"。
pub fn parse_gvariant_string(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let inner = trimmed.strip_prefix('\'')?.strip_suffix('\'')?;
    if inner.is_empty() || inner == "auto" {
        return None;
    }
    Some(inner.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_string_is_unwrapped() {
        assert_eq!(parse_gvariant_string("'zh_CN.UTF-8'\n").as_deref(), Some("zh_CN.UTF-8"));
        assert_eq!(parse_gvariant_string("'Asia/Shanghai'").as_deref(), Some("Asia/Shanghai"));
    }

    #[test]
    fn auto_means_do_not_override() {
        assert_eq!(parse_gvariant_string("'auto'"), None);
        assert_eq!(parse_gvariant_string("''"), None);
    }

    #[test]
    fn junk_is_rejected() {
        assert_eq!(parse_gvariant_string(""), None);
        assert_eq!(parse_gvariant_string("en_US.UTF-8"), None);
        assert_eq!(parse_gvariant_string("'unterminated"), None);
    }
}
