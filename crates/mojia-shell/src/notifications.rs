//! 通知守护（`org.freedesktop.Notifications`）+ 通知气泡 UI。
//!
//! 对应 GNOME 的 notification daemon。几乎所有应用（浏览器、聊天软件、
//! `notify-send`、portal）都走这条 D-Bus 接口，是会话里最"必须"的组件之一。
//!
//! 结构：
//! - D-Bus 服务跑在独立线程的 tokio runtime 里（zbus），收到通知就通过
//!   `async_channel` 丢给 GTK 主线程
//! - UI 是 overlay 层的一个 layer surface：右上角竖排气泡，5 秒自动消失，点一下立即关

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Arc,
    },
    time::Duration,
};

use gtk::prelude::*;
use gtk::gio;
use tracing::{debug, info, warn};
use zbus::OwnedVariant;

/// `gio::Settings::new` 在 schema 缺失时会 abort 进程，所以先 lookup。
fn open_schema(schema_id: &str) -> Option<gio::Settings> {
    let schema = gio::SettingsSchemaSource::default()?.lookup(schema_id, true)?;
    Some(gio::Settings::new_full(&schema, None::<&gio::SettingsBackend>, None))
}

/// 通知历史里的一條（带到达时间）
#[derive(Debug, Clone)]
pub struct StoredNotification {
    pub notification: Notification,
    /// 到达时间（unix 秒），通知中心显示"3 分钟前"
    pub received: i64,
}

/// 历史变化时的回调（面板更新角标/列表）
type ChangeListener = Rc<dyn Fn()>;

/// 通知的历史 + 勿扰状态。
///
/// 全部在 GTK 主线程上使用（`Rc<RefCell<_>>`），D-Bus 线程只碰 `dnd: AtomicBool`。
#[derive(Clone)]
pub struct NotificationStore {
    history: Rc<RefCell<Vec<StoredNotification>>>,
    listeners: Rc<RefCell<Vec<ChangeListener>>>,
    dnd: Arc<AtomicBool>,
    /// 历史上限：超过就丢最旧的（防止挂着几天把内存吃掉）
    limit: Cell<usize>,
    /// 勿扰的真源（`show-banners`）。没有 schema 时是 `None`，UI 退化成只改内存。
    banners: RefCell<Option<gio::Settings>>,
    /// 历史条数的真源（`org.mojia.shell notifications-retention`）。
    retention: RefCell<Option<gio::Settings>>,
}

impl NotificationStore {
    pub fn new() -> Self {
        NotificationStore {
            history: Rc::new(RefCell::new(Vec::new())),
            listeners: Rc::new(RefCell::new(Vec::new())),
            dnd: Arc::new(AtomicBool::new(false)),
            limit: Cell::new(100),
            banners: RefCell::new(None),
            retention: RefCell::new(None),
        }
    }

    pub fn dnd(&self) -> bool {
        self.dnd.load(Ordering::Relaxed)
    }

    pub fn set_dnd(&self, enabled: bool) {
        if self.dnd.load(Ordering::Relaxed) == enabled {
            return;
        }
        self.dnd.store(enabled, Ordering::Relaxed);
        tracing::info!(enabled, "勿扰模式");
        self.notify();
    }

    /// 勿扰开关的**唯一写入口**：有 gsettings 就写它（顶栏和设置中心同源），
    /// 写完立刻更新内存，不依赖 D-Bus 回环（改了没反应是最糟的体验）。
    pub fn request_dnd(&self, enabled: bool) {
        if let Some(settings) = self.banners.borrow().as_ref() {
            if let Err(err) = settings.set_boolean("show-banners", !enabled) {
                warn!(%err, "写 show-banners 失败");
            }
        }
        self.set_dnd(enabled);
    }

    /// 历史上限（设置中心的「保留条数」）。改小要立刻裁剪。
    pub fn set_limit(&self, limit: usize) {
        let limit = limit.clamp(1, 1000);
        if self.limit.get() == limit {
            return;
        }
        self.limit.set(limit);
        let mut history = self.history.borrow_mut();
        while history.len() > limit {
            history.remove(0);
        }
        drop(history);
        self.notify();
    }

