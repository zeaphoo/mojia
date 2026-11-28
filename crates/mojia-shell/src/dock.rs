//! 底部 Dock：显示正在运行的窗口，点击激活。
//!
//! M2 只做"运行中的窗口 + 点击激活"；pinned、悬停缩略图、拖拽重排在 M3。

use std::{cell::RefCell, rc::Rc};

use gtk::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::client::{Client, Request, Snapshot};

const ICON_SIZE: i32 = 32;

pub struct Dock {
    window: gtk::Window,
    items: gtk::Box,
    client: Client,
    latest: Rc<RefCell<Snapshot>>,
}

impl Dock {
    pub fn new(app: &gtk::Application, client: Client) -> Rc<Self> {
        let window = gtk::Window::builder()
            .application(app)
            .decorated(false)
            .build();
        window.add_css_class("mojia-dock");

        window.init_layer_shell();
        window.set_namespace(Some("mojia-dock"));
        window.set_layer(Layer::Top);
        // 只锚底部：水平方向由合成器居中，宽度取自然宽度（否则背景会拉满整屏）
        window.set_anchor(Edge::Bottom, true);
        // auto：独占区 = 窗口自身高度 + margin，避免"窗口被 Dock 压住几个像素"
        window.auto_exclusive_zone_enable();
        window.set_keyboard_mode(KeyboardMode::None);
        // 只在底部留一点边距，让 Dock 看起来是浮起来的
        window.set_margin(Edge::Bottom, 6);
        window.set_margin(Edge::Left, 0);
        window.set_margin(Edge::Right, 0);

        let items = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        items.add_css_class("dock-items");
        items.set_halign(gtk::Align::Center);
        items.set_valign(gtk::Align::Center);
        window.set_child(Some(&items));

        Rc::new(Dock {
            window,
            items,
            client,
            latest: Rc::new(RefCell::new(Snapshot::default())),
        })
    }

    pub fn present(&self) {
        self.window.present();
    }

    pub fn update(&self, snapshot: Snapshot) {
        *self.latest.borrow_mut() = snapshot.clone();
        self.rebuild(&snapshot);
    }

    fn rebuild(&self, snapshot: &Snapshot) {
        tracing::debug!(windows = snapshot.windows.len(), "重建 Dock");
        while let Some(child) = self.items.first_child() {
            self.items.remove(&child);
        }

        // 按 app_id 归并（同一个 app 的多个窗口合成一个图标）
        let mut seen: Vec<(String, Vec<u64>, bool, String)> = Vec::new();
        for window in &snapshot.windows {
            let key = if window.app_id.is_empty() {
                format!("mojia-window-{}", window.id)
            } else {
                window.app_id.clone()
            };
            match seen.iter_mut().find(|(app_id, ..)| *app_id == key) {
                Some((_, ids, focused, _)) => {
                    ids.push(window.id);
                    *focused |= window.focused;
                }
                None => seen.push((key, vec![window.id], window.focused, window.title.clone())),
            }
        }

        if seen.is_empty() {
            let hint = gtk::Label::new(Some("Dock · 还没有窗口"));
            hint.add_css_class("dock-empty");
            self.items.append(&hint);
            return;
        }

        let icon_theme = gtk::IconTheme::for_display(&gtk::prelude::WidgetExt::display(&self.window));

        for (app_id, ids, focused, title) in seen {
            let button = gtk::Button::new();
            button.add_css_class("dock-item");
            if focused {
                button.add_css_class("focused");
            }

            let icon_name = if icon_theme.has_icon(&app_id) {
                app_id.clone()
            } else {
                "application-x-executable-symbolic".to_string()
            };
            let image = gtk::Image::from_icon_name(&icon_name);
            image.set_pixel_size(ICON_SIZE);
            button.set_child(Some(&image));

            let tooltip = if title.is_empty() {
                app_id.clone()
            } else {
                format!("{title} — {app_id}")
            };
            button.set_tooltip_text(Some(&tooltip));

            // 点击：激活该 app 最近的一个窗口
            let client = self.client.clone();
            let first = ids[0];
            button.connect_clicked(move |_| {
                client.request(&Request::Activate { id: first });
            });

            // 右键：关闭该 app 的所有窗口
            let gesture = gtk::GestureClick::new();
            gesture.set_button(3);
            let client = self.client.clone();
            let ids = ids.clone();
            gesture.connect_pressed(move |_, _, _, _| {
                for id in &ids {
                    client.request(&Request::Close { id: *id });
                }
            });
            button.add_controller(gesture);

            self.items.append(&button);
        }
    }
}
