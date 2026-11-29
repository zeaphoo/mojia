//! 磁盘菜单：读 UDisks2，把可移动卷列在面板上，能挂载/卸载。
//!
//! 对应 GNOME 的 "Removable Drive Menu" 扩展。
//!
//! 数据全部来自系统总线上的 `org.freedesktop.UDisks2`：
//! - `org.freedesktop.DBus.ObjectManager.GetManagedObjects` 一次拿到所有块设备
//! - 关心两个接口：`Block`（IdLabel/IdType/Size/PreferredDevice）与 `Filesystem`（MountPoints）
//! - 挂载/卸载就是调 `Filesystem.Mount` / `Filesystem.Unmount`（空选项字典即可）
//!
//! D-Bus 调用是同步的，所以只在**打开菜单时**才去枚举，不在面板启动时扫。

use std::{collections::HashMap, rc::Rc};

use gtk::prelude::*;
use gtk::{gio, glib};
use tracing::{debug, warn};

const UDISKS: &str = "org.freedesktop.UDisks2";
const UDISKS_PATH: &str = "/org/freedesktop/UDisks2";
const IFACE_BLOCK: &str = "org.freedesktop.UDisks2.Block";
const IFACE_FS: &str = "org.freedesktop.UDisks2.Filesystem";

/// 一个块设备/卷的精简信息
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Volume {
    pub object_path: String,
    /// 显示名：优先卷标，其次设备名
    pub name: String,
    pub device: String,
    pub id_type: String,
    /// UDisks2 的 IdUsage：filesystem / other / raid / crypto …
    pub id_usage: String,
    pub size: u64,
    pub mount_points: Vec<String>,
}

impl Volume {
    pub fn is_mounted(&self) -> bool {
        !self.mount_points.is_empty()
    }

    pub fn summary(&self) -> String {
        let size = format_size(self.size);
        match self.mount_points.first() {
            Some(point) => format!("{size} · {point}"),
            None => {
                if self.id_type.is_empty() {
                    size
                } else {
                    format!("{size} · {}", self.id_type)
                }
            }
        }
    }
}

/// 人类可读的大小（1.5 GB 这种）
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} {}", UNITS[0])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// UDisks2 的 `ay` 路径是 NUL 结尾的字节串
pub fn decode_path(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|byte| *byte == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).to_string()
}

/// 从 GetManagedObjects 的结果里抽出卷列表
pub fn volumes_from_objects(objects: &glib::Variant) -> Vec<Volume> {
    let mut volumes = Vec::new();
    if !objects.is_container() {
        return volumes;
    }

    for index in 0..objects.n_children() {
        let entry = objects.child_value(index);
        if entry.n_children() != 2 {
            continue;
        }

        let object_path = entry.child_value(0).str().unwrap_or_default().to_string();
        let Some(interfaces) = entry
            .child_value(1)
            .get::<HashMap<String, HashMap<String, glib::Variant>>>()
        else {
            continue;
        };

        let (Some(block_props), Some(fs_props)) = (
            interfaces.get(IFACE_BLOCK),
            interfaces.get(IFACE_FS),
        ) else {
            continue;
        };

        let id_label = block_props
            .get("IdLabel")
            .and_then(|value| value.get::<String>())
            .unwrap_or_default();
        let id_type = block_props
            .get("IdType")
            .and_then(|value| value.get::<String>())
            .unwrap_or_default();
        let id_usage = block_props
            .get("IdUsage")
            .and_then(|value| value.get::<String>())
            .unwrap_or_default();
        let size = block_props
            .get("Size")
            .and_then(|value| value.get::<u64>())
            .unwrap_or(0);
        let device = block_props
            .get("PreferredDevice")
            .or_else(|| block_props.get("Device"))
            .map(|value| match value.get::<String>() {
                Some(path) => path,
                None => value
                    .get::<Vec<u8>>()
                    .map(|bytes: Vec<u8>| decode_path(bytes.as_slice()))
                    .unwrap_or_default(),
            })
            .unwrap_or_default();

        let mount_points: Vec<String> = fs_props
            .get("MountPoints")
            .and_then(|value| value.get::<Vec<Vec<u8>>>())
            .map(|points| {
                points
                    .iter()
                    .map(|bytes: &Vec<u8>| decode_path(bytes.as_slice()))
                    .collect()
            })
            .unwrap_or_default();

        // 没卷标就用设备名（/dev/sdb1 → sdb1）
        let name = if id_label.is_empty() {
            device
                .rsplit('/')
                .next()
                .unwrap_or(&device)
                .to_string()
        } else {
            id_label
        };

        // 过滤掉噪音：
        // - loop 设备（snap 会造几十个，用户根本不关心）
        // - IdUsage 明确不是文件系统的（分区表、raid 成员等）
        if device.starts_with("/dev/loop") {
            continue;
        }
        if !id_usage.is_empty() && id_usage != "filesystem" {
            continue;
        }
        if id_type.is_empty() && !mount_points.is_empty() {
            // 没有文件系统类型却也挂着：只保留有挂载点的（例如 overlay）
        }
        if id_type.is_empty() && mount_points.is_empty() {
            continue;
        }

        volumes.push(Volume {
            object_path,
            name,
            device,
            id_type,
            id_usage,
            size,
            mount_points,
        });
    }

    // 已挂载的排前面，其余按名字
    volumes.sort_by(|a, b| {
        b.is_mounted()
            .cmp(&a.is_mounted())
            .then_with(|| a.name.cmp(&b.name))
    });
    volumes
}