    /// 把勿扰/保留条数接到 dconf 上（会话启动时调一次）。
    pub fn install_settings(&self) {
        // 勿扰：show-banners 关掉 = 勿扰
        if let Some(settings) = open_schema("org.gnome.desktop.notifications") {
            if settings.settings_schema().map(|schema| schema.has_key("show-banners")).unwrap_or(false) {
                self.set_dnd(!settings.boolean("show-banners"));
                let store = self.clone();
                settings.connect_changed(Some("show-banners"), move |settings, _| {
                    store.set_dnd(!settings.boolean("show-banners"));
                });
                *self.banners.borrow_mut() = Some(settings);
            }
        }

        // 历史条数
        if let Some(settings) = open_schema("org.mojia.shell") {
            if settings
                .settings_schema()
                .map(|schema| schema.has_key("notifications-retention"))
                .unwrap_or(false)
            {
                self.set_limit(settings.int("notifications-retention").max(1) as usize);
                let store = self.clone();
                settings.connect_changed(Some("notifications-retention"), move |settings, _| {
                    store.set_limit(settings.int("notifications-retention").max(1) as usize);
                });
                *self.retention.borrow_mut() = Some(settings);
            }
        }
    }

    pub fn push(&self, notification: Notification) {
        let received = glib::DateTime::now_local()
            .map(|dt| dt.to_unix())
            .unwrap_or(0);
        {
            let mut history = self.history.borrow_mut();
            history.push(StoredNotification {
                notification,
                received,
            });
            while history.len() > self.limit.get() {
                history.remove(0);
            }
        }
        self.notify();
    }

    /// 最新的在前
    pub fn list(&self) -> Vec<StoredNotification> {
        let mut items = self.history.borrow().clone();
        items.reverse();
        items
    }

    pub fn clear(&self) {
        self.history.borrow_mut().clear();
        self.notify();
    }

    pub fn remove(&self, index_from_newest: usize) {
        let len = self.history.borrow().len();
        if index_from_newest < len {
            self.history.borrow_mut().remove(len - 1 - index_from_newest);
            self.notify();
        }
    }

    /// 注册"历史/勿扰变了"的回调（面板更新角标用）
    pub fn connect_changed(&self, callback: ChangeListener) {
        self.listeners.borrow_mut().push(callback);
    }

    fn notify(&self) {
        for listener in self.listeners.borrow().iter() {
            listener();
        }
    }
}

impl Default for NotificationStore {
    fn default() -> Self {
        Self::new()
    }
}

/// 一条通知（UI 需要的字段）
#[derive(Debug, Clone)]
pub struct Notification {
    /// D-Bus 通知 id（将来做"替换同 id 通知"/通知中心历史要用）
    #[allow(dead_code)]
    pub id: u32,
    pub app_name: String,
    pub summary: String,
    pub body: String,
    pub app_icon: String,
    /// 毫秒；-1 用默认，0 表示不自动消失
    pub expire_timeout: i32,
}

const DEFAULT_TIMEOUT_MS: i32 = 5000;

struct NotificationService {
    sender: async_channel::Sender<Notification>,
    next_id: AtomicU32,
}

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl NotificationService {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: String,
        _replaces_id: u32,
        app_icon: String,
        summary: String,
        body: String,
        _actions: Vec<String>,
        _hints: HashMap<String, OwnedVariant>,
        expire_timeout: i32,
    ) -> u32 {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst).max(1);
        let notification = Notification {
            id,
            app_name,
            summary,
            body,
            app_icon,
            expire_timeout,
        };
        debug!(id, summary = %notification.summary, "收到通知");
        let _ = self.sender.send_blocking(notification);
        id
    }

    fn close_notification(&self, _id: u32) {}

    fn get_capabilities(&self) -> Vec<String> {
        vec!["body".into(), "body-markup".into(), "icon-static".into()]
    }

    fn get_server_information(&self) -> (String, String, String, String) {
        (
            "mojia".to_string(),
            "Mojia".to_string(),
            env!("CARGO_PKG_VERSION").to_string(),
            "1.2".to_string(),
        )
    }
}

