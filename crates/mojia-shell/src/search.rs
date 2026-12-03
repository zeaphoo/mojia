//! 概览搜索的**范围与匹配方式**：真源是 `org.mojia.shell` 的 `search-*` 键。
//!
//! 设置中心（`设置 › 搜索`）写这几个键，Shell 每次打开概览时重新读一遍
//! （概览本身是"低频、拿起来就用"，不用挂 `changed` 信号）。
//!
//! 设置项的索引来自 `mojia_settings_core::search`——和设置中心自己搜索用的是
//! 同一份目录，所以"概览里能搜到的设置"和"设置中心里能搜到的"永远一致。
//!
//! 两条明确的边界：
//! * 搜索是**本地、无状态的**：没有历史、不落盘、不发网络请求；
//! * 概览只负责"找到并打开"，不复制设置 UI：命中设置项就 `mojia-settings --pane=X`。

use std::io;
use std::process::Command;

use gtk::gio;
use gtk::prelude::*;
use mojia_settings_core::search as core_search;
use tracing::{debug, warn};

pub const SCHEMA: &str = "org.mojia.shell";

/// GNOME 的搜索框习惯：默认"包含子串"就够用；子序列（`st` → `Settings`）
/// 是给记不住完整单词的人准备的，代价是更容易误命中。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchMode {
    Contains,
    Subsequence,
}

impl MatchMode {
    fn parse(raw: &str) -> Self {
        match raw {
            "subsequence" => Self::Subsequence,
            _ => Self::Contains,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchSettings {
    pub apps: bool,
    pub settings: bool,
    pub mode: MatchMode,
    pub limit: usize,
}

impl Default for SearchSettings {
    fn default() -> Self {
        Self { apps: true, settings: true, mode: MatchMode::Contains, limit: 12 }
    }
}

impl SearchSettings {
    pub fn load() -> Self {
        let Some(settings) = open() else { return Self::default() };
        let has = |key: &str| {
            settings.settings_schema().map(|schema| schema.has_key(key)).unwrap_or(false)
        };
        let default = Self::default();

        let apps = if has("search-apps") { settings.boolean("search-apps") } else { default.apps };
        let settings_on =
            if has("search-settings") { settings.boolean("search-settings") } else { default.settings };
        let mode = if has("search-mode") {
            MatchMode::parse(&settings.string("search-mode"))
        } else {
            default.mode
        };
        let limit = if has("search-limit") {
            settings.int("search-limit").clamp(3, 30) as usize
        } else {
            default.limit
        };

        debug!(apps, settings_on, ?mode, limit, "概览搜索范围");
        Self { apps, settings: settings_on, mode, limit }
    }
}

fn open() -> Option<gio::Settings> {
    // 直接 `Settings::new` 在 schema 缺失时 abort 进程（docs/22 §5.1）
    let schema = gio::SettingsSchemaSource::default()?.lookup(SCHEMA, true)?;
    Some(gio::Settings::new_full(&schema, None::<&gio::SettingsBackend>, None))
}

/// 匹配一个候选字符串。
///
/// `needle` 由调用方保证已 `to_lowercase`；`haystack` 在这里转，方便调用处直接给原文。
pub fn matches(haystack: &str, needle: &str, mode: MatchMode) -> bool {
    if needle.is_empty() {
        return true;
    }
    let haystack = haystack.to_lowercase();
    match mode {
        MatchMode::Contains => haystack.contains(needle),
        MatchMode::Subsequence => is_subsequence(&haystack, needle),
    }
}

/// `needle` 的字符是否按顺序出现在 `haystack` 里（不要求连续）。
fn is_subsequence(haystack: &str, needle: &str) -> bool {
    let mut wanted = needle.chars();
    let mut current = wanted.next();
    for ch in haystack.chars() {
        match current {
            None => return true,
            Some(expect) if ch == expect => current = wanted.next(),
            Some(_) => {}
        }
    }
    current.is_none()
}

/// 概览里能搜到的设置项（已按 `limit` 截断）。
pub fn settings_hits(query: &str, limit: usize) -> Vec<core_search::Hit> {
    if query.trim().is_empty() {
        return Vec::new();
    }
    let mut hits = core_search::search(query);
    // 整页命中（"关于"）也要能进概览：它没有 key，点击时只传 pane
    hits.truncate(limit);
    hits
}

/// 打开设置中心的某一页（有具体键就顺便高亮）。
pub fn open_pane(pane: &str, key: Option<&str>) -> io::Result<()> {
    let mut args = vec![format!("--pane={pane}")];
    if let Some(key) = key {
        args.push(format!("--highlight={key}"));
    }
    debug!(pane, key = key.unwrap_or("-"), "从概览打开设置");

    // 先用 PATH 里的；开发时（`cargo run`）会退到同目录的兄弟二进制
    match Command::new("mojia-settings").args(&args).spawn() {
        Ok(_) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => sibling_settings(&args),
        Err(err) => {
            warn!(%err, "启动 mojia-settings 失败");
            Err(err)
        }
    }
}

fn sibling_settings(args: &[String]) -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let sibling = exe.with_file_name("mojia-settings");
    Command::new(sibling).args(args).spawn().map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contains_is_plain_substring() {
        assert!(matches("蓝牙", "蓝牙", MatchMode::Contains));
        assert!(matches("Bluetooth", "blue", MatchMode::Contains));
        assert!(!matches("Bluetooth", "bluez", MatchMode::Contains));
    }

    #[test]
    fn subsequence_matches_in_order_only() {
        assert!(matches("Bluetooth", "blth", MatchMode::Subsequence));
        assert!(matches("设置", "设置", MatchMode::Subsequence));
        assert!(!matches("Bluetooth", "htb", MatchMode::Subsequence));
    }

    #[test]
    fn empty_needle_matches_everything() {
        assert!(matches("任何", "", MatchMode::Contains));
        assert!(matches("", "", MatchMode::Subsequence));
    }

    #[test]
    fn mode_falls_back_to_contains() {
        assert_eq!(MatchMode::parse("subsequence"), MatchMode::Subsequence);
        assert_eq!(MatchMode::parse("fuzzy"), MatchMode::Contains);
        assert_eq!(MatchMode::parse(""), MatchMode::Contains);
    }

    #[test]
    fn settings_hits_find_real_keys_and_respect_limit() {
        let hits = settings_hits("蓝牙", 3);
        assert!(!hits.is_empty(), "蓝牙应该能在设置目录里搜到");
        assert!(hits.len() <= 3);
        assert!(settings_hits("   ", 3).is_empty());
    }

    #[test]
    fn settings_hits_have_usable_targets() {
        for hit in settings_hits("音量", 5) {
            assert!(!hit.pane.id.is_empty());
            if let Some(key) = hit.key_id() {
                assert!(mojia_settings_core::catalog::find(key).is_some());
            }
        }
    }
}
