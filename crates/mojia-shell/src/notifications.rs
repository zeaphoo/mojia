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
    collections::HashMap,
    rc::Rc,
    sync::atomic::{AtomicU32, Ordering},
    time::Duration,
};

use gtk::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use tracing::{debug, info, warn};
use zbus::OwnedVariant;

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
}

impl NotificationCenter {
    pub fn new(app: &gtk::Application) -> Rc<Self> {
        let window = gtk::Window::builder()
            .application(app)
            .decorated(false)
            .build();
        window.add_css_class("mojia-notifications");

        window.init_layer_shell();
        window.set_namespace(Some("mojia-notifications"));
        window.set_layer(Layer::Overlay);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_exclusive_zone(0);
        window.set_anchor(Edge::Top, true);
        window.set_anchor(Edge::Right, true);
        window.set_margin(Edge::Top, 46);
        window.set_margin(Edge::Right, 12);

        let list = gtk::Box::new(gtk::Orientation::Vertical, 8);
        list.add_css_class("notifications-list");
        window.set_child(Some(&list));
        window.present();

        Rc::new(NotificationCenter { window, list })
    }

    pub fn push(&self, notification: Notification) {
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
