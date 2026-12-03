//! 会话级环境：语言/时区/光标大小 → `LANG` / `TZ` / `XCURSOR_SIZE`。
//!
//! 为什么由会话启动器来做：这些东西必须在**进程环境**里，而不是某个应用的配置里。
//! 设置中心只写 dconf，这里在启动时读一次、导出给合成器和之后从 D-Bus 激活的应用。
//! * `LANG` / `TZ` 在 `org.mojia.session`（自己的键，见 docs/22 §24）；
//! * `XCURSOR_SIZE` 在 `org.gnome.desktop.interface`（和 GNOME 同键，顺手也修好了
//!   合成器自绘光标的尺寸——它只认环境变量）。
//!
//! 读 dconf 用 `gsettings` 子进程而不是链接 glib：这个 crate 目前零 glib 依赖
//! （docs/22 §5.1 的"CLI 封装"原则，同样的理由：`gio::Settings` 不是 `Sync`，
//! 而且 schema 缺失时 `Settings::new` 会 abort 进程）。

use std::process::Command;

pub const SCHEMA: &str = "org.mojia.session";

/// 光标大小等桌面级键（复用 GNOME 的）。
pub const SCHEMA_INTERFACE: &str = "org.gnome.desktop.interface";

/// 读出来的环境变量（值是原始 ID，不是 UI 上的显示文字）。
pub fn load() -> Vec<(&'static str, String)> {
    let mut vars = Vec::new();
    if let Some(language) = read("language") {
        vars.push(("LANG", language));
    }
    if let Some(timezone) = read("timezone") {
        vars.push(("TZ", timezone));
    }
    // 光标大小：GTK 自己会读 dconf，但合成器自绘光标只认 XCURSOR_SIZE
    if let Some(size) = read_from(SCHEMA_INTERFACE, "cursor-size") {
        vars.push(("XCURSOR_SIZE", size));
    }
    vars
}

fn read(key: &str) -> Option<String> {
    read_from(SCHEMA, key)
}

fn read_from(schema: &str, key: &str) -> Option<String> {
    let output = Command::new("gsettings").args(["get", schema, key]).output().ok()?;
    if !output.status.success() {
        return None;
    }
    parse_gvariant_string(&String::from_utf8_lossy(&output.stdout))
}

/// `gsettings get` 的输出 → 能进环境变量的值。
///
/// * `s` 型是带单引号的 `'en_US.UTF-8'`；
/// * `i` 型是裸数字 `24`。
///
/// `'auto'`、空串、以及任何不认识的形状都返回 `None`：语义是"别设这个变量"。
pub fn parse_gvariant_string(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if let Some(inner) = trimmed.strip_prefix('\'').and_then(|rest| rest.strip_suffix('\'')) {
        if inner.is_empty() || inner == "auto" {
            return None;
        }
        return Some(inner.to_string());
    }
    // 数字（`cursor-size`）：只接受正整数，负数/0 不设
    if trimmed.chars().all(|ch| ch.is_ascii_digit()) && !trimmed.is_empty() {
        return (trimmed != "0").then(|| trimmed.to_string());
    }
    None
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
    fn numbers_are_passed_through() {
        assert_eq!(parse_gvariant_string("24\n").as_deref(), Some("24"));
        assert_eq!(parse_gvariant_string("0"), None, "0 不设");
        assert_eq!(parse_gvariant_string("-1"), None);
    }

    #[test]
    fn junk_is_rejected() {
        assert_eq!(parse_gvariant_string(""), None);
        assert_eq!(parse_gvariant_string("en_US.UTF-8"), None);
        assert_eq!(parse_gvariant_string("'unterminated"), None);
    }
}
