//! 底部 Dock：pinned 应用 + 正在运行的窗口。
//!
//! - **pinned**：`~/.config/mojia/dock.conf` 里一行一个 `.desktop` 文件名；
//!   点 pinned 但没运行的图标 = 启动该应用
//! - **running**：按 app_id 归并，点击激活
//! - **右键菜单**：该应用的每个窗口一行（点击切换 / 关闭）、"新建窗口"、
//!   固定到 Dock / 从 Dock 移除
//!
//! 悬停缩略图 / 拖拽重排 / 自动隐藏还没做（缩略图要 `ext-image-copy-capture`）。

use std::{
    cell::RefCell,
    path::PathBuf,
    rc::{Rc, Weak},
};

use gtk::prelude::*;
use tracing::warn;

use crate::client::{Client, Request, Snapshot};
use crate::desktop_entry;

const ICON_SIZE: i32 = 32;

pub struct Dock {
    window: gtk::Window,
    items: gtk::Box,
    client: Client,
    latest: Rc<RefCell<Snapshot>>,
    /// pinned 的 .desktop 文件名
    pinned: RefCell<Vec<String>>,
    /// 共享的右键菜单（每次右键重新填内容并挂到被点的按钮上）
    menu: gtk::Popover,
    /// 自引用：菜单回调里需要 `&Dock` 来改 pinned 并重建
    me: RefCell<Weak<Dock>>,
}

impl Dock {
    pub fn new(app: &gtk::Application, client: Client) -> Rc<Self> {
        // Dock = 自然尺寸的普通窗口，合成器负责底部居中 + 按高度独占
        let window = crate::surface::role_window(app, crate::surface::Role::Dock, "mojia-dock");

        let items = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        items.add_css_class("dock-items");
        items.set_halign(gtk::Align::Center);
        items.set_valign(gtk::Align::Center);
        window.set_child(Some(&items));

        let menu = gtk::Popover::new();
        menu.add_css_class("dock-menu");
        menu.set_has_arrow(false);

        // 把自动隐藏策略告诉合成器（它负责"指针贴边唤出 / 有窗口就让位"）
        client.request(&Request::SetDockAutohide {
            mode: read_dock_autohide(),
        });

        let dock = Rc::new(Dock {
            window,
            items,
            client,
            latest: Rc::new(RefCell::new(Snapshot::default())),
            pinned: RefCell::new(read_pinned_apps()),
            menu,
            me: RefCell::new(Weak::new()),
        });
        *dock.me.borrow_mut() = Rc::downgrade(&dock);
        dock
    }

    pub fn present(&self) {
        self.window.present();
    }

    pub fn update(&self, snapshot: Snapshot) {
        // 快照没变就不重建：重建会销毁并重建所有图标按钮，
        // 指针正按在其中一个上时会把点击序列打断（右键菜单因此不弹）。
        if *self.latest.borrow() == snapshot {
            return;
        }
        *self.latest.borrow_mut() = snapshot.clone();
        self.rebuild(&snapshot);
    }

