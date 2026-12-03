//! 显示器：夜灯（色温）。
//!
//! 夜灯是**合成器**画出来的：设置写 `org.mojia.wm`，Shell 读到后下发给合成器
//! （`Request::SetNightLight`），改完立刻生效，不用重启会话。
//!
//! 分辨率/刷新率/旋转/缩放都不在这一页：合成器现在只有 winit 后端（一个窗口），
//! 没有 output-management 协议可写。真做出来之前不摆控件——点了没反应比没有更糟。

use gtk::prelude::*;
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
    card.append(&widget::info_row(
        "为什么不在这里",
        "分辨率/刷新率/旋转/多显示器属 output-management 协议，缩放属分数缩放——\
         合成器目前是嵌套在宿主机窗口里的 winit 后端，这些值由宿主决定。",
    ));

    scrolled
}
