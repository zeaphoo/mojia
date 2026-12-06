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
//! ## 多输出：先选屏，再改那一块
//!
//! 值存在**一个** gsettings 键里（`org.mojia.wm display-monitors`，格式
//! `连接器名=分辨率,方向,缩放;…`）—— 见 `mojia_settings_core::outputs`。
//! 为什么不是"每屏一个 schema 路径"：`KeyDef` 是 `&'static`，路径是运行期拼的，
//! 搜索/诊断/恢复默认全要跟着改；GNOME 自己也是把每显示器布局放在
//! `~/.config/monitors.xml` 而不是 dconf 里。
//!
//! 这一页再往上叠一层"显示器选择器"：选中的那块屏的三个值直接读写这个键。
//!
//! ## 为什么分辨率的下拉是"扫出来的"
//!
//! 可选模式取决于插着的显示器，不可能写成静态枚举。这里直接读 sysfs
//! （`mojia-display`：读它不需要 DRM master，也不会打扰正在跑的会话），
//! 加上一项「自动」= 用显示器的首选模式。
//!
//! 夜灯在「色彩」那一页（真 gamma LUT 在 DRM 后端生效）—— 同一件事不摆两处。

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use gtk::prelude::*;
use mojia_display as display;
use mojia_settings_core::{catalog, outputs, panes, Value};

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

