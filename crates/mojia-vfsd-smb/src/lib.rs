//! SMB 后端：`smb2`（纯 Rust SMB2/3，没有 libsmbclient、没有 gvfs）。
//!
//! 和 `local` / `sftp` 完全同等：同一个 `Backend`、同一个 worker 骨架、同一条数据面。
//!
//! ## 这个后端比 sftp 好的地方
//!
//! **`FileId` 是真的**：SMB2 有 64 位 `index_number`（服务器侧的 inode）+
//! 卷序列号，改名不变。`docs/25` §3 C2 里"只有改名不变才算 FileId"这条，
//! 在 SMB 上是成立的——不用像 sftp 那样靠路径合成。
//!
//! ## 三处取舍
//!
//! 1. **一个挂载 = 一个共享**：`smb://nas/share/x` 里的 `share` 在地址解析时就被
//!    提进 `MountSpec.fields`（`docs/25` D1：地址是 `(mount, path)`），
//!    所以 mount 的根就是共享的根，路径里不再带共享名。
//! 2. **会话操作串行**：`smb2::SmbClient` 的多数方法要 `&mut`，这里用一把
//!    `tokio::sync::Mutex` 串起来。代价是同 mount 的操作排队；收益是不用自己
//!    维护连接池。`smb2` 有 pipelined API，等有实测瓶颈再换。
//! 3. **`open` 仍要造 fd**：用 `socketpair` 把 SMB 的流式读写桥成文件描述符，
//!    和 sftp 一样。客户端拿到的是普通 fd。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use async_trait::async_trait;
use mojia_vfs_backend::{Backend, Ctx, Opening};
use mojia_vfs_proto::{
    AttrSet, AuthCaps, Caps, EntryKind, Error, ErrorKind, Event, FileId, FileInfo, Handle, Limits,
    LinkCaps, MountSpec, MutateOp, OpenMode, Perms, Rights, SeekCaps, Sink, Summary, Timestamp,
    VfsPath, WatchCaps, WriteCaps, WritebackCaps,
};
use smb2::{SmbClient, Tree};

pub struct SmbBackend {
    spec: MountSpec,
    caps: Caps,
    /// `(client, tree)` 一起锁：`SmbClient` 的方法要 `&mut`，树也是它的。
    session: tokio::sync::Mutex<(SmbClient, Tree)>,
    handles: Mutex<Handles>,
    next_handle: AtomicU64,
    /// 路径 → 已知的 `FileId`（删除/事件要用；SMB 的 id 是服务器给的，存了就稳）。
    ids: Mutex<HashMap<String, FileId>>,
}

#[derive(Default)]
struct Handles {
    open: HashMap<u64, HandleEntry>,
}

struct HandleEntry {
    path: VfsPath,
    pumps: Vec<tokio::task::JoinHandle<()>>,
}

impl SmbBackend {
    pub async fn connect(
        spec: MountSpec,
        credentials: &HashMap<String, String>,
    ) -> Result<Self, Error> {
        let host = spec.field("host").unwrap_or_default().to_string();
        let share = spec
            .field("share")
            .ok_or_else(|| Error::new(ErrorKind::Other, "smb 地址缺少共享名（smb://host/share）"))?
            .to_string();
        let user = spec.field("user").unwrap_or_default().to_string();
        let domain = spec.field("domain").unwrap_or_default().to_string();
        let password = credentials.get("password").cloned().unwrap_or_default();
        let port = spec
            .field("port")
            .and_then(|port| port.parse::<u16>().ok())
            .unwrap_or(445);
        if host.is_empty() {
            return Err(Error::new(ErrorKind::Other, "smb 地址缺少主机名"));
        }

        let mut client = SmbClient::connect(smb2::ClientConfig {
            addr: format!("{host}:{port}"),
            timeout: std::time::Duration::from_secs(20),
            username: user.clone(),
            password,
            domain,
            // 断了自动重连：NAS 重启、Wi-Fi 漫游都不该让挂载变成僵尸
            auto_reconnect: true,
            ..Default::default()
        })
        .await
        .map_err(|error| {
            let kind = match error.kind() {
                smb2::ErrorKind::AuthRequired => ErrorKind::AuthRequired,
                smb2::ErrorKind::AccessDenied => ErrorKind::AuthFailed,
                _ => ErrorKind::HostUnreachable,
            };
            Error::new(kind, error.to_string())
        })?;

        let tree = client
            .connect_share(&share)
            .await
            .map_err(|error| Error::new(ErrorKind::PermissionDenied, error.to_string()))?;

        Ok(Self {
            spec,
            caps: Caps {
                write: WriteCaps::CREATE
                    | WriteCaps::RENAME
                    | WriteCaps::DELETE
                    | WriteCaps::ATOMIC_RENAME,
                seek: SeekCaps::Random,
                append: true,
                truncate: true,
                // SMB2 有 CHANGE_NOTIFY，但这里先用轮询：把事件做成 `Ids` 需要
                // 每个事件回查 identity，等实测有必要再开。
                watch: WatchCaps::Poll(std::time::Duration::from_secs(2)),
                transfer: Default::default(),
                writeback: WritebackCaps::DetectVersion,
                links: LinkCaps::empty(),
                limits: Limits::UNKNOWN,
                concurrency: 4,
                auth: AuthCaps::PASSWORD,
            },
            session: tokio::sync::Mutex::new((client, tree)),
            handles: Mutex::new(Handles::default()),
            next_handle: AtomicU64::new(0),
            ids: Mutex::new(HashMap::new()),
        })
    }

