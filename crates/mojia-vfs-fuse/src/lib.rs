//! mojia-vfs 的 FUSE **只读**视图：把同一个命名空间投影给外部程序。
//!
//! 为什么是 FUSE（`docs/25` §4.5）：外部程序只能吃本地路径或它自己解析的 URI。
//! GIMP 解析 `sftp://` 用的是它进程里的 GIO = gvfs，那是**另一次连接**，不是我们的
//! 挂载。FUSE 是唯一"既不进别人进程、又不限程序类型"的桥。
//!
//! 它是**投影**，不是第二套文件系统：底下就是 `mojia_vfs::Client`，同一个 `vfsd`、
//! 同一批 worker、同一套凭据与事件。这个 crate 里没有一行连接逻辑。
//!
//! 只读：`open` 带写标志一律 `EROFS`；后端本来就不支持的动作 `ENOSYS`。
//! 写视图（`Caps.write` 满足时）不在这个 crate 的野心内——它要单独定语义。
//!
//! ## 布局
//!
//! ```text
//! <mountpoint>/                          ← 视图根，inode 1
//!   sftp://alice@nas/                    ← vfsd 挂载表里的每一项，一个目录
//!     home/alice/…
//!   file:///home/ubuntu/                 ← local 也是一个挂载（`docs/25` §4.2）
//! ```

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use fuser::{
    FileAttr, FileType, Filesystem, MountOption, ReplyAttr, ReplyData, ReplyDirectory, ReplyEmpty,
    ReplyEntry, ReplyOpen, Request, Session,
};
use mojia_vfs::{Client, ListingEvent, Mounted};
use mojia_vfs_proto::{AttrSet, EntryKind, ErrorKind, FileInfo, OpenMode, VfsPath};

const ROOT_INO: u64 = 1;
const TTL: Duration = Duration::from_secs(1);

struct Opened {
    file: mojia_vfs::File,
}

pub struct View {
    client: Client,
    /// 视图根下每个目录名对应的挂载。**每次 readdir 重读**挂载表——
    /// 视图内容必须与 `vfsd` 的挂载表一致（V4 验收④），缓存会骗人。
    mounts: Vec<(String, Arc<Mounted>)>,
    /// FUSE 的回调只给 inode，所以要从 inode 回到视图路径。
    paths: HashMap<u64, String>,
    handles: HashMap<u64, Opened>,
    next_handle: u64,
}

impl View {
    pub fn new(client: Client) -> Self {
        let mut paths = HashMap::new();
        paths.insert(ROOT_INO, "/".to_string());
        Self {
            client,
            mounts: Vec::new(),
            paths,
            handles: HashMap::new(),
            next_handle: 1,
        }
    }

    /// 把视图挂到 `mountpoint`，会话在后台线程里跑。
    ///
    /// 返回的 `Live` drop 即卸载。
    pub fn mount(self, mountpoint: &Path) -> std::io::Result<Live> {
        let options = vec![
            MountOption::RO,
            MountOption::FSName("mojia-vfs".into()),
            MountOption::Subtype("mojia".into()),
            // 让内核按 `perm` 判权限：外部程序看到的 uid/gid/权限就是真实的
            MountOption::DefaultPermissions,
        ];
        let mut session = Session::new(self, mountpoint, &options)?;
        let mountpoint = mountpoint.to_path_buf();
        let handle = std::thread::spawn(move || {
            let _ = session.run();
        });
        Ok(Live {
            mountpoint,
            handle: Some(handle),
        })
    }

    /// 视图路径 → inode，顺手记住反查表。
    fn ino(&mut self, view_path: &str) -> u64 {
        let ino = ino_of(view_path);
        if ino == ROOT_INO {
            return ROOT_INO;
        }
        self.paths.insert(ino, view_path.to_string());
        ino
    }

    fn path_of(&self, ino: u64) -> Option<String> {
        self.paths.get(&ino).cloned()
    }

