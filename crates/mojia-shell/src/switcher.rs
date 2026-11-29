//! 窗口切换器（Alt-Tab）的 UI。
//!
//! 键位由合成器独占：它先打开切换器、按 Tab 推进选择、松开修饰键时提交，
//! 并通过控制面把「当前候选列表 + 选中项」推给我们。我们只负责画。
//!
//! 这样做的原因：切换器必须是 overlay 层的一个 layer surface，而"什么时候开/关"
//! 完全由合成器的键盘状态决定（客户端拿不到）。

use std::rc::Rc;

use gtk::prelude::*;

use crate::client::WindowInfo;

pub struct Switcher {
    window: gtk::Window,
    items: gtk::Box,
}

impl Switcher {
    pub fn new(app: &gtk::Application) -> Rc<Self> {
        // 切换器 = 居中覆盖层（键盘由合成器独占，所以这里不需要键盘）
        let window = crate::surface::role_window(app, crate::surface::Role::Switcher, "mojia-switcher");

        let items = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        items.add_css_class("switcher-items");
        window.set_child(Some(&items));

        Rc::new(Switcher { window, items })
    }

    /// 更新并显示/隐藏切换器。`windows` 为空表示收起。
    pub fn update(&self, windows: &[WindowInfo], selected: Option<usize>) {
        while let Some(child) = self.items.first_child() {
            self.items.remove(&child);
        }

        if windows.is_empty() {
            self.window.set_visible(false);
            return;
        }

        let display = gtk::prelude::WidgetExt::display(&self.window);
        let icon_theme = gtk::IconTheme::for_display(&display);

        for (index, window) in windows.iter().enumerate() {
            let card = gtk::Box::new(gtk::Orientation::Vertical, 6);
            card.add_css_class("switcher-item");
            if Some(index) == selected {
                card.add_css_class("selected");
            }

            let icon_name = if !window.app_id.is_empty() && icon_theme.has_icon(&window.app_id) {
                window.app_id.clone()
            } else {
                "application-x-executable-symbolic".to_string()
            };
            let image = gtk::Image::from_icon_name(&icon_name);
            image.set_pixel_size(48);
            card.append(&image);

            let title = if window.title.is_empty() {
                window.app_id.clone()
            } else {
                window.title.clone()
            };
            let label = gtk::Label::new(Some(&title));
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            label.set_max_width_chars(16);
            label.add_css_class("switcher-title");
            card.append(&label);

            self.items.append(&card);
        }

        self.window.present();
    }
}
