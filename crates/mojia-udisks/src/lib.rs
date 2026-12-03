//! UDisks2 的最小封装。
//!
//! 两处使用：`mojia-shell` 的顶栏磁盘菜单（快：挂载/卸载）和
//! `mojia-settings` 的「存储」面板（全：卷列表、占用、打开）。
//! 数据与操作只有一份实现，避免两个 UI 对"哪些算可移动卷"有不同意见。
//!
//! 全部是**同步** D-Bus 调用（只在用户打开菜单/点按钮时发生），
//! 所以不做异步封装——异步会把调用方拖进 tokio，不值得。
//!
//! 安全：这里只做挂载/卸载/查询。**不提供格式化、分区、擦除**——
//! 那些操作要 polkit + 真机 + 极高风险，见 docs/22 §10。

use std::collections::HashMap;

use gio::prelude::*;
use glib::prelude::ToVariant;

pub const UDISKS: &str = "org.freedesktop.UDisks2";
pub const UDISKS_PATH: &str = "/org/freedesktop/UDisks2";
pub const IFACE_BLOCK: &str = "org.freedesktop.UDisks2.Block";
pub const IFACE_FS: &str = "org.freedesktop.UDisks2.Filesystem";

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

    pub fn mount_point(&self) -> Option<&str> {
        self.mount_points.first().map(String::as_str)
    }

    pub fn summary(&self) -> String {
        let size = format_size(self.size);
        match self.mount_point() {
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

/// 挂载点的使用情况（只在已挂载时能取）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    pub total: u64,
    pub free: u64,
}

impl Usage {
    pub fn used(&self) -> u64 {
        self.total.saturating_sub(self.free)
    }

    /// 0.0–1.0
    pub fn fraction(&self) -> f64 {
        if self.total == 0 {
            0.0
        } else {
            self.used() as f64 / self.total as f64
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

// ---- 查询 ----------------------------------------------------------------

pub fn system_bus() -> Option<gio::DBusConnection> {
    gio::bus_get_sync(gio::BusType::System, None::<&gio::Cancellable>).ok()
}

/// UDisks2 守护在不在（不在时 UI 要明确说"服务未运行"，而不是显示空列表）。
pub fn is_available(bus: &gio::DBusConnection) -> bool {
    let reply = bus.call_sync(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "NameHasOwner",
        Some(&(UDISKS,).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        2_000,
        None::<&gio::Cancellable>,
    );
    reply
        .ok()
        .and_then(|reply| reply.child_value(0).get::<bool>())
        .unwrap_or(false)
}

pub fn list(bus: &gio::DBusConnection) -> Vec<Volume> {
    let reply = bus.call_sync(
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
            tracing::warn!(%err, "读取 UDisks2 失败");
            Vec::new()
        }
    }
}

/// 挂载，成功时返回挂载点（UDisks2 的 `Filesystem.Mount` 返回 `s`）。
pub fn mount(bus: &gio::DBusConnection, object_path: &str) -> Result<String, String> {
    let options: HashMap<String, glib::Variant> = HashMap::new();
    let reply = bus
        .call_sync(
            Some(UDISKS),
            object_path,
            IFACE_FS,
            "Mount",
            Some(&(options,).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            15_000,
            None::<&gio::Cancellable>,
        )
        .map_err(|err| err.to_string())?;
    Ok(reply.child_value(0).str().unwrap_or_default().to_string())
}

pub fn unmount(bus: &gio::DBusConnection, object_path: &str) -> Result<(), String> {
    let options: HashMap<String, glib::Variant> = HashMap::new();
    bus.call_sync(
        Some(UDISKS),
        object_path,
        IFACE_FS,
        "Unmount",
        Some(&(options,).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        15_000,
        None::<&gio::Cancellable>,
    )
    .map(|_| ())
    .map_err(|err| err.to_string())
}

/// 挂载点的容量。读不到（权限/卷已卸载）返回 `None`。
pub fn usage(mount_point: &str) -> Option<Usage> {
    let file = gio::File::for_path(mount_point);
    let info = file
        .query_filesystem_info("filesystem::size,filesystem::free", None::<&gio::Cancellable>)
        .ok()?;
    let total = info.attribute_uint64("filesystem::size");
    let free = info.attribute_uint64("filesystem::free");
    if total == 0 {
        return None;
    }
    Some(Usage { total, free })
}

// ---- 解析 ----------------------------------------------------------------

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
        let Some(interfaces) =
            entry.child_value(1).get::<HashMap<String, HashMap<String, glib::Variant>>>()
        else {
            continue;
        };
        let (Some(block), Some(fs)) = (interfaces.get(IFACE_BLOCK), interfaces.get(IFACE_FS))
        else {
            continue;
        };
        if let Some(volume) = volume_from_props(&object_path, block, fs) {
            volumes.push(volume);
        }
    }

    // 已挂载的排前面，其余按名字
    volumes.sort_by(|a, b| b.is_mounted().cmp(&a.is_mounted()).then_with(|| a.name.cmp(&b.name)));
    volumes
}

/// 单个对象的解析与过滤（纯函数，好测）。
pub fn volume_from_props(
    object_path: &str,
    block: &HashMap<String, glib::Variant>,
    fs: &HashMap<String, glib::Variant>,
) -> Option<Volume> {
    let string = |key: &str| {
        block.get(key).and_then(|value| value.get::<String>()).unwrap_or_default()
    };

    let id_label = string("IdLabel");
    let id_type = string("IdType");
    let id_usage = string("IdUsage");
    let size = block.get("Size").and_then(|value| value.get::<u64>()).unwrap_or(0);
    let device = block
        .get("PreferredDevice")
        .or_else(|| block.get("Device"))
        .map(|value| match value.get::<String>() {
            Some(path) => path,
            None => value
                .get::<Vec<u8>>()
                .map(|bytes: Vec<u8>| decode_path(bytes.as_slice()))
                .unwrap_or_default(),
        })
        .unwrap_or_default();

    let mount_points: Vec<String> = fs
        .get("MountPoints")
        .and_then(|value| value.get::<Vec<Vec<u8>>>())
        .map(|points| points.iter().map(|bytes: &Vec<u8>| decode_path(bytes.as_slice())).collect())
        .unwrap_or_default();

    // 噪音过滤：
    // - loop 设备（snap 会造几十个，用户不关心）
    // - IdUsage 明确不是文件系统的（分区表、raid 成员等）
    // - 既没有文件系统类型又没有挂载点的
    if device.starts_with("/dev/loop") {
        return None;
    }
    if !id_usage.is_empty() && id_usage != "filesystem" {
        return None;
    }
    if id_type.is_empty() && mount_points.is_empty() {
        return None;
    }

    // 没卷标就用设备名（/dev/sdb1 → sdb1）
    let name = if id_label.is_empty() {
        device.rsplit('/').next().unwrap_or(&device).to_string()
    } else {
        id_label
    };

    Some(Volume { object_path: object_path.to_string(), name, device, id_type, id_usage, size, mount_points })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(pairs: &[(&str, glib::Variant)]) -> HashMap<String, glib::Variant> {
        pairs.iter().map(|(key, value)| ((*key).to_string(), value.clone())).collect()
    }

    fn fs(points: &[&str]) -> HashMap<String, glib::Variant> {
        let encoded: Vec<Vec<u8>> = points
            .iter()
            .map(|point| {
                let mut bytes = point.as_bytes().to_vec();
                bytes.push(0);
                bytes
            })
            .collect();
        block(&[("MountPoints", encoded.to_variant())])
    }

    const PATH: &str = "/org/freedesktop/UDisks2/block_devices/sdb1";

    fn usb_stick() -> (HashMap<String, glib::Variant>, HashMap<String, glib::Variant>) {
        (
            block(&[
                ("IdLabel", "DATA".to_variant()),
                ("IdType", "vfat".to_variant()),
                ("IdUsage", "filesystem".to_variant()),
                ("Size", 32_000_000_000u64.to_variant()),
                ("PreferredDevice", "/dev/sdb1".to_variant()),
            ]),
            fs(&["/run/media/ubuntu/DATA"]),
        )
    }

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
    fn parses_a_normal_usb_stick() {
        let (block, fs) = usb_stick();
        let volume = volume_from_props(PATH, &block, &fs).expect("应该解析出卷");
        assert_eq!(volume.name, "DATA");
        assert_eq!(volume.id_type, "vfat");
        assert!(volume.is_mounted());
        assert_eq!(volume.mount_point(), Some("/run/media/ubuntu/DATA"));
        assert!(volume.summary().contains("/run/media"));
    }

    #[test]
    fn unmounted_volume_falls_back_to_device_name() {
        let (mut block, _) = usb_stick();
        block.remove("IdLabel");
        let volume = volume_from_props(PATH, &block, &HashMap::new()).expect("应该有卷");
        assert_eq!(volume.name, "sdb1");
        assert!(!volume.is_mounted());
        assert!(volume.summary().contains("vfat"));
    }

    #[test]
    fn device_path_may_be_bytes() {
        let (mut block, fs) = usb_stick();
        block.insert("PreferredDevice".into(), b"/dev/sdb1\0".to_vec().to_variant());
        let volume = volume_from_props(PATH, &block, &fs).unwrap();
        assert_eq!(volume.device, "/dev/sdb1");
    }

    #[test]
    fn filters_loop_devices_and_non_filesystems() {
        let (mut block, fs) = usb_stick();
        block.insert("PreferredDevice".into(), "/dev/loop0".to_variant());
        assert!(volume_from_props(PATH, &block, &fs).is_none());

        let (mut block, fs) = usb_stick();
        block.insert("IdUsage".into(), "partitiontable".to_variant());
        assert!(volume_from_props(PATH, &block, &fs).is_none());

        // 没有类型也没有挂载点
        let (mut block, _) = usb_stick();
        block.remove("IdType");
        assert!(volume_from_props(PATH, &block, &HashMap::new()).is_none());
    }

    #[test]
    fn usage_fraction_is_sane() {
        let usage = Usage { total: 100, free: 25 };
        assert_eq!(usage.used(), 75);
        assert!((usage.fraction() - 0.75).abs() < f64::EPSILON);
        assert_eq!(Usage { total: 0, free: 0 }.fraction(), 0.0);
    }
}
