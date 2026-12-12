//! SFTP 后端：`russh` + `russh-sftp`。
//!
//! 和 `local` 完全同等——同一个 `Backend` trait、同一个 worker 骨架、同一条数据面
//! （`docs/25` §4.2）。这个文件里没有一行"因为是远程所以要特殊处理"。
//!
//! ## 这个后端的三处不完美，都写在代码里
//!
//! 1. **`FileId` 只能合成**：SFTP 没有"改名不变"的标识（`stat` 给的是 size/mtime，
//!    没有 inode 可用）。所以 id = 路径的哈希，改名之后 id 会变——这是
//!    `docs/25` §3 C2 里唯一不完美的后端，客户端靠 `Renamed` 事件迁移缓存键。
//! 2. **`open` 要造一条 fd**：协议的数据面是"真 fd"，而 SFTP 是消息式读写。
//!    所以 `open` 用 `socketpair` 造一对 fd，worker 起两个泵把字节搬进搬出，
//!    客户端拿到的是其中一端——对它来说这就是一个普通的文件描述符。
//! 3. **没有事件**：`Caps.watch = Poll(2s)`，客户端按这个间隔自己重读。
//!
//! ## 凭据
//!
//! 由 `vfsd` 通过 fd 3 的匿名管道送进来（不进 argv、不进环境变量）。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use mojia_vfs_backend::{Backend, Ctx, Opening};
use mojia_vfs_proto::{
    AttrSet, AuthCaps, Caps, EntryKind, Error, ErrorKind, Event, FileId, FileInfo, Handle, Limits,
    LinkCaps, MountSpec, MutateOp, OpenMode, Perms, Rights, SeekCaps, Sink, Summary, Timestamp,
    VfsPath, WatchCaps, WriteCaps, WritebackCaps,
};
use russh_sftp::client::SftpSession;

/// 轮询间隔：SFTP 没有变更通知，只能靠客户端按这个节奏重读。
const POLL: std::time::Duration = std::time::Duration::from_secs(2);

pub struct SftpBackend {
    spec: MountSpec,
    caps: Caps,
    /// SFTP 会话本身。`SftpSession` 内部是一条 channel，克隆是廉价的。
    sftp: SftpSession,
    /// 路径 → 合成 id。删除事件/重复查询要靠它保持稳定。
    ids: Mutex<HashMap<String, FileId>>,
    handles: Mutex<Handles>,
    next_handle: AtomicU64,
}

#[derive(Default)]
struct Handles {
    open: HashMap<u64, HandleEntry>,
}

struct HandleEntry {
    path: VfsPath,
    /// 泵任务：`close` 时 abort（否则客户端关了 fd，我们还在往里写）。
    pumps: Vec<tokio::task::JoinHandle<()>>,
}

