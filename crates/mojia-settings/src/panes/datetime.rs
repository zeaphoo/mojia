//! 日期与时间：顶栏时钟的格式。
//!
//! 这里是第一个**跨进程**验证：写完 dconf，`mojia-shell` 的面板要立刻变。
//! （shell 侧读的是同一批 `org.gnome.desktop.interface.clock-*` 键，见
//! `crates/mojia-shell/src/clock.rs`。）

use mojia_settings_core::panes;

use crate::widget::{self, Ctx};

pub fn build(ctx: &Ctx) -> gtk::ScrolledWindow {
    let (scrolled, content) = widget::page();

    widget::pane_header(
        &content,
        "日期与时间",
        "顶栏时钟显示什么。这些是 GNOME 的标准键（clock-*），\
         所以别的工具也能改，改完这里会跟着刷新。",
    );

    let clock = panes::section("datetime", "clock").expect("catalog 与 panes 必须一致");
    let card = widget::section(&content, clock.title_zh, clock.description_zh);

    widget::enum_row(ctx, widget::key("datetime.clock-format"), &card);
    widget::bool_row(ctx, widget::key("datetime.clock-show-seconds"), &card);
    widget::bool_row(ctx, widget::key("datetime.clock-show-date"), &card);
    widget::bool_row(ctx, widget::key("datetime.clock-show-weekday"), &card);

    scrolled
}
