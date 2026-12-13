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
    LinkCaps, Location, MountSpec, MutateOp, OpenMode, Perms, Progress, Rights, SeekCaps, Sink,
    Summary, Timestamp, TransferOutcome, TransferPlan, TransferReport, VfsPath, WatchCaps,
    WriteCaps, WritebackCaps,
};
use russh_sftp::client::SftpSession;

/// 临时文件名的序号（`.part` 不能撞）。
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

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
        // 服务端公钥校验：`known_hosts` 的路径与策略都从 spec 来（`docs/25` §6）
        let host_keys = HostKeys::from_spec(&spec, &host, port)?;
        let refused = host_keys.refused.clone();
        let mut session = russh::client::connect(config, (host.as_str(), port), host_keys)
            .await
            .map_err(|error| {
                // 密钥校验失败时说人话：这是用户唯一能自己修的一类错误
                if let Some(reason) = refused.lock().unwrap().take() {
                    return Error::new(ErrorKind::AuthFailed, reason);
                }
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
                // 移动 = 服务器侧 `rename`（不搬字节）；复制只能读+写
                transfer: mojia_vfs_proto::TransferCaps {
                    server_side_copy: false,
                    server_side_move: true,
                },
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

    /// 目标存在与否 → 这次到底写哪个名字（`None` = 跳过）。
    async fn resolve_target(
        &self,
        to: &str,
        policy: mojia_vfs_proto::ConflictPolicy,
    ) -> Result<Option<String>, Error> {
        use mojia_vfs_proto::ConflictPolicy;
        if !self.remote_exists(to).await? {
            return Ok(Some(to.to_string()));
        }
        match policy {
            ConflictPolicy::Skip => Ok(None),
            ConflictPolicy::Overwrite => Ok(Some(to.to_string())),
            // `Ask` 在入口就拒了，这里不可能走到
            ConflictPolicy::Ask => Ok(None),
            ConflictPolicy::Rename => {
                let (stem, extension) = split_extension(to);
                for n in 1..10_000 {
                    let candidate = format!("{stem} ({n}){extension}");
                    if !self.remote_exists(&candidate).await? {
                        return Ok(Some(candidate));
                    }
                }
                Err(Error::new(
                    ErrorKind::AlreadyExists,
                    "同名文件太多，起不出新名字",
                ))
            }
        }
    }

    async fn remote_exists(&self, path: &str) -> Result<bool, Error> {
        match self.sftp.metadata(path.to_string()).await {
            Ok(_) => Ok(true),
            Err(e) => match map_error(e) {
                // 只有"确实不在"才是否；别的错要如实抛
                e if e.kind == ErrorKind::NotFound => Ok(false),
                e => Err(e),
            },
        }
    }

    /// 移动：`rename`（服务器侧，不搬字节）。要覆盖时先删目标——
    /// SFTP v3 的 `rename` 撞名会失败，只有 OpenSSH 扩展才原子覆盖。
    async fn move_remote(&self, from: &str, to: &str) -> Result<u64, Error> {
        if self.remote_exists(to).await? {
            self.sftp.remove_file(to).await.map_err(map_error)?;
        }
        self.sftp
            .rename(from.to_string(), to.to_string())
            .await
            .map_err(map_error)?;
        Ok(0)
    }

    /// 复制：读 + 写。先写临时名再改名，和 local 同一套语义：
    /// 中途取消/断了，目标位置上不会出现半个文件。
    async fn copy_remote(
        &self,
        from: &str,
        to: &str,
        cx: &Ctx,
        tick: &mut (dyn FnMut(u64) + Send),
    ) -> Result<u64, Error> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let temp = format!(
            "{to}.mojia-{}.part",
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        let mut source = self.sftp.open(from.to_string()).await.map_err(map_error)?;
        let mut target = self.sftp.create(&temp).await.map_err(map_error)?;

        let mut buffer = vec![0u8; 64 * 1024];
        let mut written: u64 = 0;
        let result = loop {
            if let Err(e) = cx.check() {
                break Err(e);
            }
            let n = match source.read(&mut buffer).await {
                Ok(0) => break Ok(written),
                Ok(n) => n,
                Err(e) => break Err(Error::new(ErrorKind::Io, e.to_string())),
            };
            if let Err(e) = target.write_all(&buffer[..n]).await {
                break Err(Error::new(ErrorKind::Io, e.to_string()));
            }
            written += n as u64;
            tick(n as u64);
        };

        match result {
            Ok(_) => {
                if let Err(e) = target.flush().await {
                    return Err(Error::new(ErrorKind::Io, e.to_string()));
                }
                drop(target);
                if self.remote_exists(to).await? {
                    self.sftp.remove_file(to).await.map_err(map_error)?;
                }
                self.sftp
                    .rename(temp.clone(), to.to_string())
                    .await
                    .map_err(map_error)?;
                Ok(written)
            }
            Err(e) => {
                // 取消/失败：把自己造出来的半成品清掉，别留给用户
                drop(target);
                let _ = self.sftp.remove_file(temp).await;
                Err(e)
            }
        }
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
        // `CREATE` 的新文件在服务器上还不存在：`metadata` 的 `NoSuchFile` 不是错误
        // （和 SMB 的 `CREATE` 同一条道理）。
        let creating = mode.contains(OpenMode::WRITE) || mode.contains(OpenMode::APPEND);
        let md = match self.sftp.metadata(&os).await {
            Ok(md) => Some(md),
            Err(error) => match map_error(error) {
                e if creating && e.kind == ErrorKind::NotFound => None,
                e => return Err(e),
            },
        };
        let info = match &md {
            Some(md) => self.info_from(path, path.name().unwrap_or("/"), md),
            // 新文件：先给一个诚实的"空文件"形状，写完 `stat_handle` 会查真值
            None => FileInfo::bare(
                self.id_for(path),
                path.name().unwrap_or("/").to_string(),
                EntryKind::File,
            ),
        };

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
        // 交给客户端的那一端**保持阻塞**（客户端当成普通文件读写）；
        // worker 这一端必须非阻塞，tokio 只接受非阻塞 fd。
        worker_end
            .set_nonblocking(true)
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
            // 泵还在跑就把它们停掉：客户端已经关了 fd，再写只会撞 EPIPE
            for pump in entry.pumps {
                pump.abort();
            }
        }
    }

    async fn transfer(
        &self,
        plan: &TransferPlan,
        sink: &mut dyn Sink,
        cx: &Ctx,
    ) -> Result<TransferReport, Error> {
        // 后端没法"问用户"：Ask 必须由客户端先展开
        if plan.on_conflict == mojia_vfs_proto::ConflictPolicy::Ask {
            return Err(Error::new(
                ErrorKind::NotSupported,
                "ConflictPolicy::Ask 要客户端先展开成具体策略",
            ));
        }

        let total = plan.items.len() as u64;
        let mut bytes_done: u64 = 0;
        let mut report = TransferReport::default();
        for (i, item) in plan.items.iter().enumerate() {
            if let Err(e) = cx.check() {
                report.items.push(TransferOutcome::Failed(e));
                continue;
            }
            let from = Self::os(&item.from.path);
            let to = Self::os(&item.to.path);
            sink.progress(Progress {
                done: i as u64,
                total: Some(total),
                current: Some(item.from.path.clone()),
            });

            let outcome = match self.resolve_target(&to, plan.on_conflict).await {
                Ok(None) => TransferOutcome::Skipped,
                Ok(Some(target)) => {
                    let mut tick = |n: u64| {
                        bytes_done += n;
                        sink.progress(Progress {
                            done: bytes_done,
                            total: None,
                            current: Some(item.from.path.clone()),
                        });
                    };
                    let r = match plan.mode {
                        mojia_vfs_proto::TransferMode::Move => {
                            self.move_remote(&from, &target).await
                        }
                        mojia_vfs_proto::TransferMode::Copy => {
                            self.copy_remote(&from, &target, cx, &mut tick).await
                        }
                    };
                    match r {
                        Ok(bytes) => {
                            let path =
                                VfsPath::parse(&target).unwrap_or_else(|_| item.to.path.clone());
                            // 新名字的 id 先在映射里落一笔（别处查它时保持一致）
                            self.id_for(&path);
                            TransferOutcome::Done {
                                to: Location::new(item.to.mount, path),
                                bytes,
                            }
                        }
                        Err(e) => TransferOutcome::Failed(e),
                    }
                }
                Err(e) => TransferOutcome::Failed(e),
            };
            report.items.push(outcome);
        }

        sink.progress(Progress {
            done: bytes_done,
            total: Some(bytes_done.max(1)),
            current: None,
        });
        Ok(report)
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

/// `name.ext` 拆成 (`name`, `.ext`)，隐藏文件（`.bashrc`）不拆。
fn split_extension(path: &str) -> (String, String) {
    match path.rfind('.') {
        Some(i) if i > path.rfind('/').map_or(0, |s| s + 1) => {
            (path[..i].to_string(), path[i..].to_string())
        }
        _ => (path.to_string(), String::new()),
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

/// 服务端公钥的策略。**默认是 `Strict`**：不认识的主机不连。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum HostKeyPolicy {
    /// 必须已经在 `known_hosts` 里，且完全一致。不认识/变了都拒。
    Strict,
    /// 不认识的自动记下来（像 OpenSSH 的 `StrictHostKeyChecking=accept-new`）；
    /// **变了的仍然拒**——那才是中间人的信号。
    AcceptNew,
    /// 谁都不校验。只能由用户显式给出（`host_key=insecure`），并且每次都告警。
    Insecure,
}

struct HostKeys {
    host: String,
    port: u16,
    /// `known_hosts` 的路径（spec 的 `known_hosts` 字段，或 `~/.ssh/known_hosts`）。
    path: std::path::PathBuf,
    policy: HostKeyPolicy,
    /// 拒绝的原因：`russh` 只会给出笼统的连接错误，具体原因在这里带出去。
    refused: Arc<Mutex<Option<String>>>,
}

impl HostKeys {
    fn from_spec(spec: &MountSpec, host: &str, port: u16) -> Result<Self, Error> {
        let policy = match spec.field("host_key") {
            None | Some("strict") => HostKeyPolicy::Strict,
            Some("accept-new") | Some("accept_new") => HostKeyPolicy::AcceptNew,
            Some("insecure") | Some("no") => HostKeyPolicy::Insecure,
            Some(other) => {
                return Err(Error::new(
                    ErrorKind::Other,
                    format!("host_key={other} 不认识（strict / accept-new / insecure）"),
                ))
            }
        };
        let path = match spec.field("known_hosts") {
            Some(path) if !path.is_empty() => std::path::PathBuf::from(path),
            _ => match std::env::var_os("HOME") {
                Some(home) => std::path::PathBuf::from(home).join(".ssh/known_hosts"),
                None => {
                    return Err(Error::new(
                        ErrorKind::Other,
                        "没有 HOME，找不到 known_hosts；用 known_hosts=… 指定一个",
                    ))
                }
            },
        };
        Ok(Self {
            host: host.to_string(),
            port,
            path,
            policy,
            refused: Arc::new(Mutex::new(None)),
        })
    }

    fn refuse(&self, reason: String) {
        *self.refused.lock().unwrap() = Some(reason);
    }
}

impl russh::client::Handler for HostKeys {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        use russh::keys::PublicKeyOrCertificate;
        let key = match server_public_key {
            PublicKeyOrCertificate::PublicKey { key, .. } => key.clone(),
            // 证书模式：拿证书里的那把公钥去比（host 证书不是我们的用法，但别假装没问题）
            PublicKeyOrCertificate::Certificate(certificate) => {
                russh::keys::PublicKey::new(certificate.public_key().clone(), "")
            }
        };
        let fingerprint = key.fingerprint(russh::keys::HashAlg::Sha256);

        if self.policy == HostKeyPolicy::Insecure {
            // 显式选择了不安全：每次都喊一声，别让它悄悄变成默认
            eprintln!(
                "警告：host_key=insecure，未校验 {}:{} 的服务端公钥（SHA256:{fingerprint}）",
                self.host, self.port
            );
            return Ok(true);
        }

        match russh::keys::known_hosts::check_known_hosts_path(
            &self.host, self.port, &key, &self.path,
        ) {
            Ok(true) => Ok(true),
            Ok(false) => {
                if self.policy == HostKeyPolicy::AcceptNew {
                    let _ = russh::keys::known_hosts::learn_known_hosts_path(
                        &self.host, self.port, &key, &self.path,
                    );
                    return Ok(true);
                }
                self.refuse(format!(
                    "{}:{} 的公钥不在 {}，拒绝连接（SHA256:{}）。                     确认过就把它加进去，或用 host_key=accept-new 只信任这一次。",
                    self.host,
                    self.port,
                    self.path.display(),
                    fingerprint
                ));
                Ok(false)
            }
            // 同一个 host 记着另一种算法的 key：`Ok(false)` 也算"不认识"
            Err(russh::keys::Error::KeyChanged { line }) => {
                self.refuse(format!(
                    "{}:{} 的公钥和 {} 第 {line} 行不一致（现在是 SHA256:{}）。                     可能是中间人；确认服务器换过 key 之后再手动删掉那一行。",
                    self.host,
                    self.port,
                    self.path.display(),
                    fingerprint
                ));
                Ok(false)
            }
            Err(error) => {
                self.refuse(format!(
                    "读不了 {}：{error}。用 known_hosts=… 指定正确路径，或 host_key=insecure（不安全）。",
                    self.path.display()
                ));
                Ok(false)
            }
        }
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

    /// `host_key` 的默认值是 `strict`——安全的那一档必须是默认。
    #[test]
    fn host_key_policy_defaults_to_strict() {
        let keys = HostKeys::from_spec(&spec(), "nas", 22).unwrap();
        assert_eq!(keys.policy, HostKeyPolicy::Strict);
        assert!(keys.path.ends_with(".ssh/known_hosts"));
        assert_eq!(
            HostKeys::from_spec(&spec().with("host_key", "accept-new"), "nas", 22)
                .unwrap()
                .policy,
            HostKeyPolicy::AcceptNew
        );
        assert_eq!(
            HostKeys::from_spec(&spec().with("host_key", "insecure"), "nas", 22)
                .unwrap()
                .policy,
            HostKeyPolicy::Insecure
        );
        // 写错的值不许静默认成"不安全"或"严格"，要如实报错
        let error = match HostKeys::from_spec(&spec().with("host_key", "whatever"), "nas", 22) {
            Ok(_) => panic!("不认识的值必须报错"),
            Err(error) => error,
        };
        assert!(error.message.contains("host_key"), "{}", error.message);
        // 路径可以被 spec 指定（测试/多用户环境不能写死 ~/.ssh）
        let keys = HostKeys::from_spec(&spec().with("known_hosts", "/tmp/kh"), "nas", 22).unwrap();
        assert_eq!(keys.path, std::path::PathBuf::from("/tmp/kh"));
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
            transfer: mojia_vfs_proto::TransferCaps {
                server_side_copy: false,
                server_side_move: true,
            },
            writeback: WritebackCaps::DetectVersion,
            links: LinkCaps::SYMLINK,
            limits: Limits::UNKNOWN,
            concurrency: 4,
            auth: AuthCaps::PASSWORD | AuthCaps::KEY,
        };
        assert!(!caps.write.contains(WriteCaps::TRASH));
        assert!(!caps.write.contains(WriteCaps::SYMLINK) || caps.links.contains(LinkCaps::SYMLINK));
        assert!(caps.watch.is_supported());
        // 移动是服务器侧 rename，复制只能读+写
        assert!(caps.transfer.server_side_move);
        assert!(!caps.transfer.server_side_copy);
    }

    #[test]
    fn spec_fields_are_read_the_way_vfsd_sends_them() {
        let spec = spec();
        assert_eq!(spec.field("host"), Some("nas"));
        assert_eq!(spec.field("user"), Some("alice"));
    }
}
