//! 顶栏 Panel：工作区指示 + 时钟 + 窗口列表。
//!
//! 用 `zwlr_layer_shell_v1` 的 top 层，独占 34px：合成器会把窗口的"工作区"
//! 缩小到面板下方（见 mojia-comp 的 `work_area()`）。

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;

use crate::client::{Client, Request, Snapshot};
use crate::drives::Drives;
use crate::notifications::{NotificationStore, StoredNotification};
use crate::tray::Tray;
use crate::vitals::Vitals;

/// 面板高度；要和合成器 `components::PANEL_HEIGHT` 以及 CSS 里的 min-height 对齐
#[allow(dead_code)]
pub const PANEL_HEIGHT: i32 = 34;

pub struct Panel {
    window: gtk::Window,
    workspaces: gtk::Box,
    /// 工作区按钮（增量更新用：数量不变就只改 class，绝不重建）
    ws_buttons: RefCell<Vec<gtk::Button>>,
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
    /// 通知中心（历史 + 勿扰）
    notification_list: gtk::Box,
    notification_popover: gtk::Popover,
    store: NotificationStore,
    /// 面板上看过的通知条数（角标 = 总数 - 看过的）
    seen: std::cell::Cell<usize>,
    client: Client,
    latest: Rc<RefCell<Snapshot>>,
    /// 时钟显示格式（读 org.gnome.desktop.interface 的 clock-* 键，见 clock.rs）
    clock_prefs: RefCell<crate::clock::ClockPrefs>,
    /// 变更信号挂在它身上，所以必须保活
    clock_settings: Option<gio::Settings>,
    /// 每秒/每 10 秒刷新的定时器；格式变化时要重新排
    clock_source: RefCell<Option<glib::SourceId>>,
}

impl Panel {
    pub fn new(
        app: &gtk::Application,
        client: Client,
        store: NotificationStore,
    ) -> Rc<Self> {
        Self::new_on(app, client, store, None)
    }

    /// 诊断用：GTK **自己**认为窗口多大、mapped 没有。
    ///
    /// 和合成器侧的 `mapped`（我们自己 bookkeeping）是两回事：
    /// 这个才代表"GTK 愿不愿意往这块 surface 上画"。
    pub fn debug_state(&self) -> (i32, i32, bool, bool) {
        (
            self.window.width(),
            self.window.height(),
            self.window.is_mapped(),
            self.window.is_visible(),
        )
    }

    /// 关掉这块面板（显示器拔掉时用）
    pub fn close(&self) {
        self.window.close();
    }

