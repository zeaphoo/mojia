//! 显示器：夜灯（色温）。
//!
//! 夜灯是**合成器**画出来的：设置写 `org.mojia.wm`，Shell 读到后下发给合成器
//! （`Request::SetNightLight`），改完立刻生效，不用重启会话。
//!
//! 分辨率/刷新率/旋转/缩放都不在这一页：合成器现在只有 winit 后端（一个窗口），
//! 没有 output-management 协议可写。真做出来之前不摆控件——点了没反应比没有更糟。

use gtk::prelude::*;
use mojia_display as display;
use mojia_settings_core::panes;

use crate::widget::{self, Ctx};

/// 常见色温，不带 6500（那是"基本不叠加"，用开关关掉更清楚）。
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
        "显示器",
        "夜灯把屏幕调暖（降低冷色）。它由合成器在场景最上层叠一层暖色实现，\
         所以是近似——真的 gamma 曲线要等 DRM 后端。改完立刻生效。",
    );

    let night_light = panes::section("display", "night-light").expect("catalog 与 panes 必须一致");
    let card = widget::section(&content, night_light.title_zh, night_light.description_zh);
    widget::bool_row(ctx, widget::key("display.night-light-enabled"), &card);
    widget::int_presets_row(
        ctx,
        widget::key("display.night-light-temperature"),
        &card,
        TEMPERATURES,
    );

    let output = panes::section("display", "output").expect("catalog 与 panes 必须一致");
    let card = widget::section(&content, output.title_zh, output.description_zh);

    build_outputs(&card);

    scrolled
}

/// 输出（连接器）列表：型号、状态、可选分辨率。
///
/// 数据来自 sysfs（`mojia-display`），**只读**：读 sysfs 不需要 DRM master，
/// 所以合成器还没做 DRM 后端时也能给出真实数据，而且不打扰正在跑的图形会话。
fn build_outputs(card: &gtk::Box) {
    let outputs = display::outputs();
    let connected: Vec<_> = outputs.iter().filter(|output| output.status.is_connected()).collect();
    let disconnected = outputs.len() - connected.len();

    if outputs.is_empty() {
        card.append(&widget::info_row(
            "读不到输出",
            "看不到 /sys/class/drm：这台机器可能不是 DRM 架构（虚拟机里常见），\
             或者 sysfs 被限制了。",
        ));
        return;
    }

    for output in &connected {
        card.append(&widget::info_row(&output.title(), &output.subtitle()));

        let modes = output.modes_with_refresh();
        if modes.is_empty() {
            card.append(&widget::info_row("可选分辨率", "内核没有报告（连接器可能还没读出 EDID）"));
        } else {
            let list: Vec<String> = modes
                .iter()
                .take(8)
                .map(|mode| match mode.nickname() {
                    Some(nickname) => format!("{}（{nickname}）", mode.label()),
                    None => mode.label(),
                })
                .collect();
            let more = if modes.len() > 8 { format!("… 共 {} 个", modes.len()) } else { String::new() };
            card.append(&widget::info_row("可选分辨率", &format!("{}{more}", list.join(" · "))));
        }

        if !output.enabled {
            card.append(&widget::info_row(
                "内核占用",
                "sysfs 报告这个连接器未被内核启用——当前画面由 Xorg/宿主合成器驱动，\
                 这不代表没有显示。",
            ));
        }
    }

    if disconnected > 0 {
        card.append(&widget::info_row(
            "未连接的端口",
            &format!("还有 {disconnected} 个空闲连接器"),
        ));
    }

    card.append(&widget::info_row(
        "为什么不能改",
        "设分辨率/刷新率/旋转要走合成的 output-management（需要 DRM 后端）；\
         缩放还要分数缩放。合成器现在是嵌套在宿主窗口里的 winit 后端，\
         这些值由宿主决定——所以这一页只显示，不摆点了没用的控件。",
    ));
}