pub struct Drives {
    button: gtk::MenuButton,
    list: gtk::Box,
    connection: Option<gio::DBusConnection>,
    popover: gtk::Popover,
}

impl Drives {
    pub fn new() -> Rc<Self> {
        let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
        list.set_margin_start(6);
        list.set_margin_end(6);
        list.set_margin_top(6);
        list.set_margin_bottom(6);

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .max_content_height(420)
            .propagate_natural_height(true)
            .child(&list)
            .build();

        let popover = gtk::Popover::new();
        popover.set_child(Some(&scroller));

        let button = gtk::MenuButton::builder()
            .icon_name("drive-harddisk-symbolic")
            .tooltip_text("磁盘")
            .popover(&popover)
            .build();
        button.add_css_class("panel-button");
        button.set_valign(gtk::Align::Center);

        let drives = Rc::new(Drives {
            button,
            list,
            connection: gio::bus_get_sync(gio::BusType::System, None::<&gio::Cancellable>).ok(),
            popover,
        });

        // 只在打开时才枚举（同步 D-Bus 调用不该出现在启动路径上）
        let weak = Rc::downgrade(&drives);
        drives.popover.connect_show(move |_| {
            if let Some(drives) = weak.upgrade() {
                drives.refresh();
            }
        });

        drives
    }

    pub fn widget(&self) -> &gtk::MenuButton {
        &self.button
    }

    fn refresh(&self) {
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }

        let Some(connection) = self.connection.as_ref() else {
            let label = gtk::Label::new(Some("系统总线不可用"));
            label.add_css_class("dim-label");
            self.list.append(&label);
            return;
        };

        let volumes = self.list_volumes(connection);
        debug!(count = volumes.len(), "刷新磁盘菜单");

        if volumes.is_empty() {
            let label = gtk::Label::new(Some("没有可挂载的卷"));
            label.add_css_class("dim-label");
            self.list.append(&label);
            return;
        }

        for volume in volumes {
            self.list.append(&Self::build_row(connection, volume));
        }
    }

    fn list_volumes(&self, connection: &gio::DBusConnection) -> Vec<Volume> {
        let reply = connection.call_sync(
            Some(UDISKS),
            UDISKS_PATH,
            "org.freedesktop.DBus.ObjectManager",
            "GetManagedObjects",
            None,
            None,
            gio::DBusCallFlags::NONE,
            3_000,
            None::<&gio::Cancellable>,
        );

        match reply {
            Ok(reply) => volumes_from_objects(&reply.child_value(0)),
            Err(err) => {
                warn!(%err, "读取 UDisks2 失败");
                Vec::new()
            }
        }
    }

    fn build_row(connection: &gio::DBusConnection, volume: Volume) -> gtk::Box {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.add_css_class("volume-row");

        let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
        text.set_hexpand(true);

        let title = gtk::Label::new(Some(&volume.name));
        title.set_xalign(0.0);
        title.add_css_class("volume-name");
        text.append(&title);

        let subtitle = gtk::Label::new(Some(&volume.summary()));
        subtitle.set_xalign(0.0);
        subtitle.add_css_class("volume-detail");
        text.append(&subtitle);

        row.append(&text);

        let mounted = volume.is_mounted();
        let action = gtk::Button::builder()
            .label(if mounted { "卸载" } else { "挂载" })
            .css_classes(["flat", "small-button"])
            .build();

        let object_path = volume.object_path.clone();
        let connection = connection.clone();
        let popover = row
            .ancestor(gtk::Popover::static_type())
            .and_then(|widget| widget.downcast::<gtk::Popover>().ok());
        action.connect_clicked(move |_| {
            let method = if mounted { "Unmount" } else { "Mount" };
            let options: HashMap<String, glib::Variant> = HashMap::new();
            let result = connection.call_sync(
                Some(UDISKS),
                &object_path,
                IFACE_FS,
                method,
                Some(&(options,).to_variant()),
                None,
                gio::DBusCallFlags::NONE,
                15_000,
                None::<&gio::Cancellable>,
            );
            match result {
                Ok(_) => debug!(method, "卷操作成功"),
                Err(err) => warn!(%err, method, "卷操作失败（可能需要 polkit 授权）"),
            }
            if let Some(popover) = popover.as_ref() {
                popover.popdown();
            }
        });

        row.append(&action);
        row
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_human_readable() {
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(999), "999 B");
        assert_eq!(format_size(1_500_000), "1.5 MB");
        assert_eq!(format_size(32_000_000_000), "32.0 GB");
    }

    #[test]
    fn mount_point_is_nul_terminated() {
        assert_eq!(decode_path(b"/run/media/u/disk\0"), "/run/media/u/disk");
        assert_eq!(decode_path(b"/mnt/x"), "/mnt/x", "没有 NUL 也不能吃字符");
    }

    #[test]
    fn summary_prefers_mount_point() {
        let volume = Volume {
            object_path: "/org/freedesktop/UDisks2/block_devices/sdb1".into(),
            name: "DATA".into(),
            device: "/dev/sdb1".into(),
            id_type: "vfat".into(),
            id_usage: "filesystem".into(),
            size: 32_000_000_000,
            mount_points: vec!["/run/media/ubuntu/DATA".into()],
        };
        assert!(volume.is_mounted());
        assert!(volume.summary().contains("/run/media/ubuntu/DATA"));

        let unmounted = Volume {
            mount_points: Vec::new(),
            ..volume
        };
        assert!(!unmounted.is_mounted());
        assert!(unmounted.summary().contains("vfat"));
    }
}
