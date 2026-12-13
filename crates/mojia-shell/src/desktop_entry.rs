//! `.desktop` 应用条目：查找 + 解析 + 启动。
//!
//! gtk-rs 的 `gio` crate 不包含 `GDesktopAppInfo`（那是 gio-unix），而我们在
//! Dock / 启动器 / 后面的 Overview 里都要用，所以自己实现一份最小可用的：
//! 只解析 `[Desktop Entry]` 组里我们关心的键，跳过 `Hidden`/`NoDisplay`。

use std::{collections::HashMap, path::PathBuf, process::Command};

use tracing::{debug, warn};

/// 一个桌面应用条目（我们只关心这几项）
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DesktopEntry {
    /// 文件名，例如 `org.gnome.Calculator.desktop`
    pub id: String,
    pub name: String,
    pub icon: Option<String>,
    pub exec: Option<String>,
    /// 与 Wayland `app_id` 对齐用的类名；没有就退化成 id 去掉后缀
    pub wm_class: Option<String>,
}

impl DesktopEntry {
    /// 用于和窗口 `app_id` 匹配的键
    pub fn match_key(&self) -> String {
        self.wm_class
            .clone()
            .unwrap_or_else(|| self.id.trim_end_matches(".desktop").to_string())
    }

    /// 启动应用。
    ///
    /// 先把 `%f`/`%U` 之类的占位符去掉——我们现在不传文件参数。
    pub fn launch(&self) -> std::io::Result<()> {
        let Some(exec) = self.exec.as_ref() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "此条目没有 Exec",
            ));
        };

        let command = strip_field_codes(exec);
        debug!(command, id = %self.id, "启动应用");
        let mut child = Command::new("sh").arg("-c").arg(&command).spawn()?;
        // 应用一启动就死掉（最常见：没有会话总线，GTK 报
        // `Cannot autolaunch D-Bus without X11 $DISPLAY` 然后退出）时，
        // 以前屏幕上只是"点了没反应"，日志里一个字都没有。
        let id = self.id.clone();
        std::thread::spawn(move || match child.wait() {
            Ok(status) if !status.success() => {
                warn!(%id, %status, command, "应用启动后立刻退出（有会话总线吗？）")
            }
            Ok(_) => debug!(%id, command, "应用已退出"),
            Err(err) => warn!(%id, %err, "等待应用退出失败"),
        });
        Ok(())
    }
}

/// 去掉 Exec 里的 `%f` `%U` 等字段码，以及转义
pub fn strip_field_codes(exec: &str) -> String {
    let mut out = String::with_capacity(exec.len());
    let mut chars = exec.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '%' {
            // 跳过 %x（单个字符）；%% 表示字面量 %
            match chars.next() {
                Some('%') => out.push('%'),
                Some(_) => {}
                None => {}
            }
        } else if ch == '"' {
            // 简单的引号剥离：Exec 里的 "..." 是为了参数分组，这里直接去掉
            continue;
        } else {
            out.push(ch);
        }
    }
    out.trim().to_string()
}

/// 解析 `.desktop` 内容（只看第一个 `[Desktop Entry]` 组）。
///
/// 本地化字段用**当前会话的 locale**（`LC_ALL` → `LC_MESSAGES` → `LANG`）。
/// 需要固定 locale 的调用方（测试）用 [`parse_desktop_entry_for_locale`]。
pub fn parse_desktop_entry(id: &str, content: &str) -> Option<DesktopEntry> {
    parse_desktop_entry_for_locale(id, content, system_locale().as_deref())
}

/// 当前会话的 locale 字符串（原样，例如 `zh_CN.UTF-8`）。
///
/// 顺序按 POSIX：`LC_ALL` 优先（它一旦非空就完全覆盖其它两项），然后 `LC_MESSAGES`，最后 `LANG`。
pub fn system_locale() -> Option<String> {
    for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(value) = std::env::var(var) {
            if !value.trim().is_empty() {
                return Some(value);
            }
        }
    }
    None
}