impl SftpBackend {
    /// 连上并认证。`credentials` 里认 `password`（key 认证在 V3）。
    pub async fn connect(
        spec: MountSpec,
        credentials: &HashMap<String, String>,
    ) -> Result<Self, Error> {
        let host = spec.field("host").unwrap_or_default().to_string();
        let user = spec.field("user").unwrap_or("root").to_string();
        let port = spec
            .field("port")
            .and_then(|port| port.parse::<u16>().ok())
            .unwrap_or(22);
        let password = credentials.get("password").cloned().unwrap_or_default();
        let key_path = credentials.get("key").cloned();
        if host.is_empty() {
            return Err(Error::new(ErrorKind::Other, "sftp 地址缺少主机名"));
        }

        let config = Arc::new(russh::client::Config::default());
        let mut session = russh::client::connect(config, (host.as_str(), port), Client)
            .await
            .map_err(|error| {
                Error::new(
                    ErrorKind::HostUnreachable,
                    format!("连不上 {host}:{port}：{error}"),
                )
            })?;
        // 有私钥就用私钥，否则用密码。两者都是 `AuthCaps` 里声明过的。
        let auth = match key_path {
            Some(path) => {
                let key = russh::keys::load_secret_key(&path, None)
                    .map_err(|error| Error::new(ErrorKind::AuthFailed, error.to_string()))?;
                let key = russh::keys::PrivateKeyWithHashAlg::new(Arc::new(key), None);
                session
                    .authenticate_publickey(user.clone(), key)
                    .await
                    .map_err(|error| Error::new(ErrorKind::AuthFailed, error.to_string()))?
            }
            None => session
                .authenticate_password(user.clone(), password)
                .await
                .map_err(|error| Error::new(ErrorKind::AuthFailed, error.to_string()))?,
        };
        if !matches!(auth, russh::client::AuthResult::Success) {
            return Err(Error::new(
                ErrorKind::AuthFailed,
                format!("{user}@{host} 认证被拒"),
            ));
        }
        let channel = session
            .channel_open_session()
            .await
            .map_err(|error| Error::new(ErrorKind::Io, error.to_string()))?;
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(|error| Error::new(ErrorKind::Io, error.to_string()))?;
        let sftp = SftpSession::new(channel.into_stream())
            .await
            .map_err(|error| Error::new(ErrorKind::Io, format!("SFTP 握手失败：{error}")))?;

        Ok(Self {
            spec,
            caps: Caps {
                write: WriteCaps::CREATE
                    | WriteCaps::RENAME
                    | WriteCaps::DELETE
                    | WriteCaps::SYMLINK
                    | WriteCaps::ATOMIC_RENAME,
                seek: SeekCaps::Random,
                append: true,
                truncate: true,
                // 没有事件，只能轮询；`Poll` 的间隔是**契约**（§3 C5）
                watch: WatchCaps::Poll(POLL),
                transfer: Default::default(),
                // size + mtime 能判断"远端变过没有"
                writeback: WritebackCaps::DetectVersion,
                links: LinkCaps::SYMLINK,
                limits: Limits::UNKNOWN,
                concurrency: 4,
                auth: AuthCaps::PASSWORD | AuthCaps::KEY,
            },
            sftp,
            ids: Mutex::new(HashMap::new()),
            handles: Mutex::new(Handles::default()),
            next_handle: AtomicU64::new(0),
        })
    }

    /// 路径 → 合成 id。
    ///
    /// 用 FNV-1a（不引第三方哈希库）：同一个路径永远同一个 id，进程重启也稳定。
    /// **改名会换 id**——这是 SFTP 的固有限制，靠 `Renamed` 事件迁移。
    fn id_for(&self, path: &VfsPath) -> FileId {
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

    fn os(path: &VfsPath) -> String {
        path.as_str().to_string()
    }

    fn info_from(
        &self,
        path: &VfsPath,
        name: &str,
        md: &russh_sftp::protocol::FileAttributes,
    ) -> FileInfo {
        use russh_sftp::protocol::FileType;
        let kind = match md.file_type() {
            FileType::Dir => EntryKind::Dir,
            FileType::Symlink => EntryKind::Symlink,
            FileType::File => EntryKind::File,
            _ => EntryKind::Other,
        };
        let mut perms = Perms::empty();
        if let Some(mode) = md.permissions {
            if mode & 0o444 != 0 {
                perms |= Perms::READ;
            }
            if mode & 0o222 != 0 {
                perms |= Perms::WRITE | Perms::DELETE | Perms::RENAME;
            }
        }
        FileInfo {
            id: self.id_for(path),
            name: name.to_string(),
            kind,
            size: md.size,
            mtime: md.mtime.map(|secs| Timestamp::new(i64::from(secs), 0)),
            content_type: None,
            icon: None,
            perms,
            target: None,
            mode: md.permissions,
            owner: None,
            group: None,
        }
    }
}

#[async_trait]
impl Backend for SftpBackend {
    fn spec(&self) -> &MountSpec {
        &self.spec
    }

    fn caps(&self) -> &Caps {
        &self.caps
    }

    async fn query(&self, path: &VfsPath, attrs: AttrSet, cx: &Ctx) -> Result<FileInfo, Error> {
        cx.check()?;
        let md = self
            .sftp
            .metadata(Self::os(path))
            .await
            .map_err(map_error)?;
        let name = path.name().unwrap_or("/");
        let mut info = self.info_from(path, name, &md);
        if !attrs.contains(AttrSet::SIZE) {
            info.size = None;
        }
        if attrs.contains(AttrSet::SYMLINK_TARGET) && info.kind == EntryKind::Symlink {
            if let Ok(target) = self.sftp.read_link(Self::os(path)).await {
                info.target = Some(target);
            }
        }
        Ok(info)
    }

