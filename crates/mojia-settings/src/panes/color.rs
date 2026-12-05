//! 色彩：夜灯（真 gamma LUT）+ 显示器只读信息。
//!
//! 夜灯的真源是 `org.mojia.wm` 的两个键（为什么不用 GNOME 的
//! `settings-daemon.plugins.color`：本机没装 gsd，而且真正改 gamma 的是我们的合成器）。
//! 设置页只写 dconf，Shell 读到后经控制面下发，合成器再写 CRTC 的 gamma 表。
//!
//! ICC 配置需要 colord 和完整色彩管理管线，这一页**明确不做**（docs/22 §2.3：
//! 不做摆设开关，也不做半个功能）。

use gtk::prelude::*;
use mojia_display as display;
use mojia_settings_core::panes;

use crate::widget::{self, Ctx};

/// 常见色温。6500 故意不给：那是"关了夜灯"，用开关更清楚。
const TEMPERATURES: &[(i32, &str)] = &[
    (2000, "2000K · 烛光"),
    (2700, "2700K · 偏暖"),
    (3400, "3400K · 暖白"),
    (4500, "4500K · 微暖"),
    (5500, "5500K · 接近日光"),
];

pub fn build(ctx: &Ctx) -> gtk::ScrolledWindow {
    let (scrolled, content) = widget::page();

    widget::pane_header(
        &content,
        "色彩",
        "夜灯把屏幕调暖。DRM 后端改写 CRTC 的 gamma 查找表（只移白点，黑还是黑）；\
         嵌套后端拿不到 gamma，退回叠一层暖色。改完立刻生效。",
    );

    let night_light = panes::section("color", "night-light").expect("catalog 与 panes 必须一致");
    let card = widget::section(&content, night_light.title_zh, night_light.description_zh);
    widget::bool_row(ctx, widget::key("color.night-light-enabled"), &card);
    widget::int_presets_row(
        ctx,
        widget::key("color.night-light-temperature"),
        &card,
        TEMPERATURES,
    );

    let output = panes::section("color", "output").expect("catalog 与 panes 必须一致");
    let card = widget::section(&content, output.title_zh, output.description_zh);
    build_outputs(&card);

    scrolled
}

/// 输出列表：型号、连接状态、首选分辨率（只读，来自 sysfs）。
fn build_outputs(card: &gtk::Box) {
    let outputs = display::outputs();
    if outputs.is_empty() {
        card.append(&widget::info_row("没有输出", "sysfs 里没有 /sys/class/drm 连接器。"));
        return;
    }
    for output in &outputs {
        let mut parts = vec![
            output.connector.clone(),
            output.status.zh().to_string(),
        ];
        // 首选模式：sysfs 的 modes 已经按像素数降序，第一条就是最大分辨率
        if let Some(mode) = output.modes_with_refresh().first() {
            parts.push(format!("{}×{}", mode.width, mode.height));
            if let Some(refresh) = mode.refresh {
                parts.push(format!("{refresh} Hz"));
            }
        }
        card.append(&widget::info_row(&output.title(), &parts.join(" · ")));
    }
}
