//! 与 `mojia-vfs` 的**唯一**接口。
//!
//! `docs/25` §8.1：`mojia-files-core` 从 gio 切到 `mojia-vfs` 之后，整个 crate
//! 只在这里碰 I/O。好处和当初"gio 只在 core"一样——UI 层不认识 VFS，
//! core 里也只有一处需要跟着 VFS 改。
//!
//! ## 地址的两套写法
//!
//! - **URI**（`file:///tmp/a`、`sftp://nas/home`）是给用户、书签、D-Bus 和 GTK 看的；
//! - **`(spec, VfsPath)`** 是 VFS 内部的地址（`docs/25` D1）。
//!
//! 转换只发生在这里：[`address_of`] 进去，[`uri_of`] 出来。
//!
//! ## 一个进程一个客户端
//!
//! [`shared`] 返回进程级单例：socket 与挂载表本来就是进程级的，每个 `Listing`
//! 各建一个客户端只会让 `vfsd` 收到一堆重复的 `Mount`。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use mojia_vfs::{
    Address, AttrSet, Client, Error as VfsError, ErrorKind, FileInfo, Listing, MountSpec, Mounted,
    VfsPath,
};

use crate::entry::enumerate::{EntryError, EntryErrorKind};

pub struct Fs {
    client: Client,
    /// `stable_key → 已连接的挂载`。`Client` 自己也缓存，这里只是省一次查表。
    mounts: Mutex<HashMap<String, Arc<Mounted>>>,
}

static SHARED: OnceLock<Fs> = OnceLock::new();

/// 进程级客户端。第一次调用会建 runtime 线程（很轻，但不是免费的）。
pub fn shared() -> Result<&'static Fs, EntryError> {
    if let Some(fs) = SHARED.get() {
        return Ok(fs);
    }
    // 测试/嵌入可以指定运行时目录（否则用 `$XDG_RUNTIME_DIR/mojia-vfs`）。
    let fs = match std::env::var_os("MOJIA_VFS_SOCKET_DIR") {
        Some(dir) => Fs::with_socket_dir(dir),
        None => Fs::new(),
    }?;
    let _ = SHARED.set(fs);
    SHARED.get().ok_or_else(|| EntryError {
        kind: EntryErrorKind::Other,
        message: "VFS 客户端初始化失败".to_string(),
    })
}

impl Fs {
    pub fn new() -> Result<Self, EntryError> {
        Ok(Self {
            client: Client::new().map_err(map_error)?,
            mounts: Mutex::new(HashMap::new()),
        })
    }

    /// 用指定的运行时目录（测试用）。
    pub fn with_socket_dir(dir: impl Into<std::path::PathBuf>) -> Result<Self, EntryError> {
        Ok(Self {
            client: Client::with_socket_dir(dir).map_err(map_error)?,
            mounts: Mutex::new(HashMap::new()),
        })
    }

    pub fn client(&self) -> &Client {
        &self.client
    }

    /// URI → 已连接的挂载 + 路径。
    pub fn mounted(&self, uri: &str) -> Result<(Arc<Mounted>, VfsPath), EntryError> {
        let address = address_of(uri)?;
        let key = address.spec.stable_key();
        if let Some(m) = self.mounts.lock().unwrap().get(&key) {
            return Ok((m.clone(), address.path));
        }
        let mounted = self.client.mount(address.spec).map_err(map_error)?;
        self.mounts.lock().unwrap().insert(key, mounted.clone());
        Ok((mounted, address.path))
    }

    /// 一次属性查询。
    pub fn info(&self, uri: &str) -> Result<FileInfo, EntryError> {
        self.info_with(uri, AttrSet::ALL)
    }

    pub fn info_with(&self, uri: &str, attrs: AttrSet) -> Result<FileInfo, EntryError> {
        let (mounted, path) = self.mounted(uri)?;
        mounted.query(&path, attrs).map_err(map_error)
    }

    /// 这个地址现在存在吗（任何错误都当"不存在"）。
    pub fn exists(&self, uri: &str) -> bool {
        self.info_with(uri, AttrSet::KIND).is_ok()
    }

    /// 是不是目录。查不到时按"不是"处理，让调用方去开上级目录。
    pub fn is_dir(&self, uri: &str) -> bool {
        self.info_with(uri, AttrSet::KIND)
            .map(|info| info.kind.is_dir())
            .unwrap_or(false)
    }

