//! 显示器：分辨率 / 方向 / 缩放 + 输出（连接器）只读信息。
//!
//! ## 谁在真正干活
//!
//! ```text
//! 这一页 → org.mojia.wm 的三个键
//!        → Shell 监听并下发 Request::SetDisplayConfig
//!        → 合成器 apply_output_changes（和 wlr-output-management 同一份实现）
//!        → DRM 后端 use_mode + 重建 gbm_surface（真 modeset）
//! ```
//!
//! 所以这一页**可以**写 —— 之前只读是因为那条链没接完（"点了没反应比没有更糟"）。
//!
//! ## 为什么分辨率的下拉是"扫出来的"
//!
//! 可选模式取决于插着的显示器，不可能写成静态枚举。这里直接读 sysfs
//! （`mojia-display`：读它不需要 DRM master，也不会打扰正在跑的会话），
//! 加上一项「自动」= 用显示器的首选模式。
//!
//! 夜灯在「色彩」那一页（真 gamma LUT 在 DRM 后端生效）—— 同一件事不摆两处。

use gtk::prelude::*;
use mojia_display as display;
use mojia_settings_core::panes;

use crate::widget::{self, Ctx};

pub fn build(ctx: &Ctx) -> gtk::ScrolledWindow {
    let (scrolled, content) = widget::page();

    widget::pane_header(
        &content,
        "显示器",
        "分辨率、方向、缩放改完立刻生效：合成器会真的重新 modeset\
         （DRM 后端；嵌套后端会拒绝并说明原因）。夜灯在「色彩」里。",
    );

    let layout = panes::section("display", "layout").expect("catalog 与 panes 必须一致");
    let layout_card = widget::section(&content, layout.title_zh, layout.description_zh);
    build_layout(ctx, &layout_card);

    let output = panes::section("display", "output").expect("catalog 与 panes 必须一致");
    let card = widget::section(&content, output.title_zh, output.description_zh);

    build_outputs(&card);

    scrolled
}

/// 排列与缩放：分辨率（扫自 sysfs）/ 方向 / 缩放。
fn build_layout(ctx: &Ctx, card: &gtk::Box) {
    // 「自动」+ 所有连接器报的模式（去重、按像素数降序，sysfs 已经排好）
    let mut options: Vec<(String, String)> = vec![("auto".into(), "自动（显示器首选）".into())];
    for output in display::outputs().iter().filter(|o| o.status.is_connected()) {
        for mode in output.modes_with_refresh() {
            let value = match mode.refresh {
                Some(refresh) => format!("{}x{}@{:.0}", mode.width, mode.height, refresh),
                None => format!("{}x{}", mode.width, mode.height),
            };
            if options.iter().any(|(existing, _)| existing == &value) {
                continue;
            }
            let label = match mode.nickname() {
                Some(nickname) => format!("{}（{nickname}）", mode.label()),
                None => mode.label(),
            };
            options.push((value, label));
        }
    }

    widget::str_options_labeled_row(ctx, widget::key("display.resolution"), card, options);
    widget::enum_row(ctx, widget::key("display.transform"), card);
    widget::enum_row(ctx, widget::key("display.scale"), card);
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
        "改了没反应？",
        "分辨率要 DRM 后端才能真的 modeset；嵌套（winit）后端里屏幕尺寸由宿主窗口决定，\
         合成器会明确拒绝并在日志里写原因。方向/缩放在两种后端都能生效。",
    ));
}