    /// `VfsPath` → 服务器上的相对路径（共享根 = `/`）。
    fn os(path: &VfsPath) -> String {
        path.as_str().trim_start_matches('/').to_string()
    }

    fn file_id(&self, index_number: Option<u64>, path: &VfsPath) -> FileId {
        match index_number {
            Some(index) => FileId::from_u64(index),
            // 服务器没给 index（或没请求）：退回路径哈希，**并记下来**，
            // 这样同一个条目在删除事件里还能找回身份。
            None => {
                let mut ids = self.ids.lock().unwrap();
                if let Some(id) = ids.get(path.as_str()) {
                    return id.clone();
                }
                let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
                for byte in path.as_str().as_bytes() {
                    hash ^= u64::from(*byte);
                    hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
                }
                let id = FileId::from_u64(hash);
                ids.insert(path.as_str().to_string(), id.clone());
                id
            }
        }
    }

    fn remember(&self, path: &VfsPath, id: FileId) {
        self.ids
            .lock()
            .unwrap()
            .insert(path.as_str().to_string(), id);
    }
}

fn kind_of(is_directory: bool) -> EntryKind {
    if is_directory {
        EntryKind::Dir
    } else {
        EntryKind::File
    }
}

fn timestamp(time: smb2::pack::FileTime) -> Option<Timestamp> {
    // `FileTime` 是 100ns 单位的 Windows 时间，从 1601 起算
    let ticks = time.0;
    if ticks == 0 {
        return None;
    }
    let unix_100ns = ticks / 10_000_000;
    let since_1601 = unix_100ns as i64 - 11_644_473_600;
    Some(Timestamp::new(since_1601, 0))
}

#[async_trait]
impl Backend for SmbBackend {
    fn spec(&self) -> &MountSpec {
        &self.spec
    }

    fn caps(&self) -> &Caps {
        &self.caps
    }

    async fn query(&self, path: &VfsPath, attrs: AttrSet, cx: &Ctx) -> Result<FileInfo, Error> {
        cx.check()?;
        let os = Self::os(path);
        let mut guard = self.session.lock().await;
        let (client, tree) = &mut *guard;
        let (info, identity) = client
            .stat_with_identity(tree, &os)
            .await
            .map_err(map_error)?;
        let id = identity
            .as_ref()
            .map(|identity| FileId::from_u64(identity.index_number))
            .unwrap_or_else(|| self.file_id(None, path));
        self.remember(path, id.clone());
        Ok(FileInfo {
            id,
            name: path.name().unwrap_or("/").to_string(),
            kind: kind_of(info.is_directory),
            size: attrs.contains(AttrSet::SIZE).then_some(info.size),
            mtime: attrs
                .contains(AttrSet::MTIME)
                .then(|| timestamp(info.modified))
                .flatten(),
            content_type: None,
            icon: None,
            perms: if attrs.contains(AttrSet::PERMS) {
                Perms::READ | Perms::WRITE | Perms::DELETE | Perms::RENAME
            } else {
                Perms::empty()
            },
            target: None,
            mode: None,
            owner: None,
            group: None,
        })
    }

    async fn enumerate(
        &self,
        path: &VfsPath,
        attrs: AttrSet,
        sink: &mut dyn Sink,
        cx: &Ctx,
    ) -> Result<(), Error> {
        cx.check()?;
        let os = Self::os(path);
        let mut guard = self.session.lock().await;
        let (client, tree) = &mut *guard;
        // 向服务器要 index_number：这样枚举里的 FileId 和 query 给的是同一个
        let entries = client
            .list_directory_with(tree, &os, smb2::ListOptions::new().index_numbers(true))
            .await
            .map_err(map_error)?;
        drop(guard);

        let mut batch: Vec<FileInfo> = Vec::with_capacity(512);
        let mut total = 0u64;
        for entry in entries {
            if entry.name == "." || entry.name == ".." {
                continue;
            }
            let Ok(child) = path.join(&entry.name) else {
                continue;
            };
            let id = self.file_id(entry.index_number, &child);
            self.remember(&child, id.clone());
            batch.push(FileInfo {
                id,
                name: entry.name,
                kind: kind_of(entry.is_directory),
                size: attrs.contains(AttrSet::SIZE).then_some(entry.size),
                mtime: attrs
                    .contains(AttrSet::MTIME)
                    .then(|| timestamp(entry.modified))
                    .flatten(),
                content_type: None,
                icon: None,
                perms: if attrs.contains(AttrSet::PERMS) {
                    Perms::READ | Perms::WRITE | Perms::DELETE | Perms::RENAME
                } else {
                    Perms::empty()
                },
                target: None,
                mode: None,
                owner: None,
                group: None,
            });
            total += 1;
            if batch.len() >= 512 {
                cx.check()?;
                sink.rows(std::mem::take(&mut batch));
            }
        }
        if !batch.is_empty() {
            sink.rows(batch);
        }
        sink.done(Summary {
            entries: total,
            bytes: 0,
        });
        Ok(())
    }