    /// 视图路径 → `(挂载, 挂载内路径)`。根目录返回 `None`。
    fn resolve(&self, view_path: &str) -> Option<(Arc<Mounted>, VfsPath)> {
        let trimmed = view_path.trim_start_matches('/');
        if trimmed.is_empty() {
            return None;
        }
        let (name, rest) = match trimmed.split_once('/') {
            Some((name, rest)) => (name, rest),
            None => (trimmed, ""),
        };
        let mounted = self
            .mounts
            .iter()
            .find(|(view, _)| view == name)
            .map(|(_, mounted)| mounted.clone())?;
        let inner = if rest.is_empty() {
            VfsPath::root()
        } else {
            VfsPath::new(&format!("/{rest}")).ok()?
        };
        Some((mounted, inner))
    }

    fn refresh_mounts(&mut self) {
        let Ok(entries) = self.client.mounts() else {
            return;
        };
        let mut mounts = Vec::new();
        for entry in entries {
            // 挂载表里可能有我们拿不到句柄的（worker 刚挂/刚死）：跳过，不整体失败
            if let Ok(mounted) = self.client.mount(entry.spec.clone()) {
                mounts.push((view_name(&entry.spec), mounted));
            }
        }
        self.mounts = mounts;
    }

    fn attr_of(&self, ino: u64, info: &FileInfo) -> FileAttr {
        let (kind, perm) = match info.kind {
            EntryKind::Dir => (FileType::Directory, 0o555),
            EntryKind::Symlink => (FileType::Symlink, 0o777),
            EntryKind::File | EntryKind::Other => (FileType::RegularFile, 0o444),
        };
        let size = info.size.unwrap_or(0);
        let time = to_system_time(info.mtime);
        FileAttr {
            ino,
            size,
            blocks: size.div_ceil(512),
            atime: time,
            mtime: time,
            ctime: time,
            crtime: time,
            kind,
            perm,
            nlink: if kind == FileType::Directory { 2 } else { 1 },
            uid: unsafe { libc::getuid() },
            gid: unsafe { libc::getgid() },
            rdev: 0,
            blksize: 4096,
            flags: 0,
        }
    }
}

/// 一个挂载在视图里的名字：`sftp://alice@nas/` → `sftp---alice@nas`。
///
/// 只留不能出现在文件名里的东西换掉；名字要稳定（同一挂载永远同一个目录名）。
pub fn view_name(spec: &mojia_vfs_proto::MountSpec) -> String {
    let uri = spec.to_uri(&VfsPath::root());
    // `local` 的根就是文件系统根：给个说人话的名字
    if uri == "/" {
        return "local".to_string();
    }
    let mut name: String = uri
        .chars()
        .map(|c| if c == '/' { '-' } else { c })
        .filter(|c| !matches!(c, '\0'))
        .collect();
    while name.ends_with('-') {
        name.pop();
    }
    if name.is_empty() {
        "mount".to_string()
    } else {
        name
    }
}

fn to_system_time(time: Option<mojia_vfs_proto::Timestamp>) -> SystemTime {
    let Some(time) = time else {
        return UNIX_EPOCH;
    };
    let nanos = u32::min(time.nanos, 999_999_999);
    if time.secs >= 0 {
        UNIX_EPOCH + Duration::new(time.secs as u64, nanos)
    } else {
        UNIX_EPOCH
            .checked_sub(Duration::new(time.secs.unsigned_abs(), nanos))
            .unwrap_or(UNIX_EPOCH)
    }
}

/// 视图路径 → inode。只读视图不做 inode 复用：同一路径永远同一 inode。
fn ino_of(view_path: &str) -> u64 {
    if view_path == "/" {
        return ROOT_INO;
    }
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in view_path.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    // 0/1 是 FUSE 保留的
    if hash < 2 {
        hash + 2
    } else {
        hash
    }
}

