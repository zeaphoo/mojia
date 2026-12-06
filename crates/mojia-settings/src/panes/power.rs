//! 电源：自动锁屏 + 电池状态。
//!
//! 两件事都是"读 gsettings → Shell 下发 → 合成器执行"：
//!
//! | 项 | 键 | 合成器做什么 |
//! |---|---|---|
//! | 自动锁屏 | `org.gnome.desktop.session idle-delay`（复用 GNOME 的键） | 到点 `set_locked(true)` |
//! | 熄屏 | `org.mojia.wm screen-blank-delay` | 到点写 connector 的 `DPMS` 属性（真关信号） |
//!
//! 两者**独立**：熄屏只是省电（碰键鼠就回来），锁屏才要密码。所以可以
//! "锁屏 5 分钟 / 熄屏 1 分钟"，也可以单独关掉其中一个。

use std::path::Path;

use gtk::prelude::*;
use mojia_settings_core::panes;

use crate::widget::{self, Ctx};

/// 预设：0 = 从不。
const IDLE_PRESETS: &[(i32, &str)] = &[
    (0, "从不"),
    (60, "1 分钟"),
    (120, "2 分钟"),
    (300, "5 分钟"),
    (600, "10 分钟"),
    (900, "15 分钟"),
    (1800, "30 分钟"),
];

/// 熄屏预设：0 = 从不（默认）。最短 1 分钟 —— 更短会让人以为"屏幕坏了"。
const BLANK_PRESETS: &[(i32, &str)] = &[
    (0, "从不"),
    (60, "1 分钟"),
    (120, "2 分钟"),
    (300, "5 分钟"),
    (600, "10 分钟"),
    (1800, "30 分钟"),
];

pub fn build(ctx: &Ctx) -> gtk::ScrolledWindow {
    let (scrolled, content) = widget::page();

    widget::pane_header(
        &content,
        "电源",
        "空闲之后锁屏、关屏幕，以及电池状态。两项独立：熄屏只是省电（碰键鼠就回来），\
         锁屏才要密码。数值存在 dconf，改完立刻作用到正在运行的会话。",
    );

    let section = panes::section("power", "power").expect("catalog 与 panes 必须一致");
    let card = widget::section(&content, section.title_zh, section.description_zh);
    widget::int_presets_row(ctx, widget::key("power.idle-delay"), &card, IDLE_PRESETS);
    // 熄屏：默认 0（从不）。DPMS 写失败时合成器会退回"画黑"，日志里写明原因。
    widget::int_presets_row(ctx, widget::key("power.screen-blank-delay"), &card, BLANK_PRESETS);

    for (title, value) in battery_facts(Path::new("/sys/class/power_supply")) {
        card.append(&widget::info_row(&title, &value));
    }

    scrolled
}

/// 电池信息（只读）。没有电池就明确说"没有"，不要显示 0%。
fn battery_facts(root: &Path) -> Vec<(String, String)> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return vec![("电池".into(), "读不到电源信息（没有 /sys/class/power_supply）".into())];
    };

    let mut facts = Vec::new();
    let mut batteries = 0;
    for entry in entries.flatten() {
        let dir = entry.path();
        if read_trimmed(&dir.join("type")) != "Battery" {
            continue;
        }
        batteries += 1;

        let role = read_trimmed(&dir.join("scope"));
        let capacity = read_trimmed(&dir.join("capacity"));
        let status = read_trimmed(&dir.join("status"));

        let name = entry.file_name().to_string_lossy().into_owned();
        let title = if role.is_empty() || role == "System" { "电池".to_string() } else { format!("电池（{name}）") };
        let mut value = String::new();
        if !capacity.is_empty() {
            value.push_str(&format!("{capacity}%"));
        }
        if !status.is_empty() {
            if !value.is_empty() {
                value.push_str(" · ");
            }
            value.push_str(status_zh(&status));
        }
        if value.is_empty() {
            value.push_str("（读不到容量/状态）");
        }
        facts.push((title, value));
    }

    if batteries == 0 {
        facts.push(("电池".into(), "未检测到电池（台式机或虚拟机）".into()));
    }
    facts
}

fn status_zh(status: &str) -> &'static str {
    match status {
        "Charging" => "充电中",
        "Discharging" => "放电中",
        "Full" => "已充满",
        "Not charging" => "未充电",
        "Unknown" => "状态未知",
        _ => "状态未知",
    }
}

fn read_trimmed(path: &Path) -> String {
    std::fs::read_to_string(path).map(|value| value.trim().to_string()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_words_are_translated() {
        assert_eq!(status_zh("Charging"), "充电中");
        assert_eq!(status_zh("Discharging"), "放电中");
        assert_eq!(status_zh("Full"), "已充满");
        assert_eq!(status_zh("Whatever"), "状态未知");
    }

    #[test]
    fn missing_sysfs_is_reported_not_faked() {
        let facts = battery_facts(Path::new("/definitely/not/here"));
        assert_eq!(facts.len(), 1);
        assert!(facts[0].1.contains("读不到"), "{facts:?}");
    }

    #[test]
    fn machine_without_battery_says_so() {
        // 用一个空目录模拟"有 sysfs 但没有电池"
        let dir = std::env::temp_dir().join("mojia-power-test-empty");
        let _ = std::fs::create_dir_all(&dir);
        let facts = battery_facts(&dir);
        assert!(facts.iter().any(|(title, value)| title == "电池" && value.contains("未检测到")));
    }
}
