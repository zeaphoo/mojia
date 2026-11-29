//! 顶栏 Panel：工作区指示 + 时钟 + 窗口列表。
//!
//! 用 `zwlr_layer_shell_v1` 的 top 层，独占 34px：合成器会把窗口的"工作区"
//! 缩小到面板下方（见 mojia-comp 的 `work_area()`）。

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::client::{Client, Request, Snapshot};
use crate::drives::Drives;
use crate::tray::Tray;
use crate::vitals::Vitals;

pub const PANEL_HEIGHT: i32 = 34;

pub struct Panel {
    window: gtk::Window,
    workspaces: gtk::Box,
    clock: gtk::Label,
    windows_button: gtk::MenuButton,
    windows_popover: gtk::Popover,
    window_list: gtk::Box,
    /// 必须由 Panel 保活：GTK 只持有 label，Rc 掉了定时器里的 Weak 就失效
    _vitals: Rc<Vitals>,
    /// 同上：托盘的信号订阅持有 Weak
    _tray: Rc<Tray>,
    /// 磁盘菜单（只有打开时才查 UDisks2）
    _drives: Rc<Drives>,
    client: Client,
    latest: Rc<RefCell<Snapshot>>,
}

impl Panel {
    pub fn new(app: &gtk::Application, client: Client) -> Rc<Self> {
        let window = gtk::Window::builder()
            .application(app)
            .decorated(false)
            .build();
        window.add_css_class("mojia-panel");

        window.init_layer_shell();
        window.set_namespace(Some("mojia-panel"));
        window.set_layer(Layer::Top);
        window.set_anchor(Edge::Left, true);
        window.set_anchor(Edge::Right, true);
        window.set_anchor(Edge::Top, true);
        window.set_exclusive_zone(PANEL_HEIGHT);
        // 键盘交互交给菜单；平时不抢窗口的键盘焦点
        window.set_keyboard_mode(KeyboardMode::OnDemand);

        let center = gtk::CenterBox::new();
        center.add_css_class("panel-content");

        let workspaces = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        workspaces.add_css_class("workspaces");
        workspaces.set_valign(gtk::Align::Center);

        let clock = gtk::Label::new(Some("--:--"));
        clock.add_css_class("panel-clock");
        clock.set_valign(gtk::Align::Center);

        let items = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        items.add_css_class("panel-items");
        items.set_valign(gtk::Align::Center);

        let window_list = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let windows_popover = gtk::Popover::new();
        windows_popover.set_child(Some(&window_list));

        let windows_button = gtk::MenuButton::builder()
            .icon_name("view-list-symbolic")
            .tooltip_text("窗口列表")
            .popover(&windows_popover)
            .build();
        windows_button.add_css_class("panel-button");
        windows_button.set_valign(gtk::Align::Center);

        // 面板 item：右侧从左到右依次排开
        let tray = Tray::new();
        let drives = Drives::new();
        let vitals = Vitals::new();
        items.append(tray.widget());
        items.append(vitals.widget());
        items.append(drives.widget());
        items.append(&windows_button);

        center.set_start_widget(Some(&workspaces));
        center.set_center_widget(Some(&clock));
        center.set_end_widget(Some(&items));

        window.set_child(Some(&center));

        let panel = Rc::new(Panel {
            window,
            workspaces,
            clock,
            windows_button,
            windows_popover,
            window_list,
            _vitals: vitals,
            _tray: tray,
            _drives: drives,
            client,
            latest: Rc::new(RefCell::new(Snapshot::default())),
        });

        panel.update_clock();
        Panel::install_clock_timer(&panel);
        panel
    }

    pub fn present(&self) {
        self.window.present();
    }

    /// 处理一份新的合成器状态
    pub fn update(&self, snapshot: Snapshot) {
        *self.latest.borrow_mut() = snapshot.clone();
        self.rebuild_workspaces(&snapshot);
        self.rebuild_window_list(&snapshot);
        self.windows_button
            .set_tooltip_text(Some(&format!("窗口（{}）", snapshot.windows.len())));
    }

    fn rebuild_workspaces(&self, snapshot: &Snapshot) {
        tracing::debug!(active = snapshot.workspace, count = snapshot.workspace_count, "重建工作区指示");
        while let Some(child) = self.workspaces.first_child() {
            self.workspaces.remove(&child);
        }

        for index in 0..snapshot.workspace_count.max(1) {
            let dot = gtk::Button::with_label(&format!("{}", index + 1));
            dot.add_css_class("ws-dot");
            if index == snapshot.workspace {
                dot.add_css_class("active");
            }
            // 该工作区上有窗口时给出视觉提示
            if snapshot
                .windows
                .iter()
                .any(|window| window.workspace == index)
            {
                dot.add_css_class("occupied");
            }
            dot.set_tooltip_text(Some(&format!("工作区 {}", index + 1)));
            let client = self.client.clone();
            dot.connect_clicked(move |_| {
                tracing::info!(index, "点击工作区指示");
                client.request(&Request::SwitchWorkspace { index });
            });
            self.workspaces.append(&dot);
        }
    }

    fn rebuild_window_list(&self, snapshot: &Snapshot) {
        while let Some(child) = self.window_list.first_child() {
            self.window_list.remove(&child);
        }

        let visible: Vec<_> = snapshot
            .windows
            .iter()
            .filter(|window| window.workspace == snapshot.workspace)
            .collect();

        if visible.is_empty() {
            let empty = gtk::Label::new(Some("当前工作区没有窗口"));
            empty.add_css_class("dim-label");
            self.window_list.append(&empty);
            return;
        }

        for window in visible {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            row.add_css_class("window-row");

            let title = if window.title.is_empty() {
                if window.app_id.is_empty() {
                    "未命名窗口".to_string()
                } else {
                    window.app_id.clone()
                }
            } else {
                window.title.clone()
            };

            let label = gtk::Label::new(Some(&title));
            label.set_xalign(0.0);
            label.set_hexpand(true);
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            if window.focused {
                label.add_css_class("focused");
            }
            row.append(&label);

            let activate = gtk::Button::builder()
                .label("切换")
                .css_classes(["flat", "small-button"])
                .build();
            let client = self.client.clone();
            let id = window.id;
            let popover = self.windows_popover.clone();
            activate.connect_clicked(move |_| {
                client.request(&Request::Activate { id });
                popover.popdown();
            });
            row.append(&activate);

            let close = gtk::Button::builder()
                .icon_name("window-close-symbolic")
                .css_classes(["flat", "small-button"])
                .build();
            let client = self.client.clone();
            let id = window.id;
            let popover = self.windows_popover.clone();
            close.connect_clicked(move |_| {
                client.request(&Request::Close { id });
                popover.popdown();
            });
            row.append(&close);

            self.window_list.append(&row);
        }
    }

    fn update_clock(&self) {
        let now = glib::DateTime::now_local()
            .ok()
            .and_then(|dt| dt.format("%H:%M").ok())
            .map(|s| s.to_string())
            .unwrap_or_else(|| "--:--".into());

        let date = glib::DateTime::now_local()
            .ok()
            .and_then(|dt| dt.format("%a %b %e").ok())
            .map(|s| s.to_string())
            .unwrap_or_default();

        self.clock.set_text(&format!("{date}  {now}"));
    }

    fn install_clock_timer(this: &Rc<Self>) {
        let weak = Rc::downgrade(this);
        glib::timeout_add_seconds_local(10, move || {
            match weak.upgrade() {
                Some(panel) => {
                    panel.update_clock();
                    glib::ControlFlow::Continue
                }
                None => glib::ControlFlow::Break,
            }
        });
    }
}