/// 从 locale 字符串推出 `.desktop` 本地化键的**查找顺序**（从具体到宽松）。
///
/// `zh_CN.UTF-8` → `["zh_CN", "zh"]`；`sr_RS@latin` → `["sr_RS@latin", "sr_RS", "sr@latin", "sr"]`。
/// `C` / `POSIX` / 空表示「不要本地化」，返回空表。
///
/// 规范（Desktop Entry Spec, “Localized values”）的查找顺序是
/// `lang_COUNTRY@MODIFIER` → `lang_COUNTRY` → `lang@MODIFIER` → `lang`。
/// 注意：locale 是 `zh` 时**不会**去匹配 `Name[zh_CN]`——这是规范行为，不是疏漏。
pub fn locale_keys(locale: &str) -> Vec<String> {
    let locale = locale.trim();
    if locale.is_empty() {
        return Vec::new();
    }
    // 去掉 `.ENCODING`（`.UTF-8` 对键名没有意义）
    let head = locale.split('.').next().unwrap_or(locale);
    let (base, modifier) = match head.split_once('@') {
        Some((base, modifier)) => (base, Some(modifier)),
        None => (head, None),
    };
    let base = base.trim();
    if base.is_empty() || base == "C" || base == "POSIX" {
        return Vec::new();
    }

    let (lang, country) = match base.split_once('_') {
        Some((lang, country)) => (lang, Some(country)),
        None => (base, None),
    };
    // locale 里的大小写不总是规整的（`zh_cn` 也见过），按规范归一化
    let lang = lang.to_ascii_lowercase();
    let country = country.map(|country| country.to_ascii_uppercase());
    let full = match &country {
        Some(country) => format!("{lang}_{country}"),
        None => lang.clone(),
    };

    let mut keys = Vec::new();
    if let Some(modifier) = modifier {
        keys.push(format!("{full}@{modifier}"));
    }
    keys.push(full);
    // 从 `lang_COUNTRY` 退到 `lang` 只在带 country 时才有意义
    if country.is_some() {
        if let Some(modifier) = modifier {
            keys.push(format!("{lang}@{modifier}"));
        }
        keys.push(lang);
    }
    keys
}

/// 先按 locale 找 `Name[zh_CN]`，找不到再退到裸 `Name`。
/// 本地化值是空串时视为“没写”，继续往下退（否则菜单里会出现空白项）。
fn localized_value(
    values: &HashMap<String, String>,
    key: &str,
    locale: Option<&str>,
) -> Option<String> {
    if let Some(locale) = locale {
        for suffix in locale_keys(locale) {
            if let Some(value) = values.get(&format!("{key}[{suffix}]")) {
                if !value.trim().is_empty() {
                    return Some(value.clone());
                }
            }
        }
    }
    values.get(key).cloned()
}

/// 同 [`parse_desktop_entry`]，但用显式传入的 locale（测试用，避免依赖环境变量）。
pub fn parse_desktop_entry_for_locale(
    id: &str,
    content: &str,
    locale: Option<&str>,
) -> Option<DesktopEntry> {
    let mut in_group = false;
    let mut values: HashMap<String, String> = HashMap::new();

    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            // 只认第一个 [Desktop Entry] 组，遇到下一个组就停
            if line == "[Desktop Entry]" && !in_group {
                in_group = true;
                continue;
            }
            if in_group {
                break;
            }
            continue;
        }
        if !in_group {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        values.insert(key.trim().to_string(), value.trim().to_string());
    }

    if !in_group {
        return None;
    }
    // 不该出现在菜单里的就跳过
    if values.get("Hidden").map(|v| v == "true").unwrap_or(false) {
        return None;
    }
    if values.get("NoDisplay").map(|v| v == "true").unwrap_or(false) {
        return None;
    }
    if values.get("Type").map(|v| v != "Application").unwrap_or(false) {
        return None;
    }

    let name = localized_value(&values, "Name", locale)?;
    Some(DesktopEntry {
        id: id.to_string(),
        name,
        icon: values.get("Icon").cloned(),
        exec: values.get("Exec").cloned(),
        wm_class: values.get("StartupWMClass").cloned(),
    })
}

/// `applications/` 目录列表：`$XDG_DATA_HOME` 优先，然后是 `$XDG_DATA_DIRS`
pub fn application_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();

    let data_home = std::env::var("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
            PathBuf::from(home).join(".local/share")
        });
    dirs.push(data_home.join("applications"));

    let data_dirs = std::env::var("XDG_DATA_DIRS")
        .unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    for dir in data_dirs.split(':').filter(|dir| !dir.is_empty()) {
        dirs.push(PathBuf::from(dir).join("applications"));
    }

    dirs
}

