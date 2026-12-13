//! `mojia-vfs` —— 客户端库。**唯一被应用 `use` 的 VFS crate**。
//!
//! ```text
//! 地址栏 "sftp://alice@nas/home"
//!   client.resolve("sftp://alice@nas/home")?   // 解析 + 挂载 + 连 worker
//!   → (Mounted, VfsPath)
//!   mounted.listing(&path, AttrSet::BASIC)?    // 流式，可 drop
//!   mounted.open(&path, OpenMode::READ)?       // 真实 fd
//! ```
//!
//! ## 与显示层无关（`docs/25` §4.6，硬约束）
//!
//! - **不链接 GLib/GTK**：`grep 'gtk\|gio\|glib' crates/mojia-vfs/src` 必须为空。
//! - **公开 API 不出现 tokio 类型**：tokio 只活在内部的 runtime 线程里；
//!   等待用 `std::sync::mpsc`（`next_timeout`），句柄是 `std::fs::File`。
//! - **不认识任何主循环**：把结果搬进 GTK 是消费方的事（一条线程 + 一次投递）。
//!
//! ## 按需拉起 `vfsd`（D15）
//!
//! 连不上 `vfsd.sock` 时自己 spawn 它，再重试一次。这样每个应用都不必各自维护
//! "守护进程起来了吗"，也不会出现"第一个用到文件系统的程序才有责任"这种偶然性。
//!
//! ## 一次性请求会阻塞
//!
//! `query`/`open`/`mkdir` 这类是同步的（内部 `block_on`），**不要在 tokio 的
//! runtime 线程里调用**。GUI 请放在自己的 I/O 线程上——这正是 `docs/20` §4.3
//! 已经定下的投递模型。

mod conn;
mod cross;
mod file;
mod listing;
mod materialize;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mojia_vfs_proto::control::{self, ControlBody, ControlFrame};
use mojia_vfs_proto::ReqId;
use tokio::runtime::Runtime;

pub use file::File;
pub use listing::{collect, Listing, ListingEvent, Transfer, TransferEvent, WaitError, Watch};
pub use materialize::{Baseline, Materialized, Writeback, WritebackPolicy};

/// 应用只依赖 `mojia-vfs`，不必直接依赖协议层。
pub use mojia_vfs_proto::{
    Address, AttrSet, AuthCaps, BackendId, Caps, ConflictPolicy, EntryKind, Error, ErrorKind,
    Event, FileId, FileInfo, Handle, Limits, LinkCaps, Location, MountEntry, MountId, MountSpec,
    MutateOp, OpenMode, Opened, Perms, Progress, Rights, SeekCaps, Summary, Timestamp,
    TransferCaps, TransferItem, TransferMode, TransferOutcome, TransferPlan, TransferReport,
    VfsPath, WatchCaps, WriteCaps, WritebackCaps, PROTO_VERSION,
};

use conn::Conn;

/// 控制面单次请求的等待上限。
const CONTROL_TIMEOUT: Duration = Duration::from_secs(30);

/// 客户端。克隆是廉价的（共享一条 runtime 与挂载缓存）。
#[derive(Clone)]
pub struct Client {
    inner: Arc<Inner>,
}

struct Inner {
    dir: PathBuf,
    rt: Runtime,
    /// 已连接的挂载，键是 `MountSpec::stable_key()`。
    mounts: Mutex<HashMap<String, Arc<Mounted>>>,
}

impl Client {
    /// 用默认的运行时目录（`$XDG_RUNTIME_DIR/mojia-vfs`）。
    pub fn new() -> Result<Self, Error> {
        Self::with_socket_dir(control::socket_dir())
    }

