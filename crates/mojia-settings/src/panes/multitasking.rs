//! 多任务：工作区是动态还是固定几个。
//!
//! 两个键都是 GNOME 的（`org.gnome.mutter` / `org.gnome.desktop.wm.preferences`），
//! Shell 读它们并下发给合成器（`client::Request::SetWorkspaces`），改完立刻生效。
//!
//! 「工作区数量」在动态模式下不生效——不是禁用控件，而是照 GNOME 的做法保留它、
//! 在副标题里写清楚。GNOME 自己也是这么处理的（关掉动态才轮到这个数字）。

use gtk::prelude::*;
use mojia_settings_core::panes;

use crate::widget::{self, Ctx};

pub fn build(ctx: &Ctx) -> gtk::ScrolledWindow {
    let (scrolled, content) = widget::page();

    widget::pane_header(
        &content,
        "多任务",
        "工作区怎么排。改完立刻生效：Shell 读 gsettings 后马上通知合成器，不用重启会话。",
    );

    let section = panes::section("multitasking", "workspaces").expect("catalog 与 panes 必须一致");
    let card = widget::section(&content, section.title_zh, section.description_zh);

    widget::bool_row(ctx, widget::key("multitasking.dynamic-workspaces"), &card);
    widget::int_spin_row(ctx, widget::key("multitasking.workspace-count"), &card, 2, 12, 1);

    card.append(&widget::info_row(
        "切换工作区",
        "Super+PageUp/PageDown 左右切，Super+Shift+PageUp/PageDown 把窗口搬过去（可在「键盘」里改）。",
    ));

    scrolled
}
