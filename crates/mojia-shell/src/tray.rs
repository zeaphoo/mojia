//! 托盘宿主（StatusNotifierItem / AppIndicator）。
//!
//! 对应 GNOME 的 "Ubuntu AppIndicators" 扩展——只不过我们是内建的。
//!
//! 协议有两半：
//! - **Watcher**（`org.kde.StatusNotifierWatcher`，全局唯一，通常是桌面 shell 自己提供）
//! - **Item**（`org.kde.StatusNotifierItem`，每个托盘应用一个，在 `/StatusNotifierItem`）
//! - **Host**（我们）：向 watcher 注册自己，然后订阅 item 注册/注销事件并读取属性
//!
//! 本模块目前只做 **Host**：如果会话里已经有 watcher（例如在 GNOME 里嵌套运行），
//! 我们连上去就能把宿主的托盘图标显示在自己的面板上；没有 watcher 时留空
//! （未来由 mojia 自己提供 watcher，见 docs/08）。

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use gtk::prelude::*;
use gtk::{gio, glib};
use tracing::{debug, warn};

const WATCHER_NAME: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const WATCHER_IFACE: &str = "org.kde.StatusNotifierWatcher";
const ITEM_IFACE: &str = "org.kde.StatusNotifierItem";
const DEFAULT_ITEM_PATH: &str = "/StatusNotifierItem";

/// 一个托盘项在总线上的位置
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemAddress {
    pub bus_name: String,
    pub object_path: String,
}

/// 解析 watcher 报告的一条 item 名字。
///
/// 两种风格并存：
/// - KDE：`org.kde.StatusNotifierItem-<pid>-<n>`（对象路径是 `/StatusNotifierItem`）
/// - Ayatana：`:1.102@/org/ayatana/NotificationItem/Nutstore`（`@` 后面是对象路径）
pub fn parse_item_address(raw: &str) -> ItemAddress {
    match raw.split_once('@') {
        Some((bus_name, path)) if !path.is_empty() => ItemAddress {
            bus_name: bus_name.to_string(),
            object_path: path.to_string(),
        },
        _ => ItemAddress {
            bus_name: raw.to_string(),
            object_path: DEFAULT_ITEM_PATH.to_string(),
        },
    }
}

struct TrayEntry {
    button: gtk::Button,
}

pub struct Tray {
    container: gtk::Box,
    connection: Option<gio::DBusConnection>,
    entries: Rc<RefCell<Vec<TrayEntry>>>,
    /// `SignalSubscription` 一旦 drop 就退订，必须保活
    _subscriptions: RefCell<Vec<gio::SignalSubscription>>,
}


/// 托盘里所有同步 D-Bus 调用都走这里。
///
/// 为什么：这些都是**在 GTK 主线程上**跑的同步调用，服务没响应就会把整个界面按住
/// （用户反馈"点右上角图标反应很慢"）。GLib 默认超时是 25 秒，以前这里写 1000~2000ms；
/// 现在统一压到 500ms，并且超过 120ms 就 warn —— 到底是哪个服务在拖，一眼能看到。
fn call_timed(
    connection: &gio::DBusConnection,
    bus_name: &str,
    object_path: &str,
    interface: &str,
    method: &str,
    parameters: Option<&glib::Variant>,
) -> Result<glib::Variant, glib::Error> {
    let started = std::time::Instant::now();
    let result = connection.call_sync(
        Some(bus_name),
        object_path,
        interface,
        method,
        parameters,
        None,
        gio::DBusCallFlags::NONE,
        500,
        None::<&gio::Cancellable>,
    );
    let elapsed = started.elapsed();
    if elapsed.as_millis() > 120 {
        warn!(
            bus_name,
            method,
            elapsed_ms = elapsed.as_millis(),
            "托盘 D-Bus 调用很慢（阻塞了 UI 线程）"
        );
    }
    result
}