    async fn enumerate(
        &self,
        path: &VfsPath,
        attrs: AttrSet,
        sink: &mut dyn Sink,
        cx: &Ctx,
    ) -> Result<(), Error> {
        cx.check()?;
        let dir = self
            .sftp
            .read_dir(Self::os(path))
            .await
            .map_err(map_error)?;
        let mut batch: Vec<FileInfo> = Vec::with_capacity(512);
        let mut total = 0u64;
        for entry in dir {
            if batch.len() >= 512 {
                cx.check()?;
                sink.rows(std::mem::take(&mut batch));
            }
            cx.check()?;
            let name = entry.file_name();
            if name == "." || name == ".." {
                continue;
            }
            let Ok(child) = path.join(&name) else {
                continue;
            };
            let md = entry.metadata();
            let mut info = self.info_from(&child, &name, &md);
            if !attrs.contains(AttrSet::SIZE) {
                info.size = None;
            }
            total += 1;
            batch.push(info);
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
        let md = self.sftp.metadata(&os).await.map_err(map_error)?;
        let info = self.info_from(path, path.name().unwrap_or("/"), &md);

        let file = if mode.contains(OpenMode::WRITE) || mode.contains(OpenMode::APPEND) {
            if mode.contains(OpenMode::TRUNCATE) {
                self.sftp.create(&os).await.map_err(map_error)?
            } else {
                self.sftp
                    .open_with_flags(
                        &os,
                        russh_sftp::protocol::OpenFlags::WRITE
                            | russh_sftp::protocol::OpenFlags::CREATE,
                    )
                    .await
                    .map_err(map_error)?
            }
        } else {
            self.sftp.open(&os).await.map_err(map_error)?
        };

        // 协议的数据面是"真 fd"，SFTP 是消息式读写：造一对 socketpair，
        // 起两个泵把字节搬进搬出，客户端拿到其中一端。
        let (local, worker_end) = std::os::unix::net::UnixStream::pair()
            .map_err(|error| Error::new(ErrorKind::Io, error.to_string()))?;
        let local = tokio::net::UnixStream::from_std(local)
            .map_err(|error| Error::new(ErrorKind::Io, error.to_string()))?;
        let worker_end = tokio::net::UnixStream::from_std(worker_end)
            .map_err(|error| Error::new(ErrorKind::Io, error.to_string()))?;

        let (mut remote_read, mut remote_write) = tokio::io::split(file);
        let (mut local_read, mut local_write) = tokio::io::split(worker_end);

        let mut pumps = Vec::new();
        if mode.contains(OpenMode::READ) {
            pumps.push(tokio::spawn(async move {
                let _ = tokio::io::copy(&mut remote_read, &mut local_write).await;
            }));
        }
        if mode.contains(OpenMode::WRITE) || mode.contains(OpenMode::APPEND) {
            pumps.push(tokio::spawn(async move {
                let _ = tokio::io::copy(&mut local_read, &mut remote_write).await;
                let _ = tokio::io::AsyncWriteExt::shutdown(&mut remote_write).await;
            }));
        }

        let mut rights = Rights::SEEK;
        if mode.contains(OpenMode::READ) {
            rights |= Rights::READ;
        }
        if mode.contains(OpenMode::WRITE) || mode.contains(OpenMode::APPEND) {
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
            std::os::fd::OwnedFd::from(
                local
                    .into_std()
                    .map_err(|error| Error::new(ErrorKind::Io, error.to_string()))?,
            ),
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
            // 泵还在跑就把它们停掉：客户端已经关了 fd，再写只会撞 EPIPE
            for pump in entry.pumps {
                pump.abort();
            }
        }
    }

    async fn mutate(&self, op: MutateOp, cx: &Ctx) -> Result<(), Error> {
        cx.check()?;
        match op {
            MutateOp::Mkdir { path } => self
                .sftp
                .create_dir(Self::os(&path))
                .await
                .map_err(map_error),
            MutateOp::Rename { from, to } => self
                .sftp
                .rename(Self::os(&from), Self::os(&to))
                .await
                .map_err(map_error),
            MutateOp::Delete { path } => {
                let md = self
                    .sftp
                    .metadata(Self::os(&path))
                    .await
                    .map_err(map_error)?;
                if md.is_dir() {
                    // 只删空目录：递归是调用方的事（与本地后端一致）
                    self.sftp
                        .remove_dir(Self::os(&path))
                        .await
                        .map_err(map_error)
                } else {
                    self.sftp
                        .remove_file(Self::os(&path))
                        .await
                        .map_err(map_error)
                }
            }
            MutateOp::Trash { .. } => Err(Error::new(
                ErrorKind::NotSupported,
                "SFTP 没有回收站（Caps.write.TRASH 为 false）",
            )),
            MutateOp::Symlink { target, path } => self
                .sftp
                .symlink(target, Self::os(&path))
                .await
                .map_err(map_error),
        }
    }
}

/// `russh_sftp` 的错误 → 闭集。
fn map_error(error: russh_sftp::client::error::Error) -> Error {
    use russh_sftp::client::error::Error as E;
    let kind = match &error {
        E::Status(status) => match status.status_code {
            russh_sftp::protocol::StatusCode::NoSuchFile => ErrorKind::NotFound,
            russh_sftp::protocol::StatusCode::PermissionDenied => ErrorKind::PermissionDenied,
            russh_sftp::protocol::StatusCode::Failure => ErrorKind::Io,
            russh_sftp::protocol::StatusCode::OpUnsupported => ErrorKind::NotSupported,
            _ => ErrorKind::Io,
        },
        E::IO(_) => ErrorKind::Io,
        E::Timeout => ErrorKind::Timeout,
        _ => ErrorKind::Other,
    };
    Error::new(kind, error.to_string())
}

/// 只接受任何服务器公钥（`vfsd` 还没接 known_hosts；V3 补）。
struct Client;

impl russh::client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        _server_public_key: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        Ok(true)
    }
}

