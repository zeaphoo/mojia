//! 标注工具条：工具 / 颜色 / 粗细 / 完成。
//!
//! 放在画布上方的浮条里（`docs/24` §8.4 的那种），只在标注模式下显示。
//! 工具与粗细是 `ToggleButton` + 共享 group（天然互斥）；色板是小圆点按钮，
//! 具体颜色在 `style.css` 的 `swatch-*` 里 —— 换配色只改 CSS。

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;

use crate::canvas::{MarkStyle, Tool};

/// 工具条发出去的事件。
#[derive(Clone, Copy, Debug)]
pub enum MarkBarEvent {
    Tool(Tool),
    Style(MarkStyle),
    Close,
}

type EventCallback = Rc<dyn Fn(MarkBarEvent)>;

/// 粗细三档（成片像素）。
pub const WIDTHS: [f64; 3] = [2.0, 4.0, 8.0];

pub struct MarkBar {
    bar: gtk::Box,
    style: RefCell<MarkStyle>,
    tools: RefCell<Vec<(Tool, gtk::ToggleButton)>>,
    swatches: RefCell<Vec<gtk::Button>>,
    widths: RefCell<Vec<(f64, gtk::ToggleButton)>>,
    on_event: RefCell<Option<EventCallback>>,
}

impl MarkBar {
    pub fn new() -> Rc<Self> {
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        bar.add_css_class("markbar");
        bar.set_halign(gtk::Align::Center);
        bar.set_valign(gtk::Align::Start);
        bar.set_margin_top(8);
        bar.set_visible(false);

        let me = Rc::new(Self {
            bar,
            style: RefCell::new(MarkStyle::default()),
            tools: RefCell::new(Vec::new()),
            swatches: RefCell::new(Vec::new()),
            widths: RefCell::new(Vec::new()),
            on_event: RefCell::new(None),
        });

        // 工具：第一个自动选中，其余进同一个 group
        let mut group: Option<gtk::ToggleButton> = None;
        for tool in [
            Tool::Select,
            Tool::Line,
            Tool::Arrow,
            Tool::Rect,
            Tool::Ellipse,
            Tool::Badge,
            Tool::Text,
            Tool::Pen,
            Tool::Highlight,
            Tool::Mosaic,
            Tool::Blur,
        ] {
            let button = gtk::ToggleButton::with_label(tool.label());
            button.set_tooltip_text(Some(match tool {
                Tool::Select => "选中/拖动已有标注（Esc 回到这里）",
                Tool::Badge | Tool::Text => "点一下就放，然后输入文字",
                _ => "在画面上拖出一个标注",
            }));
            button.add_css_class("flat");
            button.add_css_class("markbar-tool");
            match &group {
                Some(first) => button.set_group(Some(first)),
                None => {
                    button.set_active(true);
                    group = Some(button.clone());
                }
            }
            me.bar.append(&button);
            me.tools.borrow_mut().push((tool, button));
        }

        me.bar
            .append(&gtk::Separator::new(gtk::Orientation::Vertical));
        for index in 0..mojia_image_core::Color::PALETTE.len() {
            let button = gtk::Button::with_label("●");
            button.add_css_class("flat");
            button.add_css_class("markbar-swatch");
            button.add_css_class(&format!("swatch-{index}"));
            me.bar.append(&button);
            me.swatches.borrow_mut().push(button);
        }

        me.bar
            .append(&gtk::Separator::new(gtk::Orientation::Vertical));
        let mut width_group: Option<gtk::ToggleButton> = None;
        for (index, width) in WIDTHS.iter().enumerate() {
            let button = gtk::ToggleButton::with_label(["细", "中", "粗"][index]);
            button.add_css_class("flat");
            button.add_css_class("markbar-width");
            match &width_group {
                Some(first) => button.set_group(Some(first)),
                None => {
                    button.set_active(true);
                    width_group = Some(button.clone());
                }
            }
            me.bar.append(&button);
            me.widths.borrow_mut().push((*width, button));
        }

        me.bar
            .append(&gtk::Separator::new(gtk::Orientation::Vertical));
        let close = gtk::Button::with_label("完成");
        close.add_css_class("flat");
        close.set_tooltip_text(Some("退出标注模式（A）"));
        me.bar.append(&close);

        me.wire_widgets(&close);
        me
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.bar
    }

    pub fn set_visible(&self, visible: bool) {
        self.bar.set_visible(visible);
    }

    pub fn connect(&self, callback: impl Fn(MarkBarEvent) + 'static) {
        *self.on_event.borrow_mut() = Some(Rc::new(callback));
    }

    /// 外部同步（选中已有标注后把色板/粗细对上它的样子）。
    pub fn set_style(&self, style: MarkStyle) {
        *self.style.borrow_mut() = style;
        for (index, button) in self.swatches.borrow().iter().enumerate() {
            if mojia_image_core::Color::PALETTE[index] == style.color {
                button.add_css_class("current");
            } else {
                button.remove_css_class("current");
            }
        }
        for (width, button) in self.widths.borrow().iter() {
            button.set_active((*width - style.width).abs() < 0.01);
        }
    }

    pub fn set_tool(&self, tool: Tool) {
        for (candidate, button) in self.tools.borrow().iter() {
            if *candidate == tool {
                button.set_active(true);
            }
        }
    }

    pub fn tool(&self) -> Tool {
        self.tools
            .borrow()
            .iter()
            .find(|(_, button)| button.is_active())
            .map(|(tool, _)| *tool)
            .unwrap_or(Tool::Select)
    }

    fn emit(&self, event: MarkBarEvent) {
        let callback = self.on_event.borrow().clone();
        if let Some(callback) = callback {
            callback(event);
        }
    }

    fn wire_widgets(self: &Rc<Self>, close: &gtk::Button) {
        for (tool, button) in self.tools.borrow().iter() {
            let tool = *tool;
            let weak = Rc::downgrade(self);
            button.connect_toggled(move |button| {
                if !button.is_active() {
                    return; // 只是被同组的别的按钮替换掉
                }
                if let Some(bar) = weak.upgrade() {
                    bar.emit(MarkBarEvent::Tool(tool));
                }
            });
        }

        for (index, button) in self.swatches.borrow().iter().enumerate() {
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                let Some(bar) = weak.upgrade() else { return };
                let mut style = *bar.style.borrow();
                style.color = mojia_image_core::Color::PALETTE[index];
                bar.set_style(style);
                bar.emit(MarkBarEvent::Style(style));
            });
        }

        for (width, button) in self.widths.borrow().iter() {
            let width = *width;
            let weak = Rc::downgrade(self);
            button.connect_toggled(move |button| {
                if !button.is_active() {
                    return;
                }
                let Some(bar) = weak.upgrade() else { return };
                let mut style = *bar.style.borrow();
                style.width = width;
                *bar.style.borrow_mut() = style;
                bar.emit(MarkBarEvent::Style(style));
            });
        }

        let weak = Rc::downgrade(self);
        close.connect_clicked(move |_| {
            if let Some(bar) = weak.upgrade() {
                bar.emit(MarkBarEvent::Close);
            }
        });
    }
}