/// `ErrorKind` → errno。**如实**：不支持是 `ENOSYS`，只读是 `EROFS`。
fn errno(error: &mojia_vfs_proto::Error) -> i32 {
    match error.kind {
        ErrorKind::NotFound | ErrorKind::NotADirectory => libc::ENOENT,
        ErrorKind::AlreadyExists => libc::EEXIST,
        ErrorKind::IsADirectory => libc::EISDIR,
        ErrorKind::NotEmpty => libc::ENOTEMPTY,
        ErrorKind::PermissionDenied | ErrorKind::AuthRequired | ErrorKind::AuthFailed => {
            libc::EACCES
        }
        ErrorKind::ReadOnly => libc::EROFS,
        ErrorKind::NotSupported => libc::ENOSYS,
        ErrorKind::NotMounted => libc::ENODEV,
        ErrorKind::Busy => libc::EBUSY,
        ErrorKind::Cancelled => libc::EINTR,
        ErrorKind::HostUnreachable => libc::EHOSTUNREACH,
        ErrorKind::Timeout | ErrorKind::Retry => libc::ETIMEDOUT,
        ErrorKind::Io | ErrorKind::Other => libc::EIO,
    }
}

impl Filesystem for View {
    fn lookup(&mut self, _req: &Request<'_>, parent: u64, name: &OsStr, reply: ReplyEntry) {
        let Some(name) = name.to_str() else {
            return reply.error(libc::EINVAL);
        };
        self.refresh_mounts();
        let Some(parent_path) = self.path_of(parent) else {
            return reply.error(libc::ESTALE);
        };
        let child = join_view(&parent_path, name);

        // 视图根下面就是"每个挂载一个目录"
        if parent == ROOT_INO {
            return match self.mounts.iter().find(|(view, _)| view == name) {
                Some((_, mounted)) => match mounted.query(&VfsPath::root(), AttrSet::BASIC) {
                    Ok(info) => {
                        let ino = self.ino(&child);
                        reply.entry(&TTL, &self.attr_of(ino, &info), 0);
                    }
                    Err(error) => reply.error(errno(&error)),
                },
                None => reply.error(libc::ENOENT),
            };
        }

        let Some((mounted, base)) = self.resolve(&parent_path) else {
            return reply.error(libc::ENOENT);
        };
        let Ok(path) = base.join(name) else {
            return reply.error(libc::EINVAL);
        };
        match mounted.query(&path, AttrSet::BASIC | AttrSet::MTIME) {
            Ok(info) => {
                let ino = self.ino(&child);
                reply.entry(&TTL, &self.attr_of(ino, &info), 0);
            }
            Err(error) => reply.error(errno(&error)),
        }
    }

    fn getattr(&mut self, _req: &Request<'_>, ino: u64, _fh: Option<u64>, reply: ReplyAttr) {
        if ino == ROOT_INO {
            return reply.attr(&TTL, &root_attr());
        }
        self.refresh_mounts();
        let Some(view_path) = self.path_of(ino) else {
            return reply.error(libc::ESTALE);
        };
        let Some((mounted, inner)) = self.resolve(&view_path) else {
            return reply.error(libc::ENOENT);
        };
        match mounted.query(&inner, AttrSet::BASIC | AttrSet::MTIME) {
            Ok(info) => reply.attr(&TTL, &self.attr_of(ino, &info)),
            Err(error) => reply.error(errno(&error)),
        }
    }

