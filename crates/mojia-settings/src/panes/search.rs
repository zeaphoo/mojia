//! 搜索：概览（Super+A）的搜索框搜什么。
//!
//! 全部键都归 Shell 所有（`org.mojia.shell` 的 `search-*`），概览每次打开时重读，
//! 所以改完立刻生效、不用重启 Shell。设置面板这一页只是这些键的界面。

use gtk::prelude::*;
use mojia_settings_core::panes;

use crate::widget::{self, Ctx};

pub fn build(ctx: &Ctx) -> gtk::ScrolledWindow {
    let (scrolled, content) = widget::page();

    widget::pane_header(
        &content,
        "搜索",
        "概览（Super+A）里那个搜索框搜什么。搜索是本地的：没有历史、不落盘、不发网络请求。",
    );

    let section = panes::section("search", "scope").expect("catalog 与 panes 必须一致");
    let card = widget::section(&content, section.title_zh, section.description_zh);

    widget::bool_row(ctx, widget::key("search.apps"), &card);
    widget::bool_row(ctx, widget::key("search.settings"), &card);
    widget::enum_row(ctx, widget::key("search.mode"), &card);
    widget::int_spin_row(ctx, widget::key("search.limit"), &card, 3, 30, 1);

    card.append(&widget::info_row(
        "怎么打开结果",
        "回车打开第一条；点击设置结果会跳到设置中心对应面板并高亮那一行。",
    ));

    scrolled
}