    /// 建一块**指定屏**上的面板（多输出时每块屏各一个；`None` = 主输出）。
    pub fn new_on(
        app: &gtk::Application,
        client: Client,
        store: NotificationStore,
        output: Option<&str>,
    ) -> Rc<Self> {
        // 面板 = 标题里声明角色的普通窗口，合成器负责贴顶 + 独占 34px
        let window = crate::surface::role_window_on(
            app,
            crate::surface::Role::Panel,
            "mojia-panel",
            output,
        );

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
        // ---- 通知中心：铃铛 + 未读角标 + 历史列表 + 勿扰 ----
        let notification_list = gtk::Box::new(gtk::Orientation::Vertical, 6);
        notification_list.add_css_class("notification-center-list");

        let notification_popover = gtk::Popover::new();
        notification_popover.add_css_class("notification-center");

        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let heading = gtk::Label::new(Some("通知"));
        heading.add_css_class("popover-title");
        heading.set_hexpand(true);
        heading.set_xalign(0.0);
        header.append(&heading);

        let dnd_label = gtk::Label::new(Some("勿扰"));
        dnd_label.add_css_class("dim-label");
        header.append(&dnd_label);
        let dnd_switch = gtk::Switch::new();
        dnd_switch.set_active(store.dnd());
        dnd_switch.set_valign(gtk::Align::Center);
        dnd_switch.set_tooltip_text(Some("勿扰：不再弹气泡，只记历史"));
        header.append(&dnd_switch);

        let clear = gtk::Button::from_icon_name("edit-clear-all-symbolic");
        clear.add_css_class("flat");
        clear.set_tooltip_text(Some("清空通知"));
        header.append(&clear);

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(360)
            .child(&notification_list)
            .build();

        let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
        content.append(&header);
        content.append(&scroller);
        notification_popover.set_child(Some(&content));

        let badge = gtk::Label::new(None);
        badge.add_css_class("notification-badge");
        badge.set_visible(false);
        badge.set_halign(gtk::Align::End);
        badge.set_valign(gtk::Align::Start);

        let bell = gtk::Image::from_icon_name("preferences-system-notifications-symbolic");
        let bell_overlay = gtk::Overlay::new();
        bell_overlay.set_child(Some(&bell));
        bell_overlay.add_overlay(&badge);

        let notification_button = gtk::MenuButton::builder()
            .popover(&notification_popover)
            .child(&bell_overlay)
            .tooltip_text("通知")
            .build();
        notification_button.add_css_class("panel-button");
        notification_button.set_valign(gtk::Align::Center);

        items.append(tray.widget());
        items.append(vitals.widget());
        items.append(drives.widget());
        items.append(&notification_button);
        items.append(&windows_button);

        center.set_start_widget(Some(&workspaces));
        center.set_center_widget(Some(&clock));
        center.set_end_widget(Some(&items));

        window.set_child(Some(&center));

        let clock_settings = crate::clock::settings();
        let clock_prefs = clock_settings
            .as_ref()
            .map(crate::clock::ClockPrefs::from_settings)
            .unwrap_or_default();

        let panel = Rc::new(Panel {
            window,
            workspaces,
            ws_buttons: RefCell::new(Vec::new()),
            clock,
            windows_button,
            windows_popover,
            window_list,
            _vitals: vitals,
            _tray: tray,
            _drives: drives,
            notification_list,
            notification_popover,
            store: store.clone(),
            seen: std::cell::Cell::new(0),
            client,
            latest: Rc::new(RefCell::new(Snapshot::default())),
            clock_prefs: RefCell::new(clock_prefs),
            clock_settings,
            clock_source: RefCell::new(None),
        });

        panel.update_clock();
        Panel::install_clock_settings(&panel);
        Panel::schedule_clock(&panel);
        Panel::install_notification_center(&panel, &badge, &dnd_switch, &clear);
        panel
    }

    /// 通知中心的交互与刷新
    fn install_notification_center(
        this: &Rc<Self>,
        badge: &gtk::Label,
        dnd_switch: &gtk::Switch,
        clear: &gtk::Button,
    ) {
        // 勿扰开关 ↔ store
        let store = this.store.clone();
        dnd_switch.connect_state_set(move |_, active| {
            // 写 gsettings（顶栏与设置中心同源）；没有 schema 时只改内存
            store.request_dnd(active);
            glib::Propagation::Proceed
        });

        let store = this.store.clone();
        clear.connect_clicked(move |_| store.clear());

        // 打开 popover：重建列表 + 清掉角标
        {
            let weak = Rc::downgrade(this);
            let badge = badge.clone();
            this.notification_popover.connect_show(move |_| {
                if let Some(panel) = weak.upgrade() {
                    panel.rebuild_notifications();
                    panel.seen.set(panel.store.list().len());
                    badge.set_visible(false);
                }
            });
        }

        // 历史/勿扰变化：popover 开着就立刻刷新，否则更新角标
        {
            let weak = Rc::downgrade(this);
            let badge = badge.clone();
            let dnd_switch = dnd_switch.clone();
            this.store.connect_changed(Rc::new(move || {
                let Some(panel) = weak.upgrade() else {
                    return;
                };
                // 设置中心改了 show-banners：把开关同步过来（值一样时 set_active 是空操作）
                dnd_switch.set_active(panel.store.dnd());
                if panel.notification_popover.is_visible() {
                    panel.rebuild_notifications();
                    panel.seen.set(panel.store.list().len());
                    badge.set_visible(false);
                } else {
                    panel.update_badge(&badge);
                }
            }));
        }
    }