    fn readdir(
        &mut self,
        _req: &Request<'_>,
        ino: u64,
        _fh: u64,
        offset: i64,
        mut reply: ReplyDirectory,
    ) {
        self.refresh_mounts();
        let Some(view_path) = self.path_of(ino) else {
            return reply.error(libc::ESTALE);
        };

        let mut rows: Vec<(u64, FileType, String)> = vec![
            (ino, FileType::Directory, ".".to_string()),
            (
                parent_ino(&view_path),
                FileType::Directory,
                "..".to_string(),
            ),
        ];

        if ino == ROOT_INO {
            for (view, _) in self.mounts.clone() {
                let child = join_view("/", &view);
                let child_ino = self.ino(&child);
                rows.push((child_ino, FileType::Directory, view));
            }
        } else {
            let Some((mounted, inner)) = self.resolve(&view_path) else {
                return reply.error(libc::ENOENT);
            };
            let Ok(mut listing) = mounted.listing(&inner, AttrSet::BASIC) else {
                return reply.error(libc::EIO);
            };
            // 枚举是流式的（64/512 分批 + 250ms 合并），这里一次读干：
            // FUSE 的 readdir 是同步的，分页由 offset 负责。
            let mut entries = Vec::new();
            loop {
                match listing.recv_timeout(Duration::from_secs(5)) {
                    Ok(ListingEvent::Rows(rows_in)) => entries.extend(rows_in),
                    Ok(ListingEvent::Progress(_)) => {}
                    Ok(ListingEvent::End(_)) => break,
                    Ok(ListingEvent::Failed(_)) => break,
                    // 超时/断链：已经拿到的先给出去，剩下的下次再说
                    Err(_) => break,
                }
            }
            if entries.is_empty() && listing_error(&mut listing) {
                return reply.error(libc::EIO);
            }
            for info in entries {
                let child = join_view(&view_path, &info.name);
                let child_ino = self.ino(&child);
                let kind = if info.kind == EntryKind::Dir {
                    FileType::Directory
                } else if info.kind == EntryKind::Symlink {
                    FileType::Symlink
                } else {
                    FileType::RegularFile
                };
                rows.push((child_ino, kind, info.name));
            }
        }

        for (i, (child, kind, name)) in rows.iter().enumerate().skip(offset.max(0) as usize) {
            // 满了就停：内核会用最后一个 offset 再问一次
            if reply.add(*child, (i + 1) as i64, *kind, name) {
                break;
            }
        }
        reply.ok();
    }

    fn open(&mut self, _req: &Request<'_>, ino: u64, flags: i32, reply: ReplyOpen) {
        if flags & (libc::O_WRONLY | libc::O_RDWR | libc::O_TRUNC | libc::O_APPEND) != 0 {
            // 只读视图：外部程序要写就如实报 EROFS（V4 验收③）
            return reply.error(libc::EROFS);
        }
        let Some(view_path) = self.path_of(ino) else {
            return reply.error(libc::ESTALE);
        };
        let Some((mounted, inner)) = self.resolve(&view_path) else {
            return reply.error(libc::ENOENT);
        };
        match mounted.open(&inner, OpenMode::READ) {
            Ok(file) => {
                let fh = self.next_handle;
                self.next_handle += 1;
                self.handles.insert(fh, Opened { file });
                reply.opened(fh, libc::O_RDONLY as u32);
            }
            Err(error) => reply.error(errno(&error)),
        }
    }

    fn read(
        &mut self,
        _req: &Request<'_>,
        _ino: u64,
        fh: u64,
        offset: i64,
        size: u32,
        _flags: i32,
        _lock_owner: Option<u64>,
        reply: ReplyData,
    ) {
        use std::io::{Read, Seek, SeekFrom};
        let Some(opened) = self.handles.get_mut(&fh) else {
            return reply.error(libc::EBADF);
        };
        if let Err(error) = opened.file.seek(SeekFrom::Start(offset.max(0) as u64)) {
            let _ = error;
            return reply.error(libc::EIO);
        }
        let mut buffer = vec![0u8; size as usize];
        match opened.file.read(&mut buffer) {
            Ok(n) => reply.data(&buffer[..n]),
            Err(_) => reply.error(libc::EIO),
        }
    }

    fn release(
        &mut self,
        _req: &Request<'_>,
        _ino: u64,
        fh: u64,
        _flags: i32,
        _lock_owner: Option<u64>,
        _flush: bool,
        reply: ReplyEmpty,
    ) {
        // 句柄是协议里显式的一帧（`docs/25` B4），drop 就会发 `Close`
        self.handles.remove(&fh);
        reply.ok();
    }

    fn readlink(&mut self, _req: &Request<'_>, ino: u64, reply: ReplyData) {
        let Some(view_path) = self.path_of(ino) else {
            return reply.error(libc::ESTALE);
        };
        let Some((mounted, inner)) = self.resolve(&view_path) else {
            return reply.error(libc::ENOENT);
        };
        match mounted.query(&inner, AttrSet::SYMLINK_TARGET) {
            Ok(info) => match info.target {
                Some(target) => reply.data(target.as_bytes()),
                None => reply.error(libc::EINVAL),
            },
            Err(error) => reply.error(errno(&error)),
        }
    }