    fn rebuild(&self, snapshot: &Snapshot) {
        // pinned 可能在右键菜单里被改过：这里先克隆一份，避免回调期间重复借用
        let pinned = self.pinned.borrow().clone();
        tracing::debug!(windows = snapshot.windows.len(), pinned = pinned.len(), "重建 Dock");

        while let Some(child) = self.items.first_child() {
            self.items.remove(&child);
        }
        // 菜单可能正挂在某个被移除的按钮上
        self.menu.unparent();

        // 按 app_id 归并（同一个 app 的多个窗口合成一个图标）
        let mut running: Vec<RunningApp> = Vec::new();
        for window in &snapshot.windows {
            let key = if window.app_id.is_empty() {
                format!("mojia-window-{}", window.id)
            } else {
                window.app_id.clone()
            };
            match running.iter_mut().find(|app| app.app_id == key) {
                Some(app) => {
                    app.windows.push((window.id, window.title.clone()));
                    app.focused |= window.focused;
                }
                None => running.push(RunningApp {
                    app_id: key,
                    windows: vec![(window.id, window.title.clone())],
                    focused: window.focused,
                }),
            }
        }

        // 1) pinned：即使没运行也要显示，点了直接启动
        for desktop_id in &pinned {
            let entry = desktop_entry::find(desktop_id);
            let app_id = entry
                .as_ref()
                .map(|entry| entry.match_key())
                .unwrap_or_else(|| desktop_id.trim_end_matches(".desktop").to_string());
            let running_app = running.iter().find(|app| app.app_id == app_id);

            let button = self.icon_button();
            button.add_css_class("pinned");
            if running_app.is_some() {
                button.add_css_class("running");
            }
            if running_app.map(|app| app.focused).unwrap_or(false) {
                button.add_css_class("focused");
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
            let first_id = running_app.and_then(|app| app.windows.first().map(|(id, _)| *id));
            let entry_for_launch = entry.clone();
            button.connect_clicked(move |_| match first_id {
                Some(id) => client.request(&Request::Activate { id }),
                None => {
                    if let Some(entry) = entry_for_launch.as_ref() {
                        if let Err(err) = entry.launch() {
                            warn!(%err, "启动应用失败");
                        }
                    }
                }
            });

            // 右键菜单：手势要挂在**外层容器**上 —— GtkButton 自己的点击手势会在
            // 同一捕获阶段先认领事件，挂在按钮上的右键手势收不到（实测）。
            let cell = gtk::Box::new(gtk::Orientation::Vertical, 0);
            cell.append(&button);
            self.install_context_menu(
                &cell,
                &name,
                Some(desktop_id.as_str()),
                entry.as_ref(),
                running_app.map(|app| app.windows.clone()).unwrap_or_default(),
            );

            // 拖拽重排（只有 pinned 项可重排）
            self.install_reorder_drag(&cell, desktop_id);
            self.items.append(&cell);
        }

        // 2) running 里不在 pinned 的，追加到后面
        let remaining: Vec<RunningApp> = running
            .into_iter()
            .filter(|app| {
                !pinned.iter().any(|desktop_id| {
                    desktop_entry::find(desktop_id)
                        .map(|entry| entry.match_key() == app.app_id)
                        .unwrap_or_else(|| desktop_id.trim_end_matches(".desktop") == app.app_id)
                })
            })
            .collect();

        if pinned.is_empty() && remaining.is_empty() {
            let hint = gtk::Label::new(Some("Dock · 还没有窗口"));
            hint.add_css_class("dock-empty");
            self.items.append(&hint);
            return;
        }

        let icon_theme = gtk::IconTheme::for_display(&gtk::prelude::WidgetExt::display(&self.window));

        for app in remaining {
            let button = self.icon_button();
            if app.focused {
                button.add_css_class("focused");
            }

            let icon_name = if icon_theme.has_icon(&app.app_id) {
                app.app_id.clone()
            } else {
                "application-x-executable-symbolic".to_string()
            };
            let image = gtk::Image::from_icon_name(&icon_name);
            image.set_pixel_size(ICON_SIZE);
            button.set_child(Some(&image));

            let title = app
                .windows
                .first()
                .map(|(_, title)| title.clone())
                .unwrap_or_default();
            let tooltip = if title.is_empty() {
                app.app_id.clone()
            } else {
                format!("{title} — {}", app.app_id)
            };
            button.set_tooltip_text(Some(&tooltip));

            // 点击：激活该 app 最近的一个窗口
            let client = self.client.clone();
            let first = app.windows[0].0;
            button.connect_clicked(move |_| {
                client.request(&Request::Activate { id: first });
            });

            // 右键：菜单（找不到对应 .desktop 时也能关窗口，只是不能固定）
            let entry = desktop_entry::scan_all()
                .into_iter()
                .find(|entry| entry.match_key() == app.app_id);
            let cell = gtk::Box::new(gtk::Orientation::Vertical, 0);
            cell.append(&button);
            self.install_context_menu(
                &cell,
                &app.app_id,
                entry.as_ref().map(|entry| entry.id.as_str()),
                entry.as_ref(),
                app.windows.clone(),
            );

            self.items.append(&cell);
        }
    }

    fn icon_button(&self) -> gtk::Button {
        let button = gtk::Button::new();
        button.add_css_class("dock-item");
        button
    }

    /// 给一个 Dock 图标装上右键菜单
    fn install_context_menu(
        &self,
        cell: &gtk::Box,
        name: &str,
        desktop_id: Option<&str>,
        entry: Option<&desktop_entry::DesktopEntry>,
        windows: Vec<(u64, String)>,
    ) {
        let gesture = gtk::GestureClick::new();
        gesture.set_button(3);
        // 捕获阶段：GtkButton 自己的点击手势会把按钮事件"认领"掉，
        // 挂在气泡阶段的右键手势永远等不到（同一个坑：概览的 Esc）。
        gesture.set_propagation_phase(gtk::PropagationPhase::Capture);

        let me = self.me.borrow().clone();
        let client = self.client.clone();
        let menu = self.menu.clone();
        let menu_button = cell.clone();
        let name = name.to_string();
        let desktop_id = desktop_id.map(|id| id.to_string());
        let is_pinned = desktop_id
            .as_ref()
            .map(|id| self.pinned.borrow().iter().any(|pinned| pinned == id))
            .unwrap_or(false);
        let entry = entry.cloned();
        let windows_label: Vec<(u64, String)> = windows.clone();

        gesture.connect_pressed(move |_, _, _, _| {
            tracing::debug!("Dock 右键菜单");
            let content = gtk::Box::new(gtk::Orientation::Vertical, 2);
            content.add_css_class("dock-menu-content");

            let heading = gtk::Label::new(Some(&name));
            heading.add_css_class("dock-menu-title");
            heading.set_xalign(0.0);
            content.append(&heading);

            // 每个窗口一行：点击切换，右边的 × 关闭
            for (id, title) in &windows_label {
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
                row.add_css_class("dock-menu-row");

                let label = gtk::Label::new(Some(if title.is_empty() {
                    "未命名窗口"
                } else {
                    title.as_str()
                }));
                label.set_ellipsize(gtk::pango::EllipsizeMode::End);
                label.set_max_width_chars(28);
                label.set_xalign(0.0);
                label.set_hexpand(true);
                row.append(&label);

                let close = gtk::Button::from_icon_name("window-close-symbolic");
                close.add_css_class("flat");
                close.add_css_class("small-button");
                close.set_tooltip_text(Some("关闭窗口"));
                let client_close = client.clone();
                let menu_close = menu.clone();
                let window_id = *id;
                close.connect_clicked(move |_| {
                    client_close.request(&Request::Close { id: window_id });
                    menu_close.popdown();
                });
                row.append(&close);

                let activate = gtk::Button::new();
                activate.add_css_class("flat");
                activate.add_css_class("dock-menu-item");
                activate.set_child(Some(&row));
                let client_activate = client.clone();
                let menu_activate = menu.clone();
                let window_id = *id;
                activate.connect_clicked(move |_| {
                    client_activate.request(&Request::Activate { id: window_id });
                    menu_activate.popdown();
                });
                content.append(&activate);
            }

            if windows_label.is_empty() {
                let hint = gtk::Label::new(Some("没有打开的窗口"));
                hint.add_css_class("dim-label");
                hint.set_xalign(0.0);
                content.append(&hint);
            }

            // 新建窗口
            if let Some(entry) = entry.as_ref() {
                let new_window = gtk::Button::with_label("新建窗口");
                new_window.add_css_class("flat");
                new_window.add_css_class("dock-menu-item");
                let entry = entry.clone();
                new_window.connect_clicked(move |_| {
                    if let Err(err) = entry.launch() {
                        warn!(%err, "启动新窗口失败");
                    }
                });
                content.append(&new_window);
            }

            // 固定 / 取消固定
            if let Some(desktop_id) = desktop_id.clone() {
                let toggle = gtk::Button::with_label(if is_pinned {
                    "从 Dock 移除"
                } else {
                    "固定到 Dock"
                });
                toggle.add_css_class("flat");
                toggle.add_css_class("dock-menu-item");
                let me_toggle = me.clone();
                let menu_toggle = menu.clone();
                toggle.connect_clicked(move |_| {
                    if let Some(dock) = me_toggle.upgrade() {
                        dock.toggle_pin(&desktop_id);
                    }
                    menu_toggle.popdown();
                });
                content.append(&toggle);
            }

            menu.set_parent(&menu_button);
            menu.set_child(Some(&content));
            menu.popup();
        });

        cell.add_controller(gesture);
    }

    /// 给 pinned 图标装"拖拽重排"：把 A 拖到 B 上 = A 插到 B 前面
    fn install_reorder_drag(&self, cell: &gtk::Box, desktop_id: &str) {
        let source = gtk::DragSource::new();
        source.set_actions(gtk::gdk::DragAction::MOVE);
        let id = desktop_id.to_string();
        let prepare_id = id.clone();
        source.connect_prepare(move |_, _, _| {
            tracing::debug!(id = %prepare_id, "Dock 拖拽开始");
            Some(gtk::gdk::ContentProvider::for_value(&id.to_value()))
        });
        cell.add_controller(source);

        let target = gtk::DropTarget::new(glib::Type::STRING, gtk::gdk::DragAction::MOVE);
        let me = self.me.borrow().clone();
        let drop_id = desktop_id.to_string();
        target.connect_drop(move |_, value, _, _| {
            let Ok(dragged) = value.get::<String>() else {
                return false;
            };
            if dragged == drop_id {
                return false;
            }
            let Some(dock) = me.upgrade() else {
                return false;
            };
            dock.reorder_pinned(&dragged, &drop_id);
            true
        });
        cell.add_controller(target);
    }

    /// 把 `dragged` 移动到 `before` 之前，并写回配置
    fn reorder_pinned(&self, dragged: &str, before: &str) {
        {
            let mut pinned = self.pinned.borrow_mut();
            let Some(from) = pinned.iter().position(|id| id == dragged) else {
                return;
            };
            let item = pinned.remove(from);
            let to = pinned
                .iter()
                .position(|id| id == before)
                .unwrap_or(pinned.len());
            pinned.insert(to, item);
            tracing::info!(dragged, before, order = ?pinned, "Dock 拖拽重排");
            if let Err(err) = write_pinned_apps(&pinned) {
                warn!(%err, "写入 dock.conf 失败（本次改动只在内存里生效）");
            }
        }
        let snapshot = self.latest.borrow().clone();
        self.rebuild(&snapshot);
    }

    /// 固定/取消固定，并写回 `dock.conf`
    fn toggle_pin(&self, desktop_id: &str) {
        {
            let mut pinned = self.pinned.borrow_mut();
            if let Some(index) = pinned.iter().position(|id| id == desktop_id) {
                pinned.remove(index);
            } else {
                pinned.push(desktop_id.to_string());
            }
            if let Err(err) = write_pinned_apps(&pinned) {
                warn!(%err, "写入 dock.conf 失败（本次改动只在内存里生效）");
            }
        }
        let snapshot = self.latest.borrow().clone();
        self.rebuild(&snapshot);
    }
}

/// 一个运行中的应用（按 app_id 归并后的）
struct RunningApp {
    app_id: String,
    windows: Vec<(u64, String)>,
    focused: bool,
}

/// 读 `~/.config/mojia/dock.conf`。
///
/// 格式：一行一个 `.desktop` 文件名（pinned 项），`#` 开头是注释；
/// 另有 `key=value` 形式的设置行，目前支持 `autohide=never|intelligent|always`。
pub fn read_pinned_apps() -> Vec<String> {
    read_dock_conf().0
}

/// 读 Dock 自动隐藏策略（默认 intelligent，和 Ubuntu Dock 一样）
pub fn read_dock_autohide() -> String {
    read_dock_conf().1
}

fn read_dock_conf() -> (Vec<String>, String) {
    let path = dock_config_path();
    let mut pinned = Vec::new();
    let mut autohide = "intelligent".to_string();

    let Ok(content) = std::fs::read_to_string(&path) else {
        return (pinned, autohide);
    };

    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            if key.trim() == "autohide" {
                autohide = value.trim().to_string();
            }
            continue;
        }
        pinned.push(line.to_string());
    }
    (pinned, autohide)
}

/// 写回 `dock.conf`（保留一行注释当说明）
pub fn write_pinned_apps(pinned: &[String]) -> std::io::Result<()> {
    let path = dock_config_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let autohide = read_dock_autohide();
    let mut content = String::from(
        "# Mojia Dock 配置：一行一个 .desktop 文件名（固定应用）；autohide=never|intelligent|always\n",
    );
    content.push_str(&format!("autohide={autohide}\n"));
    for id in pinned {
        content.push_str(id);
        content.push('\n');
    }
    std::fs::write(path, content)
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

    #[test]
    fn write_then_read_pinned_roundtrip() {
        std::env::set_var("XDG_CONFIG_HOME", "/tmp/mojia-test-dock");
        let pinned = vec!["a.desktop".to_string(), "b.desktop".to_string()];
        super::write_pinned_apps(&pinned).expect("写入失败");
        assert_eq!(super::read_pinned_apps(), pinned);
    }
}