    fn update_badge(&self, badge: &gtk::Label) {
        let total = self.store.list().len();
        let unseen = total.saturating_sub(self.seen.get());
        if unseen == 0 {
            badge.set_visible(false);
            return;
        }
        badge.set_text(&if unseen > 9 {
            "9+".to_string()
        } else {
            unseen.to_string()
        });
        badge.set_visible(true);
    }

    fn rebuild_notifications(&self) {
        while let Some(child) = self.notification_list.first_child() {
            self.notification_list.remove(&child);
        }

        let items = self.store.list();
        if items.is_empty() {
            let empty = gtk::Label::new(Some("没有通知"));
            empty.add_css_class("dim-label");
            empty.set_margin_top(12);
            empty.set_margin_bottom(12);
            self.notification_list.append(&empty);
            return;
        }

        for (index, stored) in items.iter().enumerate() {
            let card = self.notification_card(index, stored);
            self.notification_list.append(&card);
        }
    }

    fn notification_card(&self, index: usize, stored: &StoredNotification) -> gtk::Widget {
        let notification = &stored.notification;

        let card = gtk::Box::new(gtk::Orientation::Vertical, 3);
        card.add_css_class("notification-center-card");

        // 第一行：应用名 · 相对时间 · 关闭
        let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let app_name = if notification.app_name.is_empty() {
            "通知".to_string()
        } else {
            notification.app_name.clone()
        };
        let app = gtk::Label::new(Some(&app_name));
        app.add_css_class("notification-app");
        app.set_xalign(0.0);
        app.set_hexpand(true);
        top.append(&app);

        let time = gtk::Label::new(Some(&relative_time(stored.received)));
        time.add_css_class("notification-time");
        top.append(&time);

        let store = self.store.clone();
        let close = gtk::Button::from_icon_name("window-close-symbolic");
        close.add_css_class("flat");
        close.add_css_class("small-button");
        close.set_tooltip_text(Some("移除这条"));
        close.connect_clicked(move |_| store.remove(index));
        top.append(&close);

        card.append(&top);

        let summary = gtk::Label::new(Some(&notification.summary));
        summary.add_css_class("notification-summary");
        summary.set_xalign(0.0);
        summary.set_wrap(true);
        summary.set_max_width_chars(36);
        card.append(&summary);

        if !notification.body.is_empty() {
            let body = gtk::Label::new(Some(&notification.body));
            body.add_css_class("notification-body");
            body.set_xalign(0.0);
            body.set_wrap(true);
            body.set_max_width_chars(36);
            card.append(&body);
        }

        card.upcast()
    }

    pub fn present(&self) {
        self.window.present();
    }

    /// 处理一份新的合成器状态
    pub fn update(&self, snapshot: Snapshot) {
        // 快照没变就不重建：重建会销毁正在被按住的按钮（popover 因此弹不出来），
        // 也白扔掉一堆控件。Dock 同理。
        if *self.latest.borrow() == snapshot {
            return;
        }
        *self.latest.borrow_mut() = snapshot.clone();
        let started = std::time::Instant::now();
        self.rebuild_workspaces(&snapshot);
        self.rebuild_window_list(&snapshot);
        let cost = started.elapsed();
        if cost.as_millis() > 50 {
            tracing::warn!(cost_ms = cost.as_millis() as u64, "面板重建很慢（Shell 侧）");
        }
        self.windows_button
            .set_tooltip_text(Some(&format!("窗口（{}）", snapshot.windows.len())));
    }

