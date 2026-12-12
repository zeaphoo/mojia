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
    let fs = Fs::new()?;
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
