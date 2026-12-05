//! 鼠标与触控板：速度、加速曲线、自然滚动、左手、轻触点击。
//!
//! 真源是 `org.gnome.desktop.peripherals.{mouse,touchpad}`（复用 GNOME 的键：
//! 语义够用，用户原来的调优不会丢，其它工具改动也能生效）。
//!
//! 链路：面板写 dconf → Shell 监听并下发 `Request::SetPointerSettings` →
//! 合成器把它喂给 libinput（`config_accel_set_speed` / `config_accel_set_profile` /
//! `config_scroll_set_natural_scroll_enabled` / `config_left_handed_set` /
//! `config_tap_set_enabled`）。**合成器不读 dconf**，这是 §2.4 的边界。

use gtk::prelude::*;
use mojia_settings_core::panes;

use crate::widget::{self, Ctx};

pub fn build(ctx: &Ctx) -> gtk::ScrolledWindow {
    let (scrolled, content) = widget::page();

    widget::pane_header(
        &content,
        "鼠标和触控板",
        "改完立刻生效：设置写进 gsettings，Shell 下发给合成器，由 libinput 按设备应用。\
         鼠标和触控板是**分开**配置的（libinput 就是这么工作的）。",
    );

    let mouse = panes::section("mouse", "mouse").expect("catalog 与 panes 必须一致");
    let card = widget::section(&content, mouse.title_zh, mouse.description_zh);
    widget::double_slider_row(ctx, widget::key("mouse.speed"), &card, -1.0, 1.0, 0.05);
    widget::str_options_labeled_row(
        ctx,
        widget::key("mouse.accel-profile"),
        &card,
        vec![
            ("default".into(), "设备默认".into()),
            ("adaptive".into(), "自适应".into()),
            ("flat".into(), "平面".into()),
        ],
    );
    widget::bool_row(ctx, widget::key("mouse.natural-scroll"), &card);
    widget::bool_row(ctx, widget::key("mouse.left-handed"), &card);
    widget::bool_row(ctx, widget::key("mouse.middle-click-emulation"), &card);

    let touchpad = panes::section("mouse", "touchpad").expect("catalog 与 panes 必须一致");
    let card = widget::section(&content, touchpad.title_zh, touchpad.description_zh);
    widget::bool_row(ctx, widget::key("mouse.tap-to-click"), &card);
    widget::str_options_labeled_row(
        ctx,
        widget::key("mouse.touchpad-click-method"),
        &card,
        vec![
            ("default".into(), "设备默认".into()),
            ("areas".into(), "按键区域".into()),
            ("fingers".into(), "多指".into()),
        ],
    );
    widget::bool_row(ctx, widget::key("mouse.touchpad-disable-while-typing"), &card);
    widget::bool_row(
        ctx,
        widget::key("mouse.touchpad-middle-click-emulation"),
        &card,
    );
    widget::double_slider_row(
        ctx,
        widget::key("mouse.touchpad-speed"),
        &card,
        -1.0,
        1.0,
        0.05,
    );
    widget::bool_row(ctx, widget::key("mouse.touchpad-natural-scroll"), &card);

    card.append(&widget::info_row(
        "为什么鼠标没有「轻触点击」",
        "那是触摸板/触摸屏的手势；鼠标按下去就是按下去。",
    ));

    scrolled
}
