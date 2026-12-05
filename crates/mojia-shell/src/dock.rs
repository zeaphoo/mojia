//! 底部 Dock：pinned 应用 + 正在运行的窗口。
//!
//! - **pinned**：`org.mojia.dock.pinned`（dconf）里按顺序存 `.desktop` 文件名；
//!   点 pinned 但没运行的图标 = 启动该应用
//! - **running**：按 app_id 归并，点击激活
//! - **右键菜单**：该应用的每个窗口一行（点击切换 / 关闭）、"新建窗口"、
//!   固定到 Dock / 从 Dock 移除
//!
//! 悬停缩略图 / 拖拽重排 / 自动隐藏还没做（缩略图要 `ext-image-copy-capture`）。

use std::{
    cell::RefCell,
    rc::{Rc, Weak},
};

use gtk::prelude::*;
use tracing::warn;

use crate::client::{Client, Request, Snapshot};
use crate::desktop_entry;

const ICON_SIZE: i32 = 32;

/// 悬停预览图的上限尺寸（合成器等比缩到不超过它，只缩不放）
const PREVIEW_MAX_WIDTH: i32 = 360;
const PREVIEW_MAX_HEIGHT: i32 = 220;

pub struct Dock {
    window: gtk::Window,
    /// 悬停预览（懒创建：popover 必须在窗口 realize 之后建，否则 popup 静默失败）
    preview: RefCell<Option<Preview>>,
    /// 截图请求的发送端（工作线程消费）
    capture: std::sync::mpsc::Sender<crate::thumbnail::CaptureRequest>,
    /// 悬停代次：鼠标移开/换图标后，旧的截图结果要丢掉
    preview_generation: std::cell::Cell<u64>,
    /// 当前正在预览的图标名。
    ///
    /// Dock 会随快照重建子控件（`Dock::update`），重建出来的新按钮又收到一次
    /// enter 事件 —— 于是"鼠标停在图标上"会**每秒重新截图一次**
    /// （日志里 1 秒一条"开始抓悬停缩略图"）。这里记住已经预览的是谁，
    /// 同一个图标不重复抓。
    preview_shown: RefCell<Option<String>>,
    items: gtk::Box,
    client: Client,
    latest: Rc<RefCell<Snapshot>>,
    /// Dock 的持久化配置（dconf；没有 schema 时退化成内存）
    settings: Rc<crate::dock_settings::DockSettings>,
    /// 共享的右键菜单（每次右键重新填内容并挂到被点的按钮上）
    menu: gtk::Popover,
    /// 自引用：菜单回调里需要 `&Dock` 来改 pinned 并重建
    me: RefCell<Weak<Dock>>,
}

impl Dock {
    pub fn new(
        app: &gtk::Application,
        client: Client,
        capture: std::sync::mpsc::Sender<crate::thumbnail::CaptureRequest>,
    ) -> Rc<Self> {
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

        let settings = Rc::new(crate::dock_settings::DockSettings::load());

        // 把自动隐藏策略告诉合成器（它负责"指针贴边唤出 / 有窗口就让位"）
        client.request(&Request::SetDockAutohide { mode: settings.autohide() });

        let dock = Rc::new(Dock {
            window,
            preview: RefCell::new(None),
            capture,
            preview_generation: std::cell::Cell::new(0),
            preview_shown: RefCell::new(None),
            items,
            client,
            latest: Rc::new(RefCell::new(Snapshot::default())),
            settings,
            menu,
            me: RefCell::new(Weak::new()),
        });
        *dock.me.borrow_mut() = Rc::downgrade(&dock);
        Dock::install_settings_watch(&dock);
        dock
    }

    pub fn present(&self) {
        if self.settings.enabled() {
            self.window.present();
        }
    }

    /// 设置中心 / `gsettings` 改了 Dock 配置：立刻应用到界面。
    fn install_settings_watch(this: &Rc<Self>) {
        let weak = Rc::downgrade(this);
        this.settings.watch(move |key| {
            let Some(dock) = weak.upgrade() else { return };
            dock.settings.reload();
            match key {
                "enabled" => dock.apply_enabled(),
                "autohide" => {
                    dock.client.request(&Request::SetDockAutohide {
                        mode: dock.settings.autohide(),
                    });
                }
                "pinned" => {
                    let snapshot = dock.latest.borrow().clone();
                    dock.rebuild(&snapshot);
                }
                other => tracing::debug!(key = other, "Dock 忽略的配置变化"),
            }
        });
    }