    fn statfs(&mut self, _req: &Request<'_>, _ino: u64, reply: fuser::ReplyStatfs) {
        // 后端给不出真实容量（`Limits` 是名字/路径上限，不是磁盘），不编数字
        reply.statfs(0, 0, 0, 0, 0, 4096, 255, 0);
    }
}

/// 枚举失败过没有。`Listing` 的失败已经通过 `Failed` 事件报过，
/// 这里只需要一个"是不是空目录 vs 是不是出错"的区分。
fn listing_error(listing: &mut mojia_vfs::Listing) -> bool {
    !listing.is_finished()
}

/// `..` 的 inode：挂载根（`/<name>`）的父是视图根，其余按路径上一级。
fn parent_ino(view_path: &str) -> u64 {
    if view_path == "/" {
        return ROOT_INO;
    }
    match view_path.rsplit_once('/') {
        Some(("", _)) | None => ROOT_INO,
        Some((parent, _)) => ino_of(parent),
    }
}

fn join_view(parent: &str, name: &str) -> String {
    if parent == "/" {
        format!("/{name}")
    } else {
        format!("{parent}/{name}")
    }
}

fn root_attr() -> FileAttr {
    FileAttr {
        ino: ROOT_INO,
        size: 0,
        blocks: 0,
        atime: UNIX_EPOCH,
        mtime: UNIX_EPOCH,
        ctime: UNIX_EPOCH,
        crtime: UNIX_EPOCH,
        kind: FileType::Directory,
        perm: 0o555,
        nlink: 2,
        uid: unsafe { libc::getuid() },
        gid: unsafe { libc::getgid() },
        rdev: 0,
        blksize: 4096,
        flags: 0,
    }
}

/// 挂载点活着 = 视图在跑；drop 即卸载。
pub struct Live {
    mountpoint: std::path::PathBuf,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Live {
    pub fn mountpoint(&self) -> &Path {
        &self.mountpoint
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        // 卸载会让会话线程的 `run()` 返回
        let _ = std::process::Command::new("fusermount3")
            .arg("-u")
            .arg("-z")
            .arg(&self.mountpoint)
            .status();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mojia_vfs_proto::{ConflictPolicy, Error, ErrorKind, MountSpec};

    #[test]
    fn view_names_are_stable_and_shell_safe() {
        let spec = MountSpec::new(mojia_vfs_proto::BackendId::Sftp)
            .with("user", "alice")
            .with("host", "nas");
        assert_eq!(view_name(&spec), "sftp:--alice@nas");
        // 同一个挂载永远同一个名字（视图目录名不能每次刷新都变）
        assert_eq!(view_name(&spec), view_name(&spec));
        // local 的根就是文件系统根，给它一个说人话的名字
        assert_eq!(view_name(&MountSpec::local()), "local");
    }

    #[test]
    fn capabilities_become_errno_honestly() {
        // 只读后端 → EROFS；后端不支持 → ENOSYS。这两条是 V4 验收③
        assert_eq!(errno(&Error::new(ErrorKind::ReadOnly, "")), libc::EROFS);
        assert_eq!(
            errno(&Error::new(ErrorKind::NotSupported, "")),
            libc::ENOSYS
        );
        assert_eq!(errno(&Error::new(ErrorKind::NotFound, "")), libc::ENOENT);
        assert_eq!(errno(&Error::new(ErrorKind::NotMounted, "")), libc::ENODEV);
        let _ = ConflictPolicy::Skip;
    }

    #[test]
    fn inodes_are_stable_and_never_collide_with_root() {
        assert_eq!(ino_of("/"), ROOT_INO);
        assert_eq!(ino_of("/local/tmp"), ino_of("/local/tmp"));
        assert_ne!(ino_of("/local/tmp"), ino_of("/local/tmp2"));
        assert!(ino_of("/x") > 1);
    }
}