impl Tray {
    pub fn new() -> Rc<Self> {
        let container = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        container.add_css_class("tray");
        container.set_valign(gtk::Align::Center);

        let tray = Rc::new(Tray {
            container,
            connection: gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok(),
            entries: Rc::new(RefCell::new(Vec::new())),
            _subscriptions: RefCell::new(Vec::new()),
        });

        match tray.connection.clone() {
            Some(connection) => {
                tray.announce_as_host(&connection);
                Self::subscribe(&tray, &connection);
                tray.refresh();
            }
            None => warn!("拿不到会话总线，托盘不可用"),
        }

        tray
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.container
    }

    /// 告诉 watcher "有宿主在"，某些 item 只在存在宿主时才上报图标
    fn announce_as_host(&self, connection: &gio::DBusConnection) {
        let Some(unique) = connection.unique_name() else {
            return;
        };
        let result = call_timed(
            connection,
            WATCHER_NAME,
            WATCHER_PATH,
            WATCHER_IFACE,
            "RegisterStatusNotifierHost",
            Some(&(unique.as_str(),).to_variant()),
        );
        match result {
            Ok(_) => debug!(%unique, "已注册为托盘宿主"),
            Err(err) => debug!(%err, "注册托盘宿主失败（可能没有 watcher）"),
        }
    }

    fn subscribe(tray: &Rc<Self>, connection: &gio::DBusConnection) {
        let mut subscriptions = tray._subscriptions.borrow_mut();

        for (member, label) in [
            ("StatusNotifierItemRegistered", "托盘项已注册"),
            ("StatusNotifierItemUnregistered", "托盘项已注销"),
        ] {
            let weak = Rc::downgrade(tray);
            let subscription = connection.subscribe_to_signal(
                Some(WATCHER_NAME),
                Some(WATCHER_IFACE),
                Some(member),
                Some(WATCHER_PATH),
                None,
                gio::DBusSignalFlags::NONE,
                move |signal| {
                    let Some(raw) = signal.parameters.get::<(String,)>().map(|(value,)| value) else {
                        return;
                    };
                    debug!(item = %raw, "{label}");
                    if let Some(tray) = weak.upgrade() {
                        tray.refresh();
                    }
                },
            );
            subscriptions.push(subscription);
        }
    }

    /// 重新读取 watcher 的 item 列表并重建图标
    fn refresh(&self) {
        let Some(connection) = self.connection.as_ref() else {
            return;
        };

        let addresses = self.list_items(connection);
        debug!(count = addresses.len(), "刷新托盘");

        // 清空（保活由 Panel 持有 Rc<Tray> 负责）
        while let Some(child) = self.container.first_child() {
            self.container.remove(&child);
        }
        self.entries.borrow_mut().clear();

        for address in addresses {
            let entry = self.build_entry(connection, address);
            self.container.append(&entry.button);
            self.entries.borrow_mut().push(entry);
        }
    }

    fn list_items(&self, connection: &gio::DBusConnection) -> Vec<ItemAddress> {
        let reply = call_timed(
            connection,
            WATCHER_NAME,
            WATCHER_PATH,
            "org.freedesktop.DBus.Properties",
            "Get",
            Some(&("org.kde.StatusNotifierWatcher", "RegisteredStatusNotifierItems").to_variant()),
        );

        let Ok(reply) = reply else {
            debug!("读不到 RegisteredStatusNotifierItems（没有 watcher？）");
            return Vec::new();
        };

        let Some((value,)) = reply.get::<(glib::Variant,)>() else {
            return Vec::new();
        };
        // 值本身是一个 variant，里面是 as
        let Some(items) = value.get::<Vec<String>>() else {
            return Vec::new();
        };

        items.iter().map(|raw| parse_item_address(raw)).collect()
    }

