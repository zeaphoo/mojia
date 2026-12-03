//! 键盘：快捷键。
//!
//! 键位数据在 `org.mojia.wm.keybindings`；动作清单与 accelerator 解析在
//! `mojia-settings-core::keymap`（合成器和 Shell 用的是同一份，所以不会出现
//! "设置里能设、合成器不认"）。按键重复速率等合成器能力补齐后再进这一页。

use mojia_settings_core::{catalog, keymap::ACTIONS, panes};

use crate::widget::{self, Ctx};

pub fn build(ctx: &Ctx) -> gtk::ScrolledWindow {
    let (scrolled, content) = widget::page();

    widget::pane_header(
        &content,
        "键盘",
        "窗口、工作区与系统动作的快捷键。改完立即作用到合成器；\
         每行右侧可以录制新组合键或恢复默认。",
    );

    for section_id in ["window", "workspace"] {
        let section = panes::section("keyboard", section_id)
            .expect("catalog 与 panes 必须一致（keyboard 的 section）");
        let card = widget::section(&content, section.title_zh, section.description_zh);

        for action in ACTIONS.iter().filter(|action| action.section() == section_id) {
            widget::shortcut_row(ctx, catalog::keyboard_key(*action), &card);
        }
    }

    scrolled
}