/// 排列与缩放：先选显示器，再改这一块的分辨率 / 方向 / 缩放。
fn build_layout(ctx: &Ctx, card: &gtk::Box) {
    let key = widget::key("display.monitors");
    // 连着的显示器（连接器名 + 显示用标题）
    let connectors: Vec<(String, String)> = display::outputs()
        .into_iter()
        .filter(|output| output.status.is_connected())
        .map(|output| (output.connector.clone(), output.title()))
        .collect();

    if connectors.is_empty() {
        card.append(&widget::info_row(
            "读不到显示器",
            "sysfs 里没有已连接的连接器。要是现在确实有画面，说明是别的合成器在驱动，\
             这一页改不了它的模式。",
        ));
        return;
    }

    // ---- 当前整张表（一个字符串键）----
    let map = Rc::new(RefCell::new(outputs::parse(
        ctx.store.get_or_default(key).as_str().unwrap_or_default(),
    )));
    // 选中的连接器
    let selected = Rc::new(RefCell::new(connectors[0].0.clone()));

    // ---- 显示器选择器 ----
    let selector = gtk::DropDown::from_strings(
        &connectors.iter().map(|(_, title)| title.as_str()).collect::<Vec<_>>(),
    );
    selector.set_selected(0);
    selector.set_valign(gtk::Align::Center);
    widget::labeled_row(
        card,
        "显示器",
        "先选一块屏，下面三项只作用于它。每块屏各一份配置，存在同一个键里。",
        &selector,
    );

    // ---- 分辨率（模式来自 sysfs）----
    let mut resolution_options: Vec<(String, String)> =
        vec![("auto".into(), "自动（显示器首选）".into())];
    for output in display::outputs().iter().filter(|o| o.status.is_connected()) {
        for mode in output.modes_with_refresh() {
            let value = match mode.refresh {
                Some(refresh) => format!("{}x{}@{:.0}", mode.width, mode.height, refresh),
                None => format!("{}x{}", mode.width, mode.height),
            };
            if resolution_options.iter().any(|(existing, _)| existing == &value) {
                continue;
            }
            let label = match mode.nickname() {
                Some(nickname) => format!("{}（{nickname}）", mode.label()),
                None => mode.label(),
            };
            resolution_options.push((value, label));
        }
    }
    let resolution_rows = Rc::new(RefCell::new(resolution_options));
    let resolution = gtk::DropDown::from_strings(
        &resolution_rows
            .borrow()
            .iter()
            .map(|(_, label)| label.as_str())
            .collect::<Vec<_>>(),
    );
    resolution.set_valign(gtk::Align::Center);
    widget::labeled_row(
        card,
        "分辨率",
        "「自动」= 用显示器首选模式。改这里会真的重新 modeset（DRM 后端）；\
         嵌套后端改不了，会拒绝并说明原因。",
        &resolution,
    );

    // ---- 方向 ----
    let transform = gtk::DropDown::from_strings(
        &catalog::DISPLAY_TRANSFORMS.iter().map(|c| c.label_zh).collect::<Vec<_>>(),
    );
    transform.set_valign(gtk::Align::Center);
    widget::labeled_row(
        card,
        "方向",
        "整屏旋转。竖屏显示器选「左转 90°」；鼠标/触控坐标会跟着转。",
        &transform,
    );

    // ---- 缩放 ----
    let scale = gtk::DropDown::from_strings(
        &catalog::DISPLAY_SCALES.iter().map(|c| c.label_zh).collect::<Vec<_>>(),
    );
    scale.set_valign(gtk::Align::Center);
    widget::labeled_row(
        card,
        "缩放",
        "界面整体放大。150% 适合 4K；分数缩放会让不支持它的老应用变模糊。",
        &scale,
    );

    // ---- 控件 ← 表 ----
    let apply_to_controls = {
        let map = Rc::clone(&map);
        let selected = Rc::clone(&selected);
        let resolution_rows = Rc::clone(&resolution_rows);
        let resolution = resolution.clone();
        let transform = transform.clone();
        let scale = scale.clone();
        move |guard: &Rc<Cell<bool>>| {
            let setting = outputs::resolve(&map.borrow(), &selected.borrow());
            guard.set(true);
            // 分辨率：找不到这一项（别的屏的模式）就临时插一条，避免下拉"跳"到第一项
            let index = match resolution_rows
                .borrow()
                .iter()
                .position(|(value, _)| value == &setting.resolution)
            {
                Some(index) => index,
                None => {
                    let mut rows = resolution_rows.borrow_mut();
                    rows.push((setting.resolution.clone(), setting.resolution.clone()));
                    let widget = resolution.clone();
                    let labels: Vec<&str> = rows.iter().map(|(_, label)| label.as_str()).collect();
                    widget.set_model(Some(&gtk::StringList::new(&labels)));
                    rows.len() - 1
                }
            };
            let transform_index = catalog::DISPLAY_TRANSFORMS
                .iter()
                .position(|c| c.value == setting.transform)
                .unwrap_or(0);
            let scale_index = catalog::DISPLAY_SCALES
                .iter()
                .position(|c| c.value == setting.scale)
                .unwrap_or(0);
            resolution.set_selected(index as u32);
            transform.set_selected(transform_index as u32);
            scale.set_selected(scale_index as u32);
            guard.set(false);
        }
    };

    let guard = Rc::new(Cell::new(false));
    apply_to_controls(&guard);

    // ---- 控件 → 表 ----
    let push = {
        let ctx_store = ctx.store.clone();
        let toast = ctx.toast.clone();
        let map = Rc::clone(&map);
        let selected = Rc::clone(&selected);
        let resolution_rows = Rc::clone(&resolution_rows);
        let resolution = resolution.clone();
        let transform = transform.clone();
        let scale = scale.clone();
        move || {
            let resolution_value = resolution_rows
                .borrow()
                .get(resolution.selected() as usize)
                .map(|(value, _)| value.clone())
                .unwrap_or_else(|| "auto".into());
            let transform_value = catalog::DISPLAY_TRANSFORMS
                .get(transform.selected() as usize)
                .map(|c| c.value.to_string())
                .unwrap_or_else(|| "normal".into());
            let scale_value = catalog::DISPLAY_SCALES
                .get(scale.selected() as usize)
                .map(|c| c.value.to_string())
                .unwrap_or_else(|| "1.0".into());

            let connector = selected.borrow().clone();
            let setting = outputs::OutputSetting {
                resolution: resolution_value,
                transform: transform_value,
                scale: scale_value,
            };
            let next = outputs::update(&map.borrow(), &connector, setting);
            *map.borrow_mut() = next.clone();
            let spec = outputs::serialize(&next);
            match ctx_store.set(key, &Value::Str(spec)) {
                Ok(()) => toast(&format!("已应用到 {connector}")),
                Err(err) => toast(&err),
            }
        }
    };

    for dropdown in [&resolution, &transform, &scale] {
        let push = push.clone();
        let guard = Rc::clone(&guard);
        dropdown.connect_selected_notify(move |_| {
            if guard.get() {
                return;
            }
            push();
        });
    }

    // 切换显示器：把三个控件刷成那块屏的值
    {
        let selected = Rc::clone(&selected);
        let connectors = connectors.clone();
        let map = Rc::clone(&map);
        let apply_to_controls = apply_to_controls.clone();
        let guard = Rc::clone(&guard);
        selector.connect_selected_notify(move |dropdown| {
            let Some((connector, _)) = connectors.get(dropdown.selected() as usize) else { return };
            *selected.borrow_mut() = connector.clone();
            let _ = &map;
            apply_to_controls(&guard);
        });
    }

    // 外部改动（gsettings set / 别的工具）→ 刷新控件
    {
        let map = Rc::clone(&map);
        let apply_to_controls = apply_to_controls.clone();
        let guard = Rc::clone(&guard);
        ctx.store.watch(key, move |value| {
            let Some(spec) = value.and_then(|v| v.as_str().map(str::to_string)) else { return };
            *map.borrow_mut() = outputs::parse(&spec);
            apply_to_controls(&guard);
        });
    }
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