    /// 指定运行时目录。嵌入/测试时用，正常应用用 [`Client::new`]。
    pub fn with_socket_dir(dir: impl Into<PathBuf>) -> Result<Self, Error> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("mojia-vfs")
            .build()
            .map_err(|e| Error::new(ErrorKind::Other, format!("起不了 runtime：{e}")))?;
        Ok(Self {
            inner: Arc::new(Inner {
                dir: dir.into(),
                rt,
                mounts: Mutex::new(HashMap::new()),
            }),
        })
    }

    /// 运行时目录（socket 所在处）。
    pub fn socket_dir(&self) -> &Path {
        &self.inner.dir
    }

    /// 解析地址并返回可用的挂载 + 路径。
    ///
    /// 这是地址栏的入口：`"/home/me"`、`"sftp://alice@nas/home"` 都走它。
    pub fn resolve(&self, address: &str) -> Result<(Arc<Mounted>, VfsPath), Error> {
        let addr = Address::parse(address)
            .map_err(|e| Error::new(ErrorKind::Other, format!("地址解析失败：{e}")))?;
        let mounted = self.mount(addr.spec)?;
        Ok((mounted, addr.path))
    }

    /// 复制/移动，**可能跨挂载**。逐条结果在 `Transfer::finish()` 里。
    ///
    /// - 同一个 mount 内：交给 worker（服务端语义）；
    /// - 跨 mount：客户端在两个 worker 的 fd 之间搬字节（worker 之间没有中转协议），
    ///   语义一致：临时名 + 原子改名、逐条如实、可取消、移动在复制成功后才删源。
    pub fn transfer(&self, plan: TransferPlan) -> Result<Transfer, Error> {
        let all_same = !plan.items.is_empty()
            && plan
                .items
                .iter()
                .all(|item| item.from.mount == item.to.mount);
        if all_same {
            let mount = plan.items[0].from.mount;
            let entry = self
                .mounts()?
                .into_iter()
                .find(|entry| entry.id == mount)
                .ok_or_else(|| Error::new(ErrorKind::NotMounted, "挂载已经不在了"))?;
            return self.mount(entry.spec)?.transfer(plan);
        }

        let (tx, rx) = std::sync::mpsc::channel();
        let cancel = cross::flag();
        let client = self.clone();
        let flag = cancel.clone();
        std::thread::spawn(move || cross::run(client, plan, flag, tx));
        Ok(Transfer::detached(rx, cancel))
    }

    /// 挂载（或复用）一个 spec，并把数据面连上。
    ///
    /// 能力在连接时随 `Hello` 拿到，所以**枚举之前**调用方就知道这个挂载支不支持写。
    pub fn mount(&self, spec: MountSpec) -> Result<Arc<Mounted>, Error> {
        self.mount_with(spec, std::collections::BTreeMap::new())
    }

    /// 带凭据挂载（sftp/smb 这类需要登录的后端）。
    ///
    /// 凭据由**调用方**收集（弹窗在应用进程里，`docs/25` §5.2），这里只负责转交。
    pub fn mount_with(
        &self,
        spec: MountSpec,
        credentials: std::collections::BTreeMap<String, String>,
    ) -> Result<Arc<Mounted>, Error> {
        let key = spec.stable_key();
        if let Some(m) = self.inner.mounts.lock().unwrap().get(&key) {
            return Ok(m.clone());
        }

        self.ensure_daemon()?;
        let body = self.control(ControlBody::Mount {
            spec: spec.clone(),
            credentials,
        })?;
        let (id, spec, caps, socket) = match body {
            ControlBody::MountAdded {
                id,
                spec,
                caps,
                socket,
            } => (id, spec, caps, socket),
            ControlBody::Error { error } => return Err(error),
            other => {
                return Err(Error::new(
                    ErrorKind::Other,
                    format!("Mount 的回答不是 MountAdded：{other:?}"),
                ))
            }
        };

        let conn = self
            .inner
            .rt
            .block_on(Conn::connect(&socket, id, spec.clone(), caps))?;
        let mounted = Arc::new(Mounted { conn });
        self.inner
            .mounts
            .lock()
            .unwrap()
            .insert(key, mounted.clone());
        Ok(mounted)
    }

    /// 挂载表快照。
    pub fn mounts(&self) -> Result<Vec<MountEntry>, Error> {
        self.ensure_daemon()?;
        match self.control(ControlBody::ListMounts)? {
            ControlBody::Mounts { entries } => Ok(entries),
            ControlBody::Error { error } => Err(error),
            other => Err(Error::new(
                ErrorKind::Other,
                format!("ListMounts 的回答不对：{other:?}"),
            )),
        }
    }

    pub fn unmount(&self, spec: &MountSpec, force: bool) -> Result<MountId, Error> {
        self.ensure_daemon()?;
        let key = spec.stable_key();
        self.inner.mounts.lock().unwrap().remove(&key);
        match self.control(ControlBody::Unmount {
            spec: spec.clone(),
            force,
        })? {
            ControlBody::MountRemoved { id, .. } => Ok(id),
            ControlBody::Error { error } => Err(error),
            other => Err(Error::new(
                ErrorKind::Other,
                format!("Unmount 的回答不对：{other:?}"),
            )),
        }
    }

    /// 连不上就拉起 `vfsd`（D15）。
    fn ensure_daemon(&self) -> Result<(), Error> {
        if self.control(ControlBody::Hello { proto: 1 }).is_ok() {
            return Ok(());
        }
        let exe = find_vfsd()?;
        std::process::Command::new(&exe)
            .arg("--socket-dir")
            .arg(&self.inner.dir)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| {
                Error::new(
                    ErrorKind::Io,
                    format!("起不了 vfsd（{}）：{e}", exe.display()),
                )
            })?;

        // 再试一次：vfsd 起来要几毫秒
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if self.control(ControlBody::Hello { proto: 1 }).is_ok() {
                return Ok(());
            }
            if Instant::now() > deadline {
                return Err(Error::new(ErrorKind::Io, "vfsd 起来了但连不上（5 秒超时）"));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// 一次控制面往返：连、发一行、收一行。
    ///
    /// 每次新建连接（控制面调用是"挂载/卸载"级别的低频事件，不值得维护长连接）。
    fn control(&self, body: ControlBody) -> Result<ControlBody, Error> {
        use std::io::{BufRead, BufReader, Write};
        let path = self.inner.dir.join("vfsd.sock");
        let stream = std::os::unix::net::UnixStream::connect(&path)
            .map_err(|e| Error::new(ErrorKind::Io, format!("{}: {e}", path.display())))?;
        stream
            .set_read_timeout(Some(CONTROL_TIMEOUT))
            .map_err(|e| Error::new(ErrorKind::Io, e.to_string()))?;
        let mut writer = stream
            .try_clone()
            .map_err(|e| Error::new(ErrorKind::Io, e.to_string()))?;
        let mut reader = BufReader::new(stream);

        let line = ControlFrame::new(ReqId::new(1), body).encode();
        writer
            .write_all(line.as_bytes())
            .and_then(|_| writer.write_all(b"\n"))
            .and_then(|_| writer.flush())
            .map_err(|e| Error::new(ErrorKind::Io, e.to_string()))?;

        let mut reply = String::new();
        reader
            .read_line(&mut reply)
            .map_err(|e| Error::new(ErrorKind::Io, e.to_string()))?;
        if reply.trim().is_empty() {
            return Err(Error::new(ErrorKind::Io, "vfsd 把连接关了"));
        }
        let frame = ControlFrame::decode(reply.trim_end())
            .map_err(|e| Error::new(ErrorKind::Other, format!("控制面回答解不开：{e}")))?;
        Ok(frame.body)
    }
}