    /// 更新工作区指示。
    ///
    /// **数量不变时只改 class，绝不重建按钮**：以前每次快照（实测 0.67 次/秒）
    /// 都把按钮全销毁重建，用户按下鼠标到松开之间只要来一次快照，这次点击就丢了
    /// ——表现就是"点工作区图标没反应，要点很多次/等好几秒"。
    fn rebuild_workspaces(&self, snapshot: &Snapshot) {
        let count = snapshot.workspace_count.max(1);
        tracing::debug!(active = snapshot.workspace, count, "更新工作区指示");

        let mut buttons = self.ws_buttons.borrow_mut();
        if buttons.len() != count {
            // 数量变了才重建（正常只有启动和设置里改工作区数时发生）
            while let Some(child) = self.workspaces.first_child() {
                self.workspaces.remove(&child);
            }
            buttons.clear();
            for index in 0..count {
                let dot = gtk::Button::with_label(&format!("{}", index + 1));
                dot.add_css_class("ws-dot");
                dot.set_tooltip_text(Some(&format!("工作区 {}", index + 1)));
                let client = self.client.clone();
                dot.connect_clicked(move |_| {
                    // 低频事件（用户一天点几次），用 info：默认日志级别下也能
                    // 用它和合成器的"切换工作区"算延迟
                    tracing::info!(index, "点击工作区指示");
                    client.request(&Request::SwitchWorkspace { index });
                });
                self.workspaces.append(&dot);
                buttons.push(dot);
            }
        }

        for (index, dot) in buttons.iter().enumerate() {
            if index == snapshot.workspace {
                dot.add_css_class("active");
            } else {
                dot.remove_css_class("active");
            }
            let occupied = snapshot
                .windows
                .iter()
                .any(|window| window.workspace == index);
            if occupied {
                dot.add_css_class("occupied");
            } else {
                dot.remove_css_class("occupied");
            }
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
        let text = match glib::DateTime::now_local() {
            Ok(now) => self.clock_prefs.borrow().render(&now),
            Err(_) => "--:--".into(),
        };
        self.clock.set_text(&text);
    }

    /// 显示秒时每秒刷一次，否则 10 秒——没必要为了一个不显示秒的钟每秒醒一次。
    fn schedule_clock(this: &Rc<Self>) {
        if let Some(source) = this.clock_source.borrow_mut().take() {
            source.remove();
        }
        let interval = if this.clock_prefs.borrow().seconds { 1 } else { 10 };
        let weak = Rc::downgrade(this);
        let source = glib::timeout_add_seconds_local(interval, move || match weak.upgrade() {
            Some(panel) => {
                crate::diag::phase("clock");
                crate::diag::note_clock();
                panel.update_clock();
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
        *this.clock_source.borrow_mut() = Some(source);
    }

    /// 设置中心改完 `clock-*` 键，dconf 把变更送到这里：重新读 + 重新排定时器。
    fn install_clock_settings(this: &Rc<Self>) {
        let Some(settings) = this.clock_settings.clone() else { return };
        let weak = Rc::downgrade(this);
        settings.connect_changed(None::<&str>, move |settings, key| {
            // 这个 schema 里还有一堆别的键（字体/主题），别为它们重排定时器
            if !matches!(
                key,
                "clock-format" | "clock-show-seconds" | "clock-show-date" | "clock-show-weekday"
            ) {
                return;
            }
            let Some(panel) = weak.upgrade() else { return };
            *panel.clock_prefs.borrow_mut() = crate::clock::ClockPrefs::from_settings(settings);
            panel.update_clock();
            Panel::schedule_clock(&panel);
        });
    }
}

/// "刚刚 / 3 分钟前 / 14:05"
fn relative_time(received: i64) -> String {
    let now = glib::DateTime::now_local().map(|dt| dt.to_unix()).unwrap_or(0);
    let delta = now - received;
    match delta {
        d if d < 60 => "刚刚".to_string(),
        d if d < 3600 => format!("{} 分钟前", d / 60),
        d if d < 6 * 3600 => format!("{} 小时前", d / 3600),
        _ => glib::DateTime::from_unix_local(received)
            .ok()
            .and_then(|dt| dt.format("%H:%M").ok())
            .map(|s| s.to_string())
            .unwrap_or_default(),
    }
}
