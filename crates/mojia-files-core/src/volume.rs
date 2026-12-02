//! 挂载/卷：侧栏的"设备"。
//!
//! 只碰"已经挂载的卷"：挂载本身要走 polkit 认证，那是文件管理器 portal 的活
//! （F6 再评估）。卸载走 `GVolumeMonitor` + `Mount::unmount_with_operation`。

use gio::prelude::*;

/// 侧栏里一个设备（已挂载的卷）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeInfo {
    /// 显示名（卷名 → 挂载点目录名 → URI 兜底）。
    pub name: String,
    /// 挂载点 URI（没挂载时为空串）。
    pub uri: String,
    /// 图标名（freedesktop 主题名）。
    pub icon: String,
    /// 已挂载？
    pub mounted: bool,
    /// 能不能卸载。
    pub can_unmount: bool,
    /// 能不能弹出（U 盘）。
    pub can_eject: bool,
}

/// 列出可见的卷（U 盘、移动硬盘、光驱、网络卷……）。
///
/// 用的是 `GVolumeMonitor::volumes()` 而不是 `mounts()`：后者在只挂了一台
/// `udisks2` 的桌面上经常是空的（根分区不算"用户可见的挂载"），而
/// "设备"侧栏想列的是**卷**（插着的盘即使没挂载也应该能看见、能点挂载）。
pub fn volumes() -> Vec<VolumeInfo> {
    let monitor = gio::VolumeMonitor::get();
    let mut volumes: Vec<VolumeInfo> = monitor
        .volumes()
        .into_iter()
        .filter_map(|volume| volume_of(&volume))
        .collect();
    volumes.sort_by(|a, b| b.mounted.cmp(&a.mounted).then_with(|| a.name.cmp(&b.name)));
    volumes.dedup_by(|a, b| a.uri == b.uri);
    volumes
}

fn volume_of(volume: &gio::Volume) -> Option<VolumeInfo> {
    let mount = volume.get_mount();
    let root = mount.as_ref().map(|mount| mount.root());
    let uri = root
        .as_ref()
        .map(|root| root.uri().to_string())
        .unwrap_or_default();
    let volume_name = volume.name().to_string();
    let name = if !volume_name.is_empty() {
        volume_name
    } else if let Some(root) = &root {
        root.basename()
            .map(|base| base.to_string_lossy().into_owned())
            .unwrap_or_else(|| uri.clone())
    } else {
        "未命名卷".to_string()
    };
    let icon = themed_name(volume.icon())
        .or_else(|| volume.drive().and_then(|drive| themed_name(drive.icon())))
        .unwrap_or_else(|| "drive-harddisk".to_string());
    Some(VolumeInfo {
        name,
        uri,
        icon,
        mounted: mount.is_some(),
        can_unmount: mount
            .as_ref()
            .is_some_and(gio::prelude::MountExt::can_unmount),
        can_eject: volume.can_eject(),
    })
}

/// 卸载（或弹出）一个挂载点：优先 eject（U 盘），否则 unmount。
///
/// 现在只支持"已挂载"的卷；未挂载的卷要先 `mount()`，那要 polkit 交互，F6 再说。
/// 主题图标名；`GIcon` 不是 `GThemedIcon` 时返回 `None` 让调用方兜底。
fn themed_name(icon: gio::Icon) -> Option<String> {
    let themed = icon.downcast::<gio::ThemedIcon>().ok()?;
    themed.names().first().map(|name| name.to_string())
}

/// 卸载一个挂载点（阻塞版）。
///
/// # Errors
///
/// 找不到这个挂载点、或内核/polkit 拒绝。
pub fn unmount_now(uri: &str) -> Result<(), String> {
    let monitor = gio::VolumeMonitor::get();
    let Some(mount) = monitor
        .mounts()
        .into_iter()
        .find(|mount| mount.root().uri().as_str() == uri)
    else {
        return Err(format!("{uri} 不是一个已挂载的位置"));
    };
    // 异步 API + 自建主循环等结果：卸载要走内核/polkit，不能在 UI 线程上阻塞。
    let (sender, receiver) = std::sync::mpsc::channel();
    mount.unmount_with_operation(
        gio::MountUnmountFlags::NONE,
        gio::MountOperation::NONE,
        gio::Cancellable::NONE,
        move |result| {
            let _ = sender.send(result.map_err(|error| error.to_string()));
        },
    );
    let context = glib::MainContext::new();
    // 让自建上下文有机会跑回调：轮询一小会儿，超时就报错。
    let started = std::time::Instant::now();
    loop {
        while context.iteration(false) {}
        match receiver.try_recv() {
            Ok(result) => return result,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                return Err("卸载请求被中断".to_string());
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                if started.elapsed() > std::time::Duration::from_secs(10) {
                    return Err("卸载超时".to_string());
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
    }
}

/// [`unmount_now`] 的异步版（`gio` 线程池）。
pub async fn unmount(uri: String) -> Result<(), String> {
    gio::spawn_blocking(move || unmount_now(&uri))
        .await
        .unwrap_or_else(|payload| Err(super::ops::error::panic_error(payload).message))
}

/// 监听挂载变化；变化时回调（在**当前线程**的主循环上）。
///
/// 返回值要活着（drop 之后就断开信号了）。
pub struct VolumeWatch {
    monitor: gio::VolumeMonitor,
    handlers: Vec<glib::SignalHandlerId>,
}

impl Drop for VolumeWatch {
    fn drop(&mut self) {
        for handler in self.handlers.drain(..) {
            self.monitor.disconnect(handler);
        }
    }
}

/// 挂上"有卷插拔/挂载"的通知。
pub fn watch_changes(on_change: impl Fn() + 'static) -> VolumeWatch {
    let monitor = gio::VolumeMonitor::get();
    let callback = std::rc::Rc::new(on_change);
    let mut handlers = Vec::new();

    let added = {
        let callback = callback.clone();
        move |_: &gio::VolumeMonitor, _: &gio::Mount| callback()
    };
    let removed = {
        let callback = callback.clone();
        move |_: &gio::VolumeMonitor, _: &gio::Mount| callback()
    };
    let changed = {
        let callback = callback.clone();
        move |_: &gio::VolumeMonitor, _: &gio::Mount| callback()
    };
    let drive = {
        let callback = callback.clone();
        move |_: &gio::VolumeMonitor, _: &gio::Drive| callback()
    };
    handlers.push(monitor.connect_mount_added(added));
    handlers.push(monitor.connect_mount_removed(removed));
    handlers.push(monitor.connect_mount_changed(changed));
    handlers.push(monitor.connect_drive_changed(drive));

    VolumeWatch { monitor, handlers }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listed_volumes_are_well_formed() {
        // 桌面环境里可能一个可见卷都没有（只有根分区），所以不假设数量。
        for volume in volumes() {
            assert!(!volume.name.is_empty());
            assert!(!volume.icon.is_empty());
            if volume.mounted {
                assert!(
                    volume.uri.starts_with("file://"),
                    "挂载点应当是 URI：{volume:?}"
                );
            }
        }
    }

    #[test]
    fn unmounting_an_unknown_uri_fails_cleanly() {
        let error = unmount_now("file:///definitely-not-a-mount-mojia").unwrap_err();
        assert!(error.contains("不是一个已挂载的位置"), "{error}");
    }

    #[test]
    fn root_is_never_reported_as_an_ejectable_volume() {
        for volume in volumes() {
            if volume.uri == "file:///" {
                assert!(!volume.can_eject);
            }
        }
    }
}