/// 启动 D-Bus 服务，返回通知接收端（供 GTK 主线程消费）
pub fn spawn_service() -> async_channel::Receiver<Notification> {
    let (sender, receiver) = async_channel::unbounded();
    let service = NotificationService {
        sender,
        next_id: AtomicU32::new(1),
    };

    std::thread::Builder::new()
        .name("mojia-notifications".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(err) => {
                    warn!(%err, "创建通知服务的 runtime 失败");
                    return;
                }
            };

            runtime.block_on(async move {
                let connection = zbus::connection::Builder::session()
                    .name("org.freedesktop.Notifications")
                    .serve_at("/org/freedesktop/Notifications", service)
                    .build()
                    .await;

                match connection {
                    Ok(_connection) => {
                        info!("通知服务已就绪：org.freedesktop.Notifications");
                        // 连接要一直活着，所以这里挂起
                        std::future::pending::<()>().await;
                    }
                    Err(err) => {
                        // 会话里已经有别的通知守护（例如宿主 GNOME）时会失败
                        info!(%err, "占用 org.freedesktop.Notifications 失败（可能已有守护）");
                    }
                }
            });
        })
        .ok();

    receiver
}

/// 通知气泡 UI
pub struct NotificationCenter {
    window: gtk::Window,
    list: gtk::Box,
    store: NotificationStore,
}

impl NotificationCenter {
    pub fn new(app: &gtk::Application, store: NotificationStore) -> Rc<Self> {
        // 通知 = 右上角覆盖层（合成器负责定位）
        let window = crate::surface::role_window(
            app,
            crate::surface::Role::Notifications,
            "mojia-notifications",
        );

        let list = gtk::Box::new(gtk::Orientation::Vertical, 8);
        list.add_css_class("notifications-list");
        window.set_child(Some(&list));
        window.present();

        Rc::new(NotificationCenter {
            window,
            list,
            store,
        })
    }

    /// 新通知：**先进历史**，然后（非勿扰时）弹气泡
    pub fn push(&self, notification: Notification) {
        self.store.push(notification.clone());
        if self.store.dnd() {
            tracing::debug!("勿扰模式：只记历史，不弹气泡");
            return;
        }
        self.push_bubble(notification);
    }

    fn push_bubble(&self, notification: Notification) {
        let card = gtk::Box::new(gtk::Orientation::Vertical, 4);
        card.add_css_class("notification-card");
        card.set_size_request(280, -1);

        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        if !notification.app_icon.is_empty() {
            let image = gtk::Image::from_icon_name(&notification.app_icon);
            image.set_pixel_size(16);
            header.append(&image);
        }
        let app = gtk::Label::new(Some(if notification.app_name.is_empty() {
            "通知"
        } else {
            &notification.app_name
        }));
        app.add_css_class("notification-app");
        app.set_xalign(0.0);
        header.append(&app);
        card.append(&header);

        let summary = gtk::Label::new(Some(&notification.summary));
        summary.add_css_class("notification-summary");
        summary.set_xalign(0.0);
        summary.set_wrap(true);
        card.append(&summary);

        if !notification.body.is_empty() {
            let body = gtk::Label::new(Some(&notification.body));
            body.add_css_class("notification-body");
            body.set_xalign(0.0);
            body.set_wrap(true);
            body.set_max_width_chars(40);
            card.append(&body);
        }

        // 点一下立即关掉
        let gesture = gtk::GestureClick::new();
        let card_weak = card.downgrade();
        let list_weak = self.list.downgrade();
        gesture.connect_released(move |_, _, _, _| {
            if let (Some(card), Some(list)) = (card_weak.upgrade(), list_weak.upgrade()) {
                list.remove(&card);
            }
        });
        card.add_controller(gesture);

        self.list.append(&card);
        self.window.present();

        // 自动消失
        let timeout = match notification.expire_timeout {
            -1 => DEFAULT_TIMEOUT_MS,
            0 => return, // 永不超时，等用户点
            value => value,
        };
        let card_weak = card.downgrade();
        let list_weak = self.list.downgrade();
        glib::timeout_add_local(Duration::from_millis(timeout.max(1000) as u64), move || {
            if let (Some(card), Some(list)) = (card_weak.upgrade(), list_weak.upgrade()) {
                list.remove(&card);
            }
            glib::ControlFlow::Break
        });
    }
}