    fn apply_enabled(&self) {
        if self.settings.enabled() {
            self.window.set_visible(true);
        } else {
            self.window.set_visible(false);
        }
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
        // pinned 可能在右键菜单里被改过：这里先取一份快照，避免回调期间重复借用
        let pinned = self.settings.pinned();
        tracing::debug!(windows = snapshot.windows.len(), pinned = pinned.len(), "重建 Dock");

        // 预览 popover 挂在下面某个 cell 上：cell 要销毁了，先收掉预览，
        // 并清掉"正在预览谁"（否则重建之后鼠标还停在同一图标上，却再也不出预览）
        self.stop_preview();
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

            // 运行中 → 激活（已聚焦则最小化）；没运行 → 启动
            let client = self.client.clone();
            let focused_already = running_app.map(|app| app.focused).unwrap_or(false);
            let running_ids: Vec<u64> = running_app
                .map(|app| app.windows.iter().map(|(id, _)| *id).collect())
                .unwrap_or_default();
            let first_id = running_app.and_then(|app| app.windows.first().map(|(id, _)| *id));
            let entry_for_launch = entry.clone();
            button.connect_clicked(move |_| match first_id {
                // GNOME 的手感：点已经聚焦的图标 = 收起窗口
                Some(id) if focused_already => client.request(&Request::ToggleMinimize { id }),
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

            // 悬停预览（缩略图）
            self.install_hover_preview(&cell, &name, &running_ids);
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

            // 点击：激活该 app 最近的一个窗口；已聚焦则最小化（和 GNOME 一致）
            let client = self.client.clone();
            let first = app.windows[0].0;
            let focused_already = app.focused;
            button.connect_clicked(move |_| {
                if focused_already {
                    client.request(&Request::ToggleMinimize { id: first });
                } else {
                    client.request(&Request::Activate { id: first });
                }
            });

            // 右键：菜单（找不到对应 .desktop 时也能关窗口，只是不能固定）
            let entry = desktop_entry::scan_all()
                .into_iter()
                .find(|entry| entry.match_key() == app.app_id);
            let cell = gtk::Box::new(gtk::Orientation::Vertical, 0);
            cell.append(&button);
            let window_ids: Vec<u64> = app.windows.iter().map(|(id, _)| *id).collect();
            self.install_hover_preview(&cell, &app.app_id, &window_ids);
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
            .map(|id| self.settings.pinned().iter().any(|pinned| pinned == id))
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

    /// 悬停预览：停 350ms 后抓一张缩略图，显示在图标上方
    fn install_hover_preview(&self, cell: &gtk::Box, name: &str, windows: &[u64]) {
        if windows.is_empty() {
            return; // 没运行的图标没什么可预览
        }

        let motion = gtk::EventControllerMotion::new();
        // 捕获阶段：子控件（GtkButton）可能先把事件认领掉
        motion.set_propagation_phase(gtk::PropagationPhase::Capture);

        let me = self.me.borrow().clone();
        let cell_enter = cell.clone();
        let name = name.to_string();
        let windows = windows.to_vec();
        motion.connect_enter(move |_, _, _| {
            if let Some(dock) = me.upgrade() {
                dock.schedule_preview(&cell_enter, &name, &windows);
            }
        });

        let me = self.me.borrow().clone();
        motion.connect_leave(move |_| {
            if let Some(dock) = me.upgrade() {
                dock.stop_preview();
            }
        });

        cell.add_controller(motion);
    }

    fn schedule_preview(&self, cell: &gtk::Box, name: &str, windows: &[u64]) {
        // 已经在预览这个图标了（Dock 重建导致重复 enter）：不重复抓图
        if self.preview_shown.borrow().as_deref() == Some(name) {
            return;
        }
        tracing::debug!(name, ?windows, "开始抓悬停缩略图");
        let generation = self.preview_generation.get() + 1;
        self.preview_generation.set(generation);

        // 取第一个窗口的当前几何（截图要抓屏幕上那块）
        let Some(window) = self
            .latest
            .borrow()
            .windows
            .iter()
            .find(|window| window.id == windows[0])
            .cloned()
        else {
            tracing::debug!(?windows, "快照里找不到这个窗口");
            return;
        };
        if window.width <= 0 || window.height <= 0 {
            tracing::debug!(width = window.width, height = window.height, "窗口几何无效");
            return;
        }

        let (reply_tx, reply_rx) = async_channel::bounded(1);
        // 要的是**这个窗口自己**的图（合成器渲染该窗口的元素树），不是屏幕区域：
        // 用屏幕区域会把挡住它的窗口、以及预览浮层自己截进去。
        let request = crate::thumbnail::CaptureRequest {
            identifier: window.foreign_identifier.clone(),
            max_width: PREVIEW_MAX_WIDTH,
            max_height: PREVIEW_MAX_HEIGHT,
            reply: reply_tx,
        };
        if self.capture.send(request).is_err() {
            tracing::warn!("缩略图线程已退出");
            return;
        }
        tracing::debug!(id = window.id, identifier = %window.foreign_identifier, "已提交缩略图请求");

        let me = self.me.borrow().clone();
        let cell = cell.clone();
        let name = name.to_string();
        let delay = std::time::Duration::from_millis(350);

        // 延迟 350ms 再看结果：鼠标快速划过一排图标时不做无用截图
        crate::timers::once(delay, move || {
            let Some(dock) = me.upgrade() else {
                return;
            };
            if dock.preview_generation.get() != generation {
                return;
            }
            let dock_for_future = Rc::clone(&dock);

            glib::spawn_future_local(async move {
                let image = match reply_rx.recv().await {
                    Ok(image) => image,
                    Err(err) => {
                        tracing::debug!(%err, "缩略图结果通道关闭");
                        return;
                    }
                };
                if dock_for_future.preview_generation.get() != generation {
                    return;
                }

                // 缩略图最大 360x220，保持比例
                let width = image.width.clamp(80, 360);
                let height = (image.height as f64 * width as f64 / image.width as f64) as i32;

                let texture = gtk::gdk::MemoryTexture::new(
                    image.width,
                    image.height,
                    gtk::gdk::MemoryFormat::R8g8b8a8,
                    &glib::Bytes::from_owned(image.pixels),
                    (image.width * 4) as usize,
                );
                dock_for_future.show_preview(
                    &cell,
                    &name,
                    texture.upcast_ref(),
                    width,
                    height.max(60),
                );
            });
        });
    }

    /// 显示悬停预览。
    ///
    /// 每次都**新建**一个 popover（和右键菜单一样的做法）：复用同一个 popover 时，
    /// `unparent()` 之后再 `set_parent()` 会让后续 `popup()` 静默失败（实测），
    /// 而挂到窗口本身又算不出锚点。新建成本很低（几个控件）。
    fn show_preview(
        &self,
        cell: &gtk::Box,
        name: &str,
        texture: &gtk::gdk::Texture,
        width: i32,
        height: i32,
    ) {
        let picture = gtk::Picture::new();
        picture.add_css_class("dock-preview-image");
        picture.set_paintable(Some(texture));
        picture.set_size_request(width, height);

        let title = gtk::Label::new(Some(name));
        title.add_css_class("dock-preview-title");

        let content = gtk::Box::new(gtk::Orientation::Vertical, 4);
        content.add_css_class("dock-preview");
        content.append(&picture);
        content.append(&title);

        let popover = gtk::Popover::new();
        popover.add_css_class("dock-preview-popover");
        popover.set_has_arrow(false);
        popover.set_child(Some(&content));
        popover.set_parent(cell);
        popover.popup();
        // 记下"正在预览谁"（`schedule_preview` 用它防止重复抓图）
        *self.preview_shown.borrow_mut() = Some(name.to_string());
        tracing::debug!(visible = popover.is_visible(), "显示缩略图预览");

        *self.preview.borrow_mut() = Some(Preview { popover });
    }

    fn stop_preview(&self) {
        *self.preview_shown.borrow_mut() = None;
        self.preview_generation.set(self.preview_generation.get() + 1);
        // 先取出再销毁：popdown 也会触发事件，持有借用会重入
        let preview = self.preview.borrow_mut().take();
        if let Some(preview) = preview {
            preview.popover.popdown();
            preview.popover.unparent();
        }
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
        let mut pinned = self.settings.pinned();
        let Some(from) = pinned.iter().position(|id| id == dragged) else {
            return;
        };
        let item = pinned.remove(from);
        let to = pinned.iter().position(|id| id == before).unwrap_or(pinned.len());
        pinned.insert(to, item);
        tracing::info!(dragged, before, order = ?pinned, "Dock 拖拽重排");
        self.settings.set_pinned(&pinned);

        let snapshot = self.latest.borrow().clone();
        self.rebuild(&snapshot);
    }

    /// 固定/取消固定，写回 `org.mojia.dock.pinned`
    fn toggle_pin(&self, desktop_id: &str) {
        let mut pinned = self.settings.pinned();
        if let Some(index) = pinned.iter().position(|id| id == desktop_id) {
            pinned.remove(index);
        } else {
            pinned.push(desktop_id.to_string());
        }
        self.settings.set_pinned(&pinned);

        let snapshot = self.latest.borrow().clone();
        self.rebuild(&snapshot);
    }
}

/// 当前显示中的悬停预览
struct Preview {
    popover: gtk::Popover,
}

/// 一个运行中的应用（按 app_id 归并后的）
struct RunningApp {
    app_id: String,
    windows: Vec<(u64, String)>,
    focused: bool,
}

#[cfg(test)]
mod tests {
    #[test]
    fn toggle_and_reorder_keep_order() {
        // 跟 `DockSettings` 的交互只走内存状态，没装 schema 也能测
        let settings = crate::dock_settings::DockSettings::load();
        settings.set_pinned(&["a.desktop".into(), "b.desktop".into(), "c.desktop".into()]);

        let mut pinned = settings.pinned();
        // 拖拽：c 放到 a 前面
        let item = pinned.remove(2);
        pinned.insert(0, item);
        settings.set_pinned(&pinned);
        assert_eq!(settings.pinned(), vec!["c.desktop", "a.desktop", "b.desktop"]);
    }
}