    /// 一次读完一个目录（小目录/测试用；大目录用 [`Fs::listing`]）。
    pub fn list(&self, uri: &str) -> Result<Vec<FileInfo>, EntryError> {
        let mut listing = self.listing(uri)?;
        let mut rows = Vec::new();
        loop {
            match listing.recv_timeout(std::time::Duration::from_secs(60)) {
                Ok(mojia_vfs::ListingEvent::Rows(batch)) => rows.extend(batch),
                Ok(mojia_vfs::ListingEvent::Progress(_)) => {}
                Ok(mojia_vfs::ListingEvent::End(_)) => return Ok(rows),
                Ok(mojia_vfs::ListingEvent::Failed(error)) => return Err(map_error(error)),
                Err(mojia_vfs::WaitError::Timeout) => {
                    return Err(EntryError {
                        kind: EntryErrorKind::Other,
                        message: "枚举超时".to_string(),
                    })
                }
                Err(mojia_vfs::WaitError::Closed) => {
                    return Err(EntryError {
                        kind: EntryErrorKind::NotMounted,
                        message: "枚举中途断开".to_string(),
                    })
                }
            }
        }
    }

    /// 建目录。
    pub fn mkdir(&self, uri: &str) -> Result<(), EntryError> {
        let (mounted, path) = self.mounted(uri)?;
        mounted.mkdir(&path).map_err(map_error)
    }

    /// 改名（同 mount 内）。跨 mount 请用 [`Fs::move_to`]。
    pub fn rename(&self, from: &str, to: &str) -> Result<(), EntryError> {
        let (mounted, from_path) = self.mounted(from)?;
        let to_address = address_of(to)?;
        let to_path = to_address.path;
        mounted.rename(&from_path, &to_path).map_err(map_error)
    }

    /// 删除（文件或**空**目录）。递归删除由调用方遍历——后端不偷偷展开。
    pub fn delete(&self, uri: &str) -> Result<(), EntryError> {
        let (mounted, path) = self.mounted(uri)?;
        mounted.delete(&path).map_err(map_error)
    }

    /// 移到回收站（可以跨目录；不同 mount 的条目分别处理）。
    pub fn trash(&self, uris: &[String]) -> Result<(), EntryError> {
        for uri in uris {
            let (mounted, path) = self.mounted(uri)?;
            mounted.trash(&[path]).map_err(map_error)?;
        }
        Ok(())
    }

    /// 复制/移动一个条目（同 mount 走服务端语义，跨 mount 走 transfer）。
    pub fn copy_or_move(
        &self,
        from: &str,
        to: &str,
        mode: mojia_vfs::TransferMode,
    ) -> Result<(), EntryError> {
        let (from_mounted, from_path) = self.mounted(from)?;
        let (to_mounted, to_path) = self.mounted(to)?;
        let plan = mojia_vfs::TransferPlan {
            items: vec![mojia_vfs::TransferItem {
                from: mojia_vfs::Location::new(from_mounted.id(), from_path),
                to: mojia_vfs::Location::new(to_mounted.id(), to_path),
            }],
            mode,
            on_conflict: mojia_vfs::ConflictPolicy::Skip,
        };
        // 走客户端而不是 to_mounted：跨 mount 时客户端要在两个 worker 之间搬字节
        let report = self
            .client
            .transfer(plan)
            .map_err(map_error)?
            .finish()
            .map_err(map_error)?;
        match report.items.into_iter().next() {
            Some(mojia_vfs::TransferOutcome::Done { .. }) => Ok(()),
            Some(mojia_vfs::TransferOutcome::Skipped) => Err(EntryError {
                kind: EntryErrorKind::Other,
                message: "目标已存在".to_string(),
            }),
            Some(mojia_vfs::TransferOutcome::Failed(error)) => Err(map_error(error)),
            None => Err(EntryError {
                kind: EntryErrorKind::Other,
                message: "传输没有结果".to_string(),
            }),
        }
    }

    /// 开始枚举（流式）。错误在**建立时**就返回，不会变成异步错误。
    pub fn listing(&self, uri: &str) -> Result<Listing, EntryError> {
        let (mounted, path) = self.mounted(uri)?;
        mounted.listing(&path, AttrSet::BASIC).map_err(map_error)
    }
}