    fn read_properties(
        connection: &gio::DBusConnection,
        address: &ItemAddress,
    ) -> HashMap<String, glib::Variant> {
        let reply = call_timed(
            connection,
            address.bus_name.as_str(),
            address.object_path.as_str(),
            "org.freedesktop.DBus.Properties",
            "GetAll",
            Some(&(ITEM_IFACE,).to_variant()),
        );

        match reply {
            Ok(reply) => reply
                .get::<(HashMap<String, glib::Variant>,)>()
                .map(|(map,)| map)
                .unwrap_or_default(),
            Err(err) => {
                debug!(%err, item = %address.bus_name, "读取托盘项属性失败");
                HashMap::new()
            }
        }
    }

    fn build_entry(&self, connection: &gio::DBusConnection, address: ItemAddress) -> TrayEntry {
        let props = Self::read_properties(connection, &address);

        let title = props
            .get("Title")
            .and_then(|value| value.get::<String>())
            .filter(|title| !title.is_empty())
            .or_else(|| {
                props
                    .get("Id")
                    .and_then(|value| value.get::<String>())
                    .filter(|id| !id.is_empty())
            })
            .unwrap_or_else(|| address.bus_name.clone());

        let icon_name = props
            .get("IconName")
            .and_then(|value| value.get::<String>())
            .filter(|name| !name.is_empty());

        // 优先用主题图标名；没有就退回 IconPixmap（很多 Ayatana 项只给像素）
        let icon_pixmap = props
            .get("IconPixmap")
            .and_then(|value| value.get::<Vec<(i32, i32, Vec<u8>)>>())
            .and_then(largest_pixmap_texture);

        // 优先用应用自己给的 pixmap：IconName 常常指向一个不存在/坏掉的图标文件
        // （实测 Nutstore 就是这种：has_icon 为真但加载失败，显示成破图）
        let image = match (icon_pixmap, icon_name) {
            (Some(texture), _) => {
                let image = gtk::Image::new();
                image.set_paintable(Some(&texture));
                image
            }
            (None, Some(name)) if has_theme_icon(&name) => gtk::Image::from_icon_name(&name),
            (None, Some(_)) => gtk::Image::from_icon_name("application-x-executable-symbolic"),
            (None, None) => gtk::Image::from_icon_name("application-x-executable-symbolic"),
        };
        image.set_pixel_size(18);

        let button = gtk::Button::new();
        button.add_css_class("tray-item");
        button.set_child(Some(&image));
        button.set_tooltip_text(Some(&title));

        // 左键：Activate(x, y)；拿不到坐标就传 0,0（协议允许，item 自己会用 menu）
        let activate = {
            let connection = connection.clone();
            let address = address.clone();
            move |_button: &gtk::Button| {
                let _ = call_timed(
                    &connection,
                    address.bus_name.as_str(),
                    address.object_path.as_str(),
                    ITEM_IFACE,
                    "Activate",
                    Some(&(0i32, 0i32).to_variant()),
                );
            }
        };
        button.connect_clicked(activate);

        // 右键：ContextMenu / SecondaryActivate
        let gesture = gtk::GestureClick::new();
        gesture.set_button(3);
        {
            let connection = connection.clone();
            let address = address.clone();
            let title = title.clone();
            gesture.connect_pressed(move |_, _, _, _| {
                for method in ["ContextMenu", "SecondaryActivate"] {
                    let result = call_timed(
                        &connection,
                        address.bus_name.as_str(),
                        address.object_path.as_str(),
                        ITEM_IFACE,
                        method,
                        Some(&(0i32, 0i32).to_variant()),
                    );
                    if result.is_ok() {
                        debug!(method, %title, "托盘右键已转发");
                        break;
                    }
                }
            });
        }
        button.add_controller(gesture);

        TrayEntry { button }
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_kde_style() {
        let address = parse_item_address("org.kde.StatusNotifierItem-1234-1");
        assert_eq!(address.bus_name, "org.kde.StatusNotifierItem-1234-1");
        assert_eq!(address.object_path, "/StatusNotifierItem");
    }

    #[test]
    fn parse_ayatana_style() {
        let address = parse_item_address(":1.102@/org/ayatana/NotificationItem/Nutstore");
        assert_eq!(address.bus_name, ":1.102");
        assert_eq!(address.object_path, "/org/ayatana/NotificationItem/Nutstore");
    }

    #[test]
    fn parse_empty_path_falls_back() {
        let address = parse_item_address("some.bus@");
        assert_eq!(address.bus_name, "some.bus@");
        assert_eq!(address.object_path, "/StatusNotifierItem");
    }
}

/// 图标名是否真的能解析到一个**存在的文件**。
///
/// `has_icon()` 只看主题索引，索引里指向的文件可能已经被删了（实测 Nutstore 就是），
/// 直接用会渲染成"破图"，所以还要检查路径。
fn has_theme_icon(name: &str) -> bool {
    let Some(display) = gtk::gdk::Display::default() else {
        return false;
    };
    let theme = gtk::IconTheme::for_display(&display);
    if !theme.has_icon(name) {
        return false;
    }
    // 只做"文件是否存在"的判断，分辨率不重要
    let paintable = theme.lookup_icon(
        name,
        &[],
        18,
        1,
        gtk::TextDirection::None,
        gtk::IconLookupFlags::empty(),
    );
    match paintable.file() {
        Some(file) => match file.path() {
            Some(path) => path.exists(),
            None => true, // 资源型图标（gresource / 内置）没有路径，认为可用
        },
        None => false,
    }
}

/// 从 `IconPixmap`（`a(iiay)`，ARGB32 网络字节序）里挑最大的那张，转成纹理。
pub fn largest_pixmap_texture(pixmaps: Vec<(i32, i32, Vec<u8>)>) -> Option<gtk::gdk::Texture> {
    let (width, height, data) = pixmaps
        .into_iter()
        .filter(|(w, h, data)| *w > 0 && *h > 0 && data.len() >= (*w * *h * 4) as usize)
        .max_by_key(|(w, h, _)| *w * *h)?;

    // ARGB32（网络字节序 = A,R,G,B）→ RGBA
    let mut rgba = Vec::with_capacity(data.len());
    for pixel in data.chunks_exact(4) {
        rgba.extend_from_slice(&[pixel[1], pixel[2], pixel[3], pixel[0]]);
    }

    let bytes = glib::Bytes::from_owned(rgba);
    Some(gtk::gdk::MemoryTexture::new(
        width,
        height,
        gtk::gdk::MemoryFormat::R8g8b8a8,
        &bytes,
        (width * 4) as usize,
    )
    .upcast())
}

#[cfg(test)]
mod pixmap_tests {
    // 只测挑选逻辑，不需要 super 里的东西

    #[test]
    fn picks_largest_pixmap() {
        let small = (2, 2, vec![0u8; 16]);
        let large = (4, 4, vec![0u8; 64]);
        // 只关心挑选逻辑，纹理创建需要 GTK 主线程，这里不测
        let chosen = vec![small.clone(), large.clone()]
            .into_iter()
            .filter(|(w, h, data)| *w > 0 && *h > 0 && data.len() >= (*w * *h * 4) as usize)
            .max_by_key(|(w, h, _)| *w * *h);
        assert_eq!(chosen.map(|(w, h, _)| (w, h)), Some((4, 4)));
    }

    #[test]
    fn rejects_truncated_data() {
        let broken = (4, 4, vec![0u8; 10]);
        let valid = (2, 2, vec![0u8; 16]);
        let chosen = vec![broken, valid]
            .into_iter()
            .filter(|(w, h, data)| *w > 0 && *h > 0 && data.len() >= (*w * *h * 4) as usize)
            .max_by_key(|(w, h, _)| *w * *h);
        assert_eq!(chosen.map(|(w, h, _)| (w, h)), Some((2, 2)));
    }
}
