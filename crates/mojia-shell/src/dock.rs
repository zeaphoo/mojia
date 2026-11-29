//! 底部 Dock：pinned 应用 + 正在运行的窗口。
//!
//! - **pinned**：`~/.config/mojia/dock.conf` 里一行一个 `.desktop` 文件名；
//!   点 pinned 但没运行的图标 = 启动该应用
//! - **running**：按 app_id 归并，点击激活、右键关闭
//!
//! 悬停缩略图 / 拖拽重排 / 自动隐藏还没做（缩略图要 `ext-image-copy-capture`）。

use std::{cell::RefCell, path::PathBuf, rc::Rc};

use gtk::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::client::{Client, Request, Snapshot};
use crate::desktop_entry;

const ICON_SIZE: i32 = 32;

pub struct Dock {
    window: gtk::Window,
    items: gtk::Box,
    client: Client,
    latest: Rc<RefCell<Snapshot>>,
    /// pinned 的 .desktop 文件名
    pinned: Vec<String>,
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
            pinned: read_pinned_apps(),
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
        tracing::debug!(windows = snapshot.windows.len(), pinned = self.pinned.len(), "重建 Dock");
        while let Some(child) = self.items.first_child() {
            self.items.remove(&child);
        }

        // 按 app_id 归并（同一个 app 的多个窗口合成一个图标）
        let mut running: Vec<(String, Vec<u64>, bool, String)> = Vec::new();
        for window in &snapshot.windows {
            let key = if window.app_id.is_empty() {
                format!("mojia-window-{}", window.id)
            } else {
                window.app_id.clone()
            };
            match running.iter_mut().find(|(app_id, ..)| *app_id == key) {
                Some((_, ids, focused, _)) => {
                    ids.push(window.id);
                    *focused |= window.focused;
                }
                None => running.push((key, vec![window.id], window.focused, window.title.clone())),
            }
        }

        // 1) pinned：即使没运行也要显示，点了直接启动
        for desktop_id in &self.pinned {
            let entry = desktop_entry::find(desktop_id);
            let app_id = entry
                .as_ref()
                .map(|entry| entry.match_key())
                .unwrap_or_else(|| desktop_id.trim_end_matches(".desktop").to_string());
            let is_running = running.iter().any(|(id, ..)| *id == app_id);
            let focused = running
                .iter()
                .find(|(id, ..)| *id == app_id)
                .map(|(_, _, focused, _)| *focused)
                .unwrap_or(false);

            let button = gtk::Button::new();
            button.add_css_class("dock-item");
            button.add_css_class("pinned");
            if focused {
                button.add_css_class("focused");
            }
            if is_running {
                button.add_css_class("running");
            }

            let icon_name = entry
                .as_ref()
                .and_then(|entry| entry.icon.clone())
                .unwrap_or_else(|| "application-x-executable-symbolic".to_string());
            let image = gtk::Image::from_icon_name(&icon_name);
            image.set_pixel_size(ICON_SIZE);
            button.set_child(Some(&image));

            let name = entry
                .as_ref()
                .map(|entry| entry.name.clone())
                .unwrap_or_else(|| desktop_id.clone());
            button.set_tooltip_text(Some(&name));

            // 运行中 → 激活；没运行 → 启动
            let client = self.client.clone();
            let running_ids: Vec<u64> = running
                .iter()
                .find(|(id, ..)| *id == app_id)
                .map(|(_, ids, ..)| ids.clone())
                .unwrap_or_default();
            let entry_for_launch = entry.clone();
            button.connect_clicked(move |_| match running_ids.first() {
                Some(id) => client.request(&Request::Activate { id: *id }),
                None => {
                    if let Some(entry) = entry_for_launch.as_ref() {
                        if let Err(err) = entry.launch() {
                            tracing::warn!(%err, "启动应用失败");
                        }
                    }
                }
            });

            self.items.append(&button);
        }

        // 2) running 里不在 pinned 的，追加到后面
        let remaining: Vec<_> = running
            .into_iter()
            .filter(|(app_id, ..)| {
                !self.pinned.iter().any(|desktop_id| {
                    desktop_entry::find(desktop_id)
                        .map(|entry| entry.match_key() == *app_id)
                        .unwrap_or_else(|| desktop_id.trim_end_matches(".desktop") == app_id)
                })
            })
            .collect();

        if self.pinned.is_empty() && remaining.is_empty() {
            let hint = gtk::Label::new(Some("Dock · 还没有窗口"));
            hint.add_css_class("dock-empty");
            self.items.append(&hint);
            return;
        }

        let icon_theme = gtk::IconTheme::for_display(&gtk::prelude::WidgetExt::display(&self.window));

        for (app_id, ids, focused, title) in remaining {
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

/// 读 `~/.config/mojia/dock.conf`：一行一个 `.desktop` 文件名，`#` 开头是注释
pub fn read_pinned_apps() -> Vec<String> {
    let path = dock_config_path();
    let Ok(content) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    content
        .lines()
        .map(|line| line.trim())
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| line.to_string())
        .collect()
}

pub fn dock_config_path() -> PathBuf {
    let dir = std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
            PathBuf::from(home).join(".config")
        });
    dir.join("mojia").join("dock.conf")
}

#[cfg(test)]
mod tests {
    #[test]
    fn dock_config_path_uses_xdg() {
        std::env::set_var("XDG_CONFIG_HOME", "/tmp/mojia-test-config");
        let path = super::dock_config_path();
        assert!(path.ends_with("mojia/dock.conf"));
        assert!(path.starts_with("/tmp/mojia-test-config"));
    }
}