/// 按 id（`xxx.desktop`）查找条目
pub fn find(id: &str) -> Option<DesktopEntry> {
    for dir in application_dirs() {
        let path = dir.join(id);
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        match parse_desktop_entry(id, &content) {
            Some(entry) => return Some(entry),
            None => warn!(path = %path.display(), "无法解析 desktop 文件"),
        }
    }
    None
}

/// 全量扫描（启动器/应用网格用；Dock 只需要 `find`）
#[allow(dead_code)] // M3 的启动器/应用网格会用到
pub fn scan_all() -> Vec<DesktopEntry> {
    let mut entries = Vec::new();
    for dir in application_dirs() {
        let Ok(files) = std::fs::read_dir(&dir) else {
            continue;
        };
        for file in files.flatten() {
            let name = file.file_name().to_string_lossy().to_string();
            if !name.ends_with(".desktop") {
                continue;
            }
            // 后面的目录优先级低：已经有的 id 不再覆盖
            if entries.iter().any(|entry: &DesktopEntry| entry.id == name) {
                continue;
            }
            let Ok(content) = std::fs::read_to_string(file.path()) else {
                continue;
            };
            if let Some(entry) = parse_desktop_entry(&name, &content) {
                entries.push(entry);
            }
        }
    }
    entries.sort_by_key(|entry| entry.name.to_lowercase());
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
[Desktop Entry]
Type=Application
Name=Calculator
Name[zh_CN]=计算器
Icon=org.gnome.Calculator
Exec=gnome-calculator %U
StartupWMClass=org.gnome.Calculator
Categories=Utility;

[Desktop Action new-window]
Name=New Window
";

    #[test]
    fn parses_basic_fields() {
        // 用显式 locale（None = 不要本地化），否则结果会跟着机器的 $LANG 变
        let entry =
            parse_desktop_entry_for_locale("org.gnome.Calculator.desktop", SAMPLE, None).unwrap();
        assert_eq!(entry.name, "Calculator", "没有 locale 就取裸 Name");
        assert_eq!(entry.icon.as_deref(), Some("org.gnome.Calculator"));
        assert_eq!(entry.exec.as_deref(), Some("gnome-calculator %U"));
        assert_eq!(entry.match_key(), "org.gnome.Calculator");
    }

    #[test]
    fn localized_name_follows_locale() {
        let zh = parse_desktop_entry_for_locale("c.desktop", SAMPLE, Some("zh_CN.UTF-8"));
        assert_eq!(zh.unwrap().name, "计算器", "Name[zh_CN] 要真的被用上");

        // 去掉 .ENCODING、大小写不规整、带 @modifier 都要能对上
        for locale in ["zh_CN", "zh_cn.UTF-8", "zh_CN@latin"] {
            let entry = parse_desktop_entry_for_locale("c.desktop", SAMPLE, Some(locale));
            assert_eq!(entry.unwrap().name, "计算器", "locale={locale}");
        }

        // 没有对应的本地化键就退回英文
        for locale in ["en_US.UTF-8", "C", "POSIX", "zh"] {
            let entry = parse_desktop_entry_for_locale("c.desktop", SAMPLE, Some(locale));
            assert_eq!(entry.unwrap().name, "Calculator", "locale={locale}");
        }
    }

    #[test]
    fn localized_name_prefers_most_specific_and_ignores_empty() {
        let content = "[Desktop Entry]\nType=Application\nName=Fallback\n\
                       Name[zh]=中文\nName[zh_CN]=简体\nName[zh_TW]=繁體\nExec=x\n";
        let name = |locale|
            parse_desktop_entry_for_locale("x.desktop", content, Some(locale))
                .unwrap()
                .name;
        assert_eq!(name("zh_CN.UTF-8"), "简体");
        assert_eq!(name("zh_TW.UTF-8"), "繁體");
        assert_eq!(name("zh_HK.UTF-8"), "中文", "zh_HK 退到 zh");

        // 空的本地化值不能被当成“有”，否则菜单会出现空白项
        let empties = "[Desktop Entry]\nType=Application\nName=Real\nName[zh_CN]=\nExec=x\n";
        let entry = parse_desktop_entry_for_locale("x.desktop", empties, Some("zh_CN"));
        assert_eq!(entry.unwrap().name, "Real");
    }

    /// 仓库里真正装出去的 `.desktop` 和解析器必须对得上：
    /// 这几条既防“写了 `Name[zh_CN]` 但键名拼错”，也防解析器改坏本地化。
    #[test]
    fn shipped_desktop_files_are_localized() {
        let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/applications");
        for (file, english, chinese) in [
            ("org.mojia.Files.desktop", "Files", "文件"),
            ("org.mojia.Terminal.desktop", "Terminal", "终端"),
            ("org.mojia.Viewer.desktop", "Viewer", "图片查看器"),
            ("org.mojia.Web.desktop", "Web", "浏览器"),
            ("org.mojia.Settings.desktop", "Settings", "设置"),
        ] {
            let path = base.join(file);
            let Ok(content) = std::fs::read_to_string(&path) else {
                continue; // 不在仓库布局里跑（比如单独发这个 crate）就跳过
            };
            let zh = parse_desktop_entry_for_locale(file, &content, Some("zh_CN.UTF-8"))
                .unwrap_or_else(|| panic!("{file} 解析失败"));
            assert_eq!(zh.name, chinese, "{file} 的中文名");
            let en = parse_desktop_entry_for_locale(file, &content, None)
                .unwrap_or_else(|| panic!("{file} 解析失败"));
            assert_eq!(en.name, english, "{file} 的英文名");
        }
    }

    #[test]
    fn locale_keys_order_matches_spec() {
        assert_eq!(locale_keys("zh_CN.UTF-8"), vec!["zh_CN", "zh"]);
        assert_eq!(locale_keys("zh_CN"), vec!["zh_CN", "zh"]);
        assert_eq!(locale_keys("zh"), vec!["zh"]);
        assert_eq!(
            locale_keys("sr_RS@latin"),
            vec!["sr_RS@latin", "sr_RS", "sr@latin", "sr"]
        );
        assert_eq!(locale_keys("sr@latin"), vec!["sr@latin", "sr"]);
        for none in ["", "C", "POSIX", "C.UTF-8"] {
            assert!(locale_keys(none).is_empty(), "locale={none}");
        }
    }

    #[test]
    fn respects_startup_wm_class_and_falls_back() {
        let entry = parse_desktop_entry_for_locale("foo.desktop", SAMPLE, None).unwrap();
        assert_eq!(entry.match_key(), "org.gnome.Calculator", "优先 StartupWMClass");

        let no_class = " [Desktop Entry]\nType=Application\nName=Foo\nExec=foo\n"
            .replace(" [", "[");
        let entry = parse_desktop_entry_for_locale("foo.desktop", &no_class, None).unwrap();
        assert_eq!(entry.match_key(), "foo", "没有就用 id 去掉后缀");
    }

    #[test]
    fn skips_hidden_and_nodisplay() {
        let hidden = "[Desktop Entry]\nType=Application\nName=X\nExec=x\nHidden=true\n";
        assert!(parse_desktop_entry("x.desktop", hidden).is_none());

        let nodisplay = "[Desktop Entry]\nType=Application\nName=X\nExec=x\nNoDisplay=true\n";
        assert!(parse_desktop_entry("x.desktop", nodisplay).is_none());
    }

    #[test]
    fn skips_non_application_types() {
        let link = "[Desktop Entry]\nType=Link\nName=X\nURL=https://x\n";
        assert!(parse_desktop_entry("x.desktop", link).is_none());
    }

    #[test]
    fn strips_field_codes() {
        assert_eq!(strip_field_codes("firefox %u"), "firefox");
        assert_eq!(strip_field_codes("app --file=%f %F"), "app --file=");
        assert_eq!(strip_field_codes("echo 100%%"), "echo 100%");
        assert_eq!(
            strip_field_codes("/usr/bin/app \"%U\" --flag"),
            "/usr/bin/app  --flag"
        );
    }

    #[test]
    fn missing_name_is_rejected() {
        let broken = "[Desktop Entry]\nType=Application\nExec=x\n";
        assert!(parse_desktop_entry("x.desktop", broken).is_none());
    }
}