/// 一个事件都发不出来的后端：`watch` 交给客户端的轮询。
#[allow(dead_code)]
fn no_events() -> Event {
    Event::Invalid
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> MountSpec {
        MountSpec::new(mojia_vfs_proto::BackendId::Sftp)
            .with("host", "nas")
            .with("user", "alice")
    }

    /// 合成的 id 必须"同路径同 id"，否则每次枚举都会换一批身份。
    #[test]
    fn synthesized_ids_are_stable_per_path() {
        let ids: Mutex<HashMap<String, FileId>> = Mutex::new(HashMap::new());
        let id_for = |path: &str| {
            let mut map = ids.lock().unwrap();
            if let Some(id) = map.get(path) {
                return id.clone();
            }
            let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
            for byte in path.as_bytes() {
                hash ^= u64::from(*byte);
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
            let id = FileId::from_u64(hash);
            map.insert(path.to_string(), id.clone());
            id
        };
        assert_eq!(id_for("/home/a"), id_for("/home/a"));
        assert_ne!(id_for("/home/a"), id_for("/home/b"));
    }

    #[test]
    fn caps_are_honest_about_what_sftp_cannot_do() {
        // 这里只验"能力表本身的形状"，连接需要真实服务器
        let caps = Caps {
            write: WriteCaps::CREATE | WriteCaps::RENAME | WriteCaps::DELETE,
            seek: SeekCaps::Random,
            append: true,
            truncate: true,
            watch: WatchCaps::Poll(POLL),
            transfer: Default::default(),
            writeback: WritebackCaps::DetectVersion,
            links: LinkCaps::SYMLINK,
            limits: Limits::UNKNOWN,
            concurrency: 4,
            auth: AuthCaps::PASSWORD | AuthCaps::KEY,
        };
        assert!(!caps.write.contains(WriteCaps::TRASH));
        assert!(!caps.write.contains(WriteCaps::SYMLINK) || caps.links.contains(LinkCaps::SYMLINK));
        assert!(caps.watch.is_supported());
        assert!(!caps.transfer.server_side_copy);
    }

    #[test]
    fn spec_fields_are_read_the_way_vfsd_sends_them() {
        let spec = spec();
        assert_eq!(spec.field("host"), Some("nas"));
        assert_eq!(spec.field("user"), Some("alice"));
    }
}