/// URI → `(spec, path)`。
///
/// `file://` 单独处理：VFS 的本地挂载没有 scheme（地址就是路径），
/// 但对外（书签、D-Bus、GTK）仍然用 `file://`。
pub fn address_of(uri: &str) -> Result<Address, EntryError> {
    if uri.starts_with("file://") {
        let (path, _host) = glib::filename_from_uri(uri).map_err(|_| EntryError {
            kind: EntryErrorKind::Other,
            message: format!("解不开的 file:// 地址：{uri}"),
        })?;
        let text = path.to_str().ok_or_else(|| EntryError {
            kind: EntryErrorKind::Other,
            message: format!("非 UTF-8 路径：{}", path.display()),
        })?;
        let path = VfsPath::parse(text).map_err(|e| EntryError {
            kind: EntryErrorKind::Other,
            message: e.to_string(),
        })?;
        return Ok(Address::new(MountSpec::local(), path));
    }
    if !uri.contains("://") && uri.starts_with('/') {
        let path = VfsPath::parse(uri).map_err(|e| EntryError {
            kind: EntryErrorKind::Other,
            message: e.to_string(),
        })?;
        return Ok(Address::new(MountSpec::local(), path));
    }
    Address::parse(uri).map_err(|e| EntryError {
        kind: EntryErrorKind::Other,
        message: e.to_string(),
    })
}

/// `(spec, path)` → URI。
pub fn uri_of(spec: &MountSpec, path: &VfsPath) -> String {
    if spec.backend == mojia_vfs::BackendId::Local {
        if let Ok(uri) = glib::filename_to_uri(path.as_str(), None::<&str>) {
            return uri.to_string();
        }
    }
    spec.to_uri(path)
}

/// 父目录 URI + 一个名字 → 子条目 URI。
pub fn join(parent_uri: &str, name: &str) -> Result<String, EntryError> {
    let address = address_of(parent_uri)?;
    let child = address.path.join(name).map_err(|e| EntryError {
        kind: EntryErrorKind::Other,
        message: e.to_string(),
    })?;
    Ok(uri_of(&address.spec, &child))
}

/// 目标是否存在（`NotFound` 是"不存在"，不是错误）。
pub fn exists_strict(uri: &str) -> Result<bool, EntryError> {
    match shared()?.info_with(uri, AttrSet::KIND) {
        Ok(_) => Ok(true),
        Err(error) if error.kind == EntryErrorKind::Missing => Ok(false),
        Err(error) => Err(error),
    }
}

/// VFS 的错误 → 界面要的四大类。
pub fn map_error(error: VfsError) -> EntryError {
    let kind = match error.kind {
        ErrorKind::NotFound => EntryErrorKind::Missing,
        ErrorKind::NotMounted => EntryErrorKind::NotMounted,
        ErrorKind::PermissionDenied | ErrorKind::AuthRequired | ErrorKind::AuthFailed => {
            EntryErrorKind::PermissionDenied
        }
        _ => EntryErrorKind::Other,
    };
    EntryError {
        kind,
        message: error.message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_uris_become_local_addresses() {
        let a = address_of("file:///tmp/a%20b.txt").unwrap();
        assert_eq!(a.spec, MountSpec::local());
        assert_eq!(a.path.as_str(), "/tmp/a b.txt");
        // 再渲染回去还是同一个 URI
        assert_eq!(uri_of(&a.spec, &a.path), "file:///tmp/a%20b.txt");
    }

    #[test]
    fn plain_paths_are_local_too() {
        let a = address_of("/etc/hostname").unwrap();
        assert_eq!(a.spec, MountSpec::local());
        assert_eq!(a.path.as_str(), "/etc/hostname");
    }

    #[test]
    fn remote_uris_keep_their_scheme() {
        let a = address_of("sftp://alice@nas:2222/home/alice").unwrap();
        assert_eq!(a.path.as_str(), "/home/alice");
        assert_eq!(uri_of(&a.spec, &a.path), "sftp://alice@nas:2222/home/alice");
    }

    #[test]
    fn errors_are_folded_into_four_buckets() {
        let missing = map_error(VfsError::of(ErrorKind::NotFound));
        assert_eq!(missing.kind, EntryErrorKind::Missing);
        let not_mounted = map_error(VfsError::of(ErrorKind::NotMounted));
        assert_eq!(not_mounted.kind, EntryErrorKind::NotMounted);
        let denied = map_error(VfsError::of(ErrorKind::AuthFailed));
        assert_eq!(denied.kind, EntryErrorKind::PermissionDenied);
        let other = map_error(VfsError::of(ErrorKind::Io));
        assert_eq!(other.kind, EntryErrorKind::Other);
    }
}
