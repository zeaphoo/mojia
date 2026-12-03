//! 无障碍：光标大小 / 光标闪烁。
//!
//! 只放**真的会被消费**的键：
//! * `cursor-size` → 会话启动器导出 `XCURSOR_SIZE`（合成器自绘光标）+ GTK 应用；
//! * `cursor-blink` / `cursor-blink-time` → GTK 的输入框（`GtkSettings` 监听 dconf）。
//!
//! 没有放：高对比度、屏幕阅读器、鼠标键/停留点击——这些要 Shell 或合成器先消费，
//! 现在加进去就是点了没反应的开关（docs/22 §2.3）。

use gtk::prelude::*;
use mojia_settings_core::panes;

use crate::widget::{self, Ctx};

pub fn build(ctx: &Ctx) -> gtk::ScrolledWindow {
    let (scrolled, content) = widget::page();

    widget::pane_header(
        &content,
        "无障碍",
        "光标大小在下次登录时生效（会话启动器导出 XCURSOR_SIZE：合成器和 GTK 应用都认它）；\
         闪烁开关改完立刻生效。更大字号在「外观」里。",
    );

    let seeing = panes::section("a11y", "seeing").expect("catalog 与 panes 必须一致");
    let card = widget::section(&content, seeing.title_zh, seeing.description_zh);
    widget::int_spin_row(ctx, widget::key("a11y.cursor-size"), &card, 16, 96, 8);
    widget::bool_row(ctx, widget::key("a11y.cursor-blink"), &card);
    widget::int_spin_row(ctx, widget::key("a11y.cursor-blink-time"), &card, 100, 2500, 100);

    let not_yet = panes::section("a11y", "not-yet").expect("catalog 与 panes 必须一致");
    let card = widget::section(&content, not_yet.title_zh, not_yet.description_zh);
    card.append(&widget::info_row(
        "更大字号",
        "在「外观 → 字体缩放」（text-scaling-factor）：所有 GTK 应用按比例放大。",
    ));
    card.append(&widget::info_row(
        "高对比度 / 屏幕阅读器",
        "需要 Shell 消费 high-contrast、以及 AT-SPI 的 Orca 会话。等 Shell 那侧落地，\
         这里才会有开关。",
    ));

    scrolled
}
