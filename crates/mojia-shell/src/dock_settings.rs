//! Dock 的持久化配置：`org.mojia.dock`（dconf / gsettings）。
//!
//! 上一版是 `~/.config/mojia/dock.conf`（手写文件 + 重启 Shell 才生效）。
//! 现在换成 dconf 的理由只有一条但很硬：**设置中心要能改，改完要立刻生效**——
//! dconf 自带跨进程变更通知，文件方案得自己写 inotify。
//! 迁移时不做兼容读（docs/22 §4.5）。
//!
//! 这里刻意把状态放在内存里（`State`）+ 有 schema 时同步到 dconf：
//! 没有 `gsettings-desktop-schemas`/`org.mojia.dock` 的开发环境也能跑（只是不持久化）。

use std::cell::RefCell;

use gtk::gio;
use gtk::prelude::*;
use tracing::{debug, warn};

pub const SCHEMA: &str = "org.mojia.dock";

/// 三个合法策略。和 schema 里的 `<choices>` 必须一致。
pub const AUTOHIDE_MODES: [&str; 3] = ["never", "intelligent", "always"];

#[derive(Debug, Clone, PartialEq, Eq)]
struct State {
    pinned: Vec<String>,
    autohide: String,
    enabled: bool,
}

impl Default for State {
    fn default() -> Self {
        Self { pinned: Vec::new(), autohide: "intelligent".to_string(), enabled: true }
    }
}

pub struct DockSettings {
    /// schema 不存在时是 `None`：读写退化成"只在本进程内生效"
    settings: Option<gio::Settings>,
    state: RefCell<State>,
}

impl DockSettings {
    pub fn load() -> Self {
        let settings = open();
        let state = settings.as_ref().map(read_state).unwrap_or_default();
        debug!(?state, persistent = settings.is_some(), "Dock 配置");
        Self { settings, state: RefCell::new(state) }
    }

    pub fn pinned(&self) -> Vec<String> {
        self.state.borrow().pinned.clone()
    }

    pub fn set_pinned(&self, pinned: &[String]) {
        let pinned = parse_pinned(pinned);
        self.state.borrow_mut().pinned = pinned.clone();
        if let Some(settings) = &self.settings {
            if let Err(err) = settings.set_strv("pinned", pinned.clone()) {
                warn!(%err, "写入 org.mojia.dock.pinned 失败（本次改动只在内存里生效）");
            }
        }
    }

    pub fn autohide(&self) -> String {
        self.state.borrow().autohide.clone()
    }

    pub fn enabled(&self) -> bool {
        self.state.borrow().enabled
    }

    /// 订阅 dconf 变更（设置中心/`gsettings` 改的也算）。回调参数是键名。
    pub fn watch(&self, f: impl Fn(&str) + 'static) {
        let Some(settings) = &self.settings else { return };
        settings.connect_changed(None::<&str>, move |_, key| f(key));
    }

    /// 外部改动之后把内存状态重新读一遍（Dock 调用）。
    pub fn reload(&self) {
        let Some(settings) = &self.settings else { return };
        *self.state.borrow_mut() = read_state(settings);
    }
}

fn open() -> Option<gio::Settings> {
    // 直接 `Settings::new` 在 schema 缺失时 abort 进程
    let schema = gio::SettingsSchemaSource::default()?.lookup(SCHEMA, true)?;
    Some(gio::Settings::new_full(&schema, None::<&gio::SettingsBackend>, None))
}

fn read_state(settings: &gio::Settings) -> State {
    let default = State::default();
    let has = |key: &str| settings.settings_schema().map(|schema| schema.has_key(key)).unwrap_or(false);

    let pinned = if has("pinned") {
        let raw: Vec<String> = settings.value("pinned").get().unwrap_or_default();
        parse_pinned(&raw)
    } else {
        default.pinned
    };
    let autohide = if has("autohide") {
        normalize_autohide(&settings.string("autohide")).to_string()
    } else {
        default.autohide
    };
    let enabled = if has("enabled") { settings.boolean("enabled") } else { default.enabled };

    State { pinned, autohide, enabled }
}

/// 只接受三个合法值；别的（手写 dconf / 旧文件）退回 `intelligent`。
pub fn normalize_autohide(raw: &str) -> &'static str {
    AUTOHIDE_MODES.iter().copied().find(|mode| *mode == raw).unwrap_or("intelligent")
}

/// 去空白、丢空项、去重（保持顺序）。
pub fn parse_pinned(raw: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for id in raw {
        let id = id.trim();
        if id.is_empty() || out.iter().any(|seen| seen == id) {
            continue;
        }
        out.push(id.to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_autohide_falls_back_to_intelligent() {
        assert_eq!(normalize_autohide("always"), "always");
        assert_eq!(normalize_autohide("never"), "never");
        assert_eq!(normalize_autohide("sometimes"), "intelligent");
        assert_eq!(normalize_autohide(""), "intelligent");
    }

    #[test]
    fn pinned_is_trimmed_deduped_and_order_preserving() {
        let raw = vec![
            "  b.desktop ".to_string(),
            "a.desktop".to_string(),
            "b.desktop".to_string(),
            String::new(),
            "   ".to_string(),
        ];
        assert_eq!(parse_pinned(&raw), vec!["b.desktop", "a.desktop"]);
    }

    #[test]
    fn set_pinned_updates_memory_even_without_schema() {
        // 这条在没装 schema 的机器上也必须过：写不进去不能崩，也不能丢状态
        let settings = DockSettings { settings: None, state: RefCell::new(State::default()) };
        settings.set_pinned(&["x.desktop".to_string()]);
        assert_eq!(settings.pinned(), vec!["x.desktop"]);
        assert_eq!(settings.autohide(), "intelligent");
        assert!(settings.enabled());
    }
}
