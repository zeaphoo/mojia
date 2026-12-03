//! 通知：横幅开关（= 勿扰）与历史保留条数。
//!
//! `show-banners` 是 GNOME 的键，顶栏铃铛里的"勿扰"开关写的是同一个值，
//! 所以两处永远同步（S2 的验收项之一）。

use gtk::prelude::*;
use mojia_settings_core::panes;

use crate::widget::{self, Ctx};

pub fn build(ctx: &Ctx) -> gtk::ScrolledWindow {
    let (scrolled, content) = widget::page();

    widget::pane_header(
        &content,
        "通知",
        "横幅与历史。顶栏铃铛里的勿扰开关和这里改的是同一个值，两边实时同步。",
    );

    let section = panes::section("notifications", "notifications")
        .expect("catalog 与 panes 必须一致");
    let card = widget::section(&content, section.title_zh, section.description_zh);

    widget::bool_row(ctx, widget::key("notifications.banners"), &card);
    widget::int_spin_row(ctx, widget::key("notifications.retention"), &card, 1, 1000, 10);

    card.append(&widget::info_row(
        "清空历史",
        "在顶栏铃铛里用「清空」按钮（设置中心不重复造一个入口）。",
    ));

    scrolled
}