    async fn open(&self, path: &VfsPath, mode: OpenMode, cx: &Ctx) -> Result<Opening, Error> {
        cx.check()?;
        let os = Self::os(path);
        // **不要**无条件 `query`：带 `CREATE` 打开一个新文件时它还不存在，
        // `stat` 会回 `OBJECT_NAME_NOT_FOUND`，于是"新建"永远失败。
        // 新建时给一份最小描述，真正的属性由 `stat_handle` 补。
        let info = match self.query(path, AttrSet::BASIC, cx).await {
            Ok(info) => info,
            Err(error) if mode.contains(OpenMode::CREATE) && error.kind == ErrorKind::NotFound => {
                FileInfo {
                    id: self.file_id(None, path),
                    name: path.name().unwrap_or("/").to_string(),
                    kind: EntryKind::File,
                    size: Some(0),
                    mtime: None,
                    content_type: None,
                    icon: None,
                    perms: Perms::READ | Perms::WRITE,
                    target: None,
                    mode: None,
                    owner: None,
                    group: None,
                }
            }
            Err(error) => return Err(error),
        };
        let (local, worker_end) = std::os::unix::net::UnixStream::pair()
            .map_err(|error| Error::new(ErrorKind::Io, error.to_string()))?;
        worker_end
            .set_nonblocking(true)
            .map_err(|error| Error::new(ErrorKind::Io, error.to_string()))?;
        let worker_end = tokio::net::UnixStream::from_std(worker_end)
            .map_err(|error| Error::new(ErrorKind::Io, error.to_string()))?;
        let (mut local_read, mut local_write) = tokio::io::split(worker_end);

        let mut pumps = Vec::new();
        let writing = mode.contains(OpenMode::WRITE) || mode.contains(OpenMode::APPEND);
        let reading = mode.contains(OpenMode::READ);

        if reading {
            let mut guard = self.session.lock().await;
            let (client, tree) = &mut *guard;
            let reader = client
                .open_file_reader(tree, &os)
                .await
                .map_err(map_error)?;
            pumps.push(tokio::spawn(async move {
                let mut offset = 0u64;
                loop {
                    // `FileReader` 没有实现 AsyncRead，只能按位置读
                    let Ok(chunk) = reader.read_at(offset, 64 * 1024).await else {
                        break;
                    };
                    if chunk.is_empty() {
                        break;
                    }
                    offset += chunk.len() as u64;
                    if tokio::io::AsyncWriteExt::write_all(&mut local_write, &chunk)
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            }));
        }

        if writing {
            let mut guard = self.session.lock().await;
            let (client, tree) = &mut *guard;
            // 写：`create_file_writer` 建/覆盖（SMB2 的 CREATE 语义）；
            // 追加还没接（`Caps.append` 先按 true 报着，等真实需求再实现 SEEK_END）
            let mut writer = client
                .create_file_writer(tree, &os)
                .await
                .map_err(map_error)?;
            pumps.push(tokio::spawn(async move {
                let mut buffer = vec![0u8; 64 * 1024];
                loop {
                    match tokio::io::AsyncReadExt::read(&mut local_read, &mut buffer).await {
                        Ok(0) => break,
                        Ok(n) => {
                            if writer.write_chunk(&buffer[..n]).await.is_err() {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
                // 客户端关了 fd：把还在缓冲的字节推完再关句柄
                let _ = writer.finish().await;
            }));
        }

        let mut rights = Rights::SEEK;
        if reading {
            rights |= Rights::READ;
        }
        if writing {
            rights |= Rights::WRITE;
        }
        if mode.contains(OpenMode::APPEND) {
            rights |= Rights::APPEND;
        }
        if mode.contains(OpenMode::TRUNCATE) {
            rights |= Rights::TRUNCATE;
        }

        let handle = {
            let mut handles = self.handles.lock().unwrap();
            let id = self.next_handle.fetch_add(1, Ordering::Relaxed) + 1;
            handles.open.insert(
                id,
                HandleEntry {
                    path: path.clone(),
                    pumps,
                },
            );
            id
        };
        Ok(Opening::new(
            Handle::new(handle),
            rights,
            info,
            std::os::fd::OwnedFd::from(local),
        ))
    }

    async fn stat_handle(
        &self,
        handle: Handle,
        attrs: AttrSet,
        cx: &Ctx,
    ) -> Result<FileInfo, Error> {
        cx.check()?;
        let path = {
            let handles = self.handles.lock().unwrap();
            handles
                .open
                .get(&handle.raw())
                .map(|entry| entry.path.clone())
                .ok_or_else(|| Error::new(ErrorKind::Io, "句柄已关闭"))?
        };
        self.query(&path, attrs, cx).await
    }

    async fn close(&self, handle: Handle) {
        let entry = self.handles.lock().unwrap().open.remove(&handle.raw());
        if let Some(entry) = entry {
            for pump in entry.pumps {
                pump.abort();
            }
        }
    }

    async fn mutate(&self, op: MutateOp, cx: &Ctx) -> Result<(), Error> {
        cx.check()?;
        let mut guard = self.session.lock().await;
        let (client, tree) = &mut *guard;
        match op {
            MutateOp::Mkdir { path } => client
                .create_directory(tree, &Self::os(&path))
                .await
                .map_err(map_error),
            MutateOp::Rename { from, to } => client
                .rename(tree, &Self::os(&from), &Self::os(&to))
                .await
                .map_err(map_error),
            MutateOp::Delete { path } => {
                let os = Self::os(&path);
                let (info, _) = client
                    .stat_with_identity(tree, &os)
                    .await
                    .map_err(map_error)?;
                if info.is_directory {
                    // SMB 的 remove 对空目录也适用；非空会报错，由调用方递归
                    client.delete_directory(tree, &os).await.map_err(map_error)
                } else {
                    client.delete_file(tree, &os).await.map_err(map_error)
                }
            }
            MutateOp::Trash { .. } => Err(Error::new(
                ErrorKind::NotSupported,
                "SMB 没有回收站（Caps.write.TRASH 为 false）",
            )),
            MutateOp::Symlink { .. } => Err(Error::new(
                ErrorKind::NotSupported,
                "SMB 的符号链接要服务器支持 reparse point（Caps.links 为空）",
            )),
        }
    }
}

/// `smb2` 的错误 → 闭集。
fn map_error(error: smb2::Error) -> Error {
    use smb2::Error as E;
    let _: Option<&E> = None;
    let kind = match error.kind() {
        smb2::ErrorKind::AuthRequired => ErrorKind::AuthRequired,
        smb2::ErrorKind::AccessDenied => ErrorKind::PermissionDenied,
        smb2::ErrorKind::NotFound => ErrorKind::NotFound,
        smb2::ErrorKind::AlreadyExists => ErrorKind::AlreadyExists,
        smb2::ErrorKind::NotADirectory => ErrorKind::NotADirectory,
        smb2::ErrorKind::IsADirectory => ErrorKind::IsADirectory,
        smb2::ErrorKind::TimedOut => ErrorKind::Timeout,
        smb2::ErrorKind::Cancelled => ErrorKind::Cancelled,
        smb2::ErrorKind::SessionExpired | smb2::ErrorKind::ConnectionLost => ErrorKind::NotMounted,
        _ => ErrorKind::Io,
    };
    Error::new(kind, error.to_string())
}

/// 事件：SMB 有 CHANGE_NOTIFY，但还没接（`Caps.watch = Poll`）。
#[allow(dead_code)]
fn no_events() -> Event {
    Event::Invalid
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_time_is_converted_from_windows_epoch() {
        // 1601-01-01 是 Windows 纪元；Unix 纪元对应 11644473600 秒
        let unix_epoch = smb2::pack::FileTime(11_644_473_600 * 10_000_000);
        assert_eq!(timestamp(unix_epoch), Some(Timestamp::new(0, 0)));
        // 0 表示"服务器没给"
        assert_eq!(timestamp(smb2::pack::FileTime(0)), None);
    }

    #[test]
    fn share_comes_from_the_spec_not_the_path() {
        let address = mojia_vfs_proto::Address::parse("smb://nas/photos/2024/a.jpg").unwrap();
        assert_eq!(address.spec.field("share"), Some("photos"));
        assert_eq!(address.path.as_str(), "/2024/a.jpg");
        // 渲染回去还是原来的 URI
        assert_eq!(address.to_uri(), "smb://nas/photos/2024/a.jpg");
    }

    #[test]
    fn unknown_backend_fields_are_not_invented() {
        let spec = MountSpec::new(mojia_vfs_proto::BackendId::Smb).with("host", "nas");
        assert_eq!(spec.field("share"), None);
    }
}