/// 一个已连接的挂载。
pub struct Mounted {
    conn: Arc<Conn>,
}

impl Mounted {
    pub fn id(&self) -> MountId {
        self.conn.mount
    }

    pub fn spec(&self) -> &MountSpec {
        &self.conn.spec
    }

    /// 能力清单。**唯一真源**：UI 的灰/隐看它（`docs/25` §3 C6 规则 1）。
    pub fn caps(&self) -> &Caps {
        &self.conn.caps
    }

    pub fn query(&self, path: &VfsPath, attrs: AttrSet) -> Result<FileInfo, Error> {
        self.conn.query(path, attrs)
    }

    /// 流式枚举。drop 即取消。
    pub fn listing(&self, path: &VfsPath, attrs: AttrSet) -> Result<Listing, Error> {
        self.conn.start_listing(path, attrs)
    }

    /// 打开，返回真实 fd 的句柄。`rights()` 是**实际**权限。
    pub fn open(&self, path: &VfsPath, mode: OpenMode) -> Result<File, Error> {
        let (opened, fd) = self.conn.open(path, mode)?;
        Ok(File::new(
            std::fs::File::from(fd),
            opened.handle,
            opened.rights,
            opened.info,
            self.conn.clone(),
        ))
    }

    pub fn mutate(&self, op: MutateOp) -> Result<(), Error> {
        let reply = self.conn.call(mojia_vfs_proto::Message::Mutate { op })?;
        match reply.message {
            mojia_vfs_proto::Message::End { .. } => Ok(()),
            other => Err(Error::new(
                ErrorKind::Other,
                format!("Mutate 的回答不对：{other:?}"),
            )),
        }
    }

    pub fn mkdir(&self, path: &VfsPath) -> Result<(), Error> {
        self.mutate(MutateOp::Mkdir { path: path.clone() })
    }

    pub fn rename(&self, from: &VfsPath, to: &VfsPath) -> Result<(), Error> {
        self.mutate(MutateOp::Rename {
            from: from.clone(),
            to: to.clone(),
        })
    }

    pub fn delete(&self, path: &VfsPath) -> Result<(), Error> {
        self.mutate(MutateOp::Delete { path: path.clone() })
    }

    pub fn trash(&self, paths: &[VfsPath]) -> Result<(), Error> {
        self.mutate(MutateOp::Trash {
            paths: paths.to_vec(),
        })
    }

    pub fn symlink(&self, target: &str, path: &VfsPath) -> Result<(), Error> {
        self.mutate(MutateOp::Symlink {
            target: target.to_string(),
            path: path.clone(),
        })
    }

    /// 复制/移动（单个挂载内）。**逐条结果**在 `Transfer::finish()` 里，进度在 `recv_timeout()` 里。
    ///
    /// `ConflictPolicy::Ask` 会被后端拒绝：要问用户就先把策略展开成
    /// `Skip`/`Rename`/`Overwrite`（`docs/25` B6）。
    pub fn transfer(&self, plan: TransferPlan) -> Result<Transfer, Error> {
        self.conn.start_transfer(plan)
    }

    /// 订阅变更。drop 即取消订阅。
    pub fn watch(&self, path: &VfsPath, recursive: bool) -> Result<Watch, Error> {
        let rx = self.conn.watch(path, recursive)?;
        Ok(Watch::new(self.conn.clone(), path.clone(), rx))
    }
}

impl std::fmt::Debug for Mounted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Mounted")
            .field("id", &self.conn.mount)
            .field("spec", &self.conn.spec)
            .finish()
    }
}

/// 找 `mojia-vfsd`：先看自己所在目录与上一层（安装后 / `cargo test` 都成立），
/// 再交给 `PATH`。
fn find_vfsd() -> Result<PathBuf, Error> {
    let name = "mojia-vfsd";
    if let Ok(exe) = std::env::current_exe() {
        for dir in exe.ancestors().skip(1).take(2) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    Ok(PathBuf::from(name))
}
