//! 区域：系统 locale / 时区的**读取**与"区域 ID → 中文标签"的翻译。
//!
//! 只做解析，不做写入：语言/时区由 `mojia-session` 在下次登录时写进子进程环境
//! （`LANG` / `TZ`），系统级改动仍然交给 `localectl` / `timedatectl`。
//! 这么分层的好处是"解析"可以纯函数测试，碰系统的那一步永远只有一个地方。
//!
//! 为什么不用 `setlocale(3)`：我们改的是**会话环境**，不是本进程的 locale；
//! 用户下次登录才会看到效果，UI 上已经标了"下次登录生效"。

/// `localectl status` 里我们关心的几个值。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocaleStatus {
    /// `System Locale: LANG=en_US.UTF-8` 里的 `en_US.UTF-8`
    pub locale: Option<String>,
    /// `X11 Layout: us`
    pub x11_layout: Option<String>,
    /// `VC Keymap: us`
    pub vc_keymap: Option<String>,
}

/// 解析 `localectl status`。字段顺序在不同 systemd 版本里不一样，所以按前缀找。
pub fn parse_localectl_status(text: &str) -> LocaleStatus {
    let mut status = LocaleStatus::default();
    for line in text.lines() {
        let Some((label, value)) = line.split_once(':') else { continue };
        let value = value.trim();
        if value.is_empty() || value == "(unset)" {
            continue;
        }
        match label.trim() {
            "System Locale" => {
                // `LANG=en_US.UTF-8`（也可能有多条 `LANG=.. LANGUAGE=..`）
                status.locale = value
                    .split_whitespace()
                    .find_map(|pair| pair.strip_prefix("LANG="))
                    .map(str::to_string);
            }
            "X11 Layout" => status.x11_layout = Some(value.to_string()),
            "VC Keymap" => status.vc_keymap = Some(value.to_string()),
            _ => {}
        }
    }
    status
}

/// 解析 `timedatectl show -p Timezone` 的 `Timezone=Asia/Shanghai`。
pub fn parse_timezone_show(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        (key.trim() == "Timezone" && !value.trim().is_empty()).then(|| value.trim().to_string())
    })
}

/// 解析 `timedatectl` 人类可读输出里的 `Time zone: Asia/Shanghai (CST, +0800)`。
pub fn parse_timezone_human(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let (label, value) = line.split_once(':')?;
        if label.trim() != "Time zone" {
            return None;
        }
        let value = value.trim();
        let id = value.split_whitespace().next()?;
        (!id.is_empty()).then(|| id.to_string())
    })
}

/// `localectl list-locales` 的行（去空、排序交给调用方）。
pub fn parse_locale_list(text: &str) -> Vec<String> {
    let mut out: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_string)
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// 语言代码 → 中文名。只列我们真的可能用到的，其余原样显示 ID。
pub fn language_name(code: &str) -> &'static str {
    let base = code.split(['.', '@']).next().unwrap_or(code);
    match base {
        "zh_CN" | "zh_Hans" => "中文（中国）",
        "zh_TW" | "zh_HK" | "zh_Hant" => "中文（繁体）",
        "en_US" => "英语（美国）",
        "en_GB" => "英语（英国）",
        "en_AU" => "英语（澳大利亚）",
        "ja_JP" => "日语",
        "ko_KR" => "韩语",
        "de_DE" => "德语",
        "fr_FR" => "法语",
        "es_ES" => "西班牙语",
        "ru_RU" => "俄语",
        "C" => "系统默认（C）",
        _ => "",
    }
}

/// 下拉里显示的文字：能翻译就"中文（中国）— zh_CN.UTF-8"，否则只显示 ID。
pub fn locale_label(id: &str) -> String {
    let name = language_name(id);
    if name.is_empty() {
        id.to_string()
    } else {
        format!("{name} — {id}")
    }
}

/// 时区下拉的显示：`Asia/Shanghai` → `Asia/Shanghai`（值本身就是唯一标识，
/// 加括号里的 UTC 偏移需要读 tzdata，代价和收益不成比例）。
pub fn timezone_label(id: &str) -> &str {
    id
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCALECTL: &str = "\
System Locale: LANG=en_US.UTF-8
    VC Keymap: (unset)
   X11 Layout: us
    X11 Model: pc105
";

    const LOCALECTL_EMPTY: &str = "\
System Locale: LANG=C.UTF-8
    VC Keymap: (unset)
   X11 Layout: (unset)
";

    #[test]
    fn parse_localectl_reads_locale_and_layout() {
        let status = parse_localectl_status(LOCALECTL);
        assert_eq!(status.locale.as_deref(), Some("en_US.UTF-8"));
        assert_eq!(status.x11_layout.as_deref(), Some("us"));
        assert_eq!(status.vc_keymap, None, "(unset) 要当成没有");
    }

    #[test]
    fn parse_localectl_tolerates_extra_language_list() {
        let text = "System Locale: LANG=zh_CN.UTF-8 LANGUAGE=zh_CN:en\n";
        assert_eq!(parse_localectl_status(text).locale.as_deref(), Some("zh_CN.UTF-8"));
    }

    #[test]
    fn parse_localectl_handles_missing_locale() {
        let status = parse_localectl_status(LOCALECTL_EMPTY);
        assert_eq!(status.locale.as_deref(), Some("C.UTF-8"));
        assert_eq!(status.x11_layout, None);
    }

    #[test]
    fn parse_timedatectl_show() {
        assert_eq!(parse_timezone_show("Timezone=Asia/Shanghai\n").as_deref(), Some("Asia/Shanghai"));
        assert_eq!(parse_timezone_show(""), None);
    }

    #[test]
    fn parse_timedatectl_human_drops_offset() {
        let text = "      Local time: 三 2026-12-03 22:11:23 CST\n    Time zone: Asia/Shanghai (CST, +0800)\n";
        assert_eq!(parse_timezone_human(text).as_deref(), Some("Asia/Shanghai"));
    }

    #[test]
    fn parse_locale_list_sorts_dedups_and_skips_noise() {
        let text = "zh_CN.UTF-8\nC.UTF-8\n\nen_US.UTF-8\nzh_CN.UTF-8\n";
        assert_eq!(parse_locale_list(text), vec!["C.UTF-8", "en_US.UTF-8", "zh_CN.UTF-8"]);
    }

    #[test]
    fn labels_prefer_translation_and_fall_back_to_id() {
        assert_eq!(locale_label("zh_CN.UTF-8"), "中文（中国） — zh_CN.UTF-8");
        assert_eq!(locale_label("da_DK.UTF-8"), "da_DK.UTF-8");
        assert_eq!(language_name("en_GB.UTF-8"), "英语（英国）");
    }
}
