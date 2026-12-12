//! 挂载/卷：侧栏的"设备"。
//!
//! 只碰"已经挂载的卷"：挂载本身要走 polkit 认证，那是文件管理器 portal 的活
//! （F6 再评估）。卸载走 `GVolumeMonitor` + `Mount::unmount_with_operation`。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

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

/// 列出可见的卷。
///
/// 走 `mojia-udisks`（`docs/25` §1.2：卷不经过 VFS），不再用 `GVolumeMonitor`。
/// 代价是"刚插上就出现"要靠 [`watch_changes`] 的轮询；收益是文件管理器不必
/// 再链接一套 gvfs 的卷模型。
pub fn volumes() -> Vec<VolumeInfo> {
    let Some(bus) = mojia_udisks::system_bus() else {
        return Vec::new();
    };
    let mut list: Vec<VolumeInfo> = mojia_udisks::list(&bus)
        .into_iter()
        .filter(|volume| volume.is_mounted())
        .map(|volume| {
            let mount_point = volume.mount_point().unwrap_or_default().to_string();
            let uri = glib::filename_to_uri(&mount_point, None::<&str>)
                .map(|uri| uri.to_string())
                .unwrap_or_default();
            let name = if volume.name.is_empty() {
                std::path::Path::new(&mount_point)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| mount_point.clone())
            } else {
                volume.name.clone()
            };
            VolumeInfo {
                name,
                uri,
                icon: "drive-harddisk".to_string(),
                mounted: true,
                can_unmount: true,
                // 弹出要 udisks 的 Drive.Eject，还没接
                can_eject: false,
            }
        })
        .collect();
    list.sort_by(|a, b| a.name.cmp(&b.name));
    list.dedup_by(|a, b| a.uri == b.uri);
    list
}

/// 卸载一个挂载点（阻塞版）。
///
/// # Errors
///
/// 找不到这个挂载点、或 udisks/polkit 拒绝。
pub fn unmount_now(uri: &str) -> Result<(), String> {
    let path = glib::filename_from_uri(uri)
        .map(|(path, _host)| path)
        .map_err(|_| format!("{uri} 不是一个本地挂载点"))?;
    let mount_point = path.to_string_lossy().to_string();
    let bus = mojia_udisks::system_bus().ok_or_else(|| "连不上 udisks2".to_string())?;
    let volume = mojia_udisks::list(&bus)
        .into_iter()
        .find(|volume| volume.mount_point() == Some(mount_point.as_str()))
        .ok_or_else(|| format!("{uri} 不是一个已挂载的位置"))?;
    mojia_udisks::unmount(&bus, &volume.object_path)
}

/// [`unmount_now`] 的异步版（普通线程）。
pub async fn unmount(uri: String) -> Result<(), String> {
    let (sender, receiver) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let _ = sender.send_blocking(unmount_now(&uri));
    });
    receiver
        .recv()
        .await
        .unwrap_or_else(|_| Err("卸载线程异常退出".to_string()))
}

/// 监听挂载变化；变化时回调。
///
/// `GVolumeMonitor` 没有了，这里用 2 秒轮询：卷的插拔是**人的动作**，2 秒延迟
/// 不会让人以为卡住了，而代价只是一个线程每 2 秒读一次 `/proc` 级别的信息。
pub struct VolumeWatch {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for VolumeWatch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// 挂上"有卷插拔/挂载"的通知。
pub fn watch_changes(on_change: impl Fn() + Send + 'static) -> VolumeWatch {
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = stop.clone();
    let thread = std::thread::Builder::new()
        .name("mojia-files-volumes".to_string())
        .spawn(move || {
            let mut last = fingerprint(&volumes());
            while !thread_stop.load(Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_secs(2));
                if thread_stop.load(Ordering::Relaxed) {
                    return;
                }
                let now = fingerprint(&volumes());
                if now != last {
                    last = now;
                    on_change();
                }
            }
        })
        .ok();
    VolumeWatch { stop, thread }
}

/// 卷列表的指纹：只要 URI 与挂载状态变了就算变化。
fn fingerprint(volumes: &[VolumeInfo]) -> Vec<(String, bool)> {
    volumes
        .iter()
        .map(|volume| (volume.uri.clone(), volume.mounted))
        .collect()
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
