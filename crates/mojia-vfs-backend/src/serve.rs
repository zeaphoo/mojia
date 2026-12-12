//! worker 骨架：一条数据面连接的生命周期。
//!
//! 后端的实现者只需要写 [`crate::Backend`]；读帧、派发、回帧、取消、fd 传递
//! 全部在这里。
//!
//! ## 形状
//!
//! ```text
//! 监听 socket ──accept──▶ 每个客户端一条连接
//!                           ├── reader：recvmsg → 解帧 → 派发（并发 spawn）
//!                           └── writer：一条 mpsc → sendmsg（**串行**写）
//! ```
//!
//! 写必须串行：`SCM_RIGHTS` 与字节流绑定在同一次 `sendmsg` 上，两个任务同时写
//! 会把 fd 和"它属于哪一帧"错配。所以所有出站帧走一条队列，由单个 writer 任务写。
//!
//! 读与写共用一个 `AsyncFd`：tokio 允许同时等 `readable`/`writable`，所以不需要
//! `split()` 成两半（split 之后 fd 的所有权反而更麻烦）。
//!
//! ## 一条连接上的并发
//!
//! 请求是**并发**处理的：枚举一个 7 万项的目录时，用户还能打开另一个文件。
//! 每个请求 spawn 一个任务，`Cancel{target}` 通过 `CancelHandle` 触发对应任务的
//! 协作式取消（[`crate::Ctx`]）。
//!
//! ## 背压（`docs/25` §11 R8）
//!
//! 出站队列本身无界（控制帧不能被行批次挡住），但**行帧**有水位：队列里超过
//! [`HIGH_WATER`] 帧时，产行的那条任务原地小睡，直到 writer 把队列排空。
//! 客户端不读的时候 worker 会停下来，而不是一直往内存里堆行。
//!
//! 为什么是"小睡"而不是 await：`Sink` 是执行器无关的同步 trait（`docs/25` §4.6），
//! 它没法 await；`sleep(1ms)` 会交出线程，所以 writer 一定能被调度到。

use std::collections::HashMap;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mojia_vfs_proto::{
    Error, ErrorKind, Event, FileInfo, Frame, Message, MountId, Progress, ReqId, Sink, Summary,
    WireError,
};
use tokio::io::unix::AsyncFd;
use tokio::sync::mpsc;

use crate::io::{self as raw, peer_uid};
use crate::{Backend, CancelHandle, Ctx, EventSink};

/// 行帧的水位：队列里超过这么多帧就让产行任务歇一下（每帧最多 512 行）。
pub const HIGH_WATER: usize = 64;

/// 一条待发出的帧（`fds` 会随这次 `sendmsg` 一起走，之后由 `OwnedFd` 关掉本地那份）。
struct Outgoing {
    bytes: Vec<u8>,
    fds: Vec<OwnedFd>,
}

/// 在 `path` 上监听，每个连接一条独立会话；返回时（出错/被关）删掉 socket 文件。
///
/// 权限由**两层**保证：目录 `0700`（`vfsd` 建）+ socket `0600`（这里设），
/// 再加 `SO_PEERCRED` 同 uid 校验。
pub async fn serve_at(backend: Arc<dyn Backend>, mount: MountId, path: &Path) -> io::Result<()> {
    // 上次崩溃留下的 socket 文件会让 bind 失败（EADDRINUSE）
    let _ = std::fs::remove_file(path);
    let listener = std::os::unix::net::UnixListener::bind(path)?;
    let _guard = SocketFile(path.to_path_buf());
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    let listener = tokio::net::UnixListener::from_std(listener)?;

    let uid = unsafe { libc::getuid() };
    loop {
        let (stream, _addr) = listener.accept().await?;
        let fd: OwnedFd = stream.into_std()?.into();
        match peer_uid(fd.as_raw_fd()) {
            Ok(peer) if peer == uid => {}
            Ok(peer) => {
                eprintln!("mojia-vfs: 拒绝来自 uid {peer} 的连接（只接受 uid {uid}）");
                continue;
            }
            Err(e) => {
                eprintln!("mojia-vfs: SO_PEERCRED 失败：{e}");
                continue;
            }
        }
        let backend = backend.clone();
        tokio::spawn(async move {
            if let Err(e) = serve_stream(backend, mount, fd).await {
                // 客户端断开是常态，不刷屏
                if e.kind() != io::ErrorKind::BrokenPipe
                    && e.kind() != io::ErrorKind::ConnectionReset
                    && e.kind() != io::ErrorKind::UnexpectedEof
                {
                    eprintln!("mojia-vfs: 连接结束：{e}");
                }
            }
        });
    }
}

/// 退出时删 socket 文件（否则下一次 bind 会撞上一个死文件）。
struct SocketFile(std::path::PathBuf);

impl Drop for SocketFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// 服务一条已经建立的连接（已含 fd）。测试与"从父进程继承 fd"两种场景都用它。
pub async fn serve_stream(
    backend: Arc<dyn Backend>,
    mount: MountId,
    fd: OwnedFd,
) -> io::Result<()> {
    raw::set_nonblocking(fd.as_raw_fd())?;
    // SAFETY: fd 归 `OwnedFd` 所有，注册期间不会被替换或关闭（tokio 1.54 起
    // `AsyncFd::new` 因为 I/O safety 被废弃，`register` 要求调用方给这条保证）。
    let afd = Arc::new(unsafe { AsyncFd::register(fd)? });
    let (tx, rx) = mpsc::unbounded_channel();

    let inflight = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let conn = Arc::new(Conn {
        backend,
        mount,
        out: tx,
        inflight: inflight.clone(),
        cancels: Mutex::new(HashMap::new()),
    });

    let writer = tokio::spawn(writer_loop(afd.clone(), rx, inflight));
    let read = reader_loop(afd, conn.clone()).await;

    // 让 writer 把队列里剩下的帧（尤其是最后那条 `Fail`）发完再收
    drop(conn);
    let _ = tokio::time::timeout(Duration::from_millis(500), writer).await;
    read
}

struct Conn {
    backend: Arc<dyn Backend>,
    mount: MountId,
    out: mpsc::UnboundedSender<Outgoing>,
    /// 队列里还没写出去的帧数（背压用）。
    inflight: Arc<std::sync::atomic::AtomicUsize>,
    /// 在飞请求 → 取消柄。`Cancel{target}` 查这张表。
    cancels: Mutex<HashMap<u32, CancelHandle>>,
}

impl Conn {
    fn emit(&self, req: ReqId, message: Message, fds: Vec<OwnedFd>) {
        match Frame::new(req, message).encode() {
            Ok(bytes) => {
                // 接收端没了就静默丢弃：这条连接已经没有意义
                self.inflight
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let _ = self.out.send(Outgoing { bytes, fds });
            }
            Err(e) => eprintln!("mojia-vfs: 编码失败（{e}）"),
        }
    }

    fn send(&self, req: ReqId, message: Message) {
        self.emit(req, message, Vec::new());
    }

    fn fail(&self, req: ReqId, error: Error) {
        self.send(req, Message::Fail { error });
    }

    fn register(&self, req: ReqId) -> Ctx {
        let cx = Ctx::new();
        self.cancels.lock().unwrap().insert(req.raw(), cx.handle());
        cx
    }

    fn finish(&self, req: ReqId) {
        self.cancels.lock().unwrap().remove(&req.raw());
    }

    async fn dispatch(self: Arc<Self>, frame: Frame, _fds: Vec<OwnedFd>) {
        let req = frame.req;
        match frame.message {
            Message::Hello { proto } => {
                if proto > mojia_vfs_proto::PROTO_VERSION {
                    self.fail(
                        req,
                        Error::new(
                            ErrorKind::NotSupported,
                            format!(
                                "客户端协议 v{proto}，worker 只到 v{}",
                                mojia_vfs_proto::PROTO_VERSION
                            ),
                        ),
                    );
                    return;
                }
                self.send(
                    req,
                    Message::HelloReply {
                        proto: mojia_vfs_proto::PROTO_VERSION,
                        mount: self.mount,
                        spec: self.backend.spec().clone(),
                        caps: self.backend.caps().clone(),
                    },
                );
            }
            Message::Ping { nonce } => self.send(req, Message::Pong { nonce }),
            Message::Cancel { target } => {
                if let Some(h) = self.cancels.lock().unwrap().remove(&target.raw()) {
                    h.cancel();
                }
            }
            Message::Query { path, attrs } => {
                let this = self.clone();
                let cx = self.register(req);
                tokio::spawn(async move {
                    let r = this.backend.query(&path, attrs, &cx).await;
                    this.finish(req);
                    match r {
                        Ok(info) => this.send(req, Message::QueryReply { info }),
                        Err(e) => this.fail(req, e),
                    }
                });
            }
            Message::Enumerate { path, attrs } => {
                let this = self.clone();
                let cx = self.register(req);
                tokio::spawn(async move {
                    let mut sink = RowsSink {
                        out: this.out.clone(),
                        inflight: this.inflight.clone(),
                        req,
                        finished: AtomicBool::new(false),
                    };
                    let r = this.backend.enumerate(&path, attrs, &mut sink, &cx).await;
                    this.finish(req);
                    if let Err(e) = r {
                        // 后端自己已经发过 Fail 就不要发第二条
                        if !sink.finished.load(Ordering::Relaxed) {
                            this.fail(req, e);
                        }
                    }
                });
            }
            Message::Open { path, mode } => {
                let this = self.clone();
                let cx = self.register(req);
                tokio::spawn(async move {
                    let r = this.backend.open(&path, mode, &cx).await;
                    this.finish(req);
                    match r {
                        Ok(opening) => this.emit(
                            req,
                            Message::Opened {
                                opened: opening.opened,
                            },
                            vec![opening.fd],
                        ),
                        Err(e) => this.fail(req, e),
                    }
                });
            }
            Message::StatHandle { handle, attrs } => {
                let this = self.clone();
                let cx = self.register(req);
                tokio::spawn(async move {
                    let r = this.backend.stat_handle(handle, attrs, &cx).await;
                    this.finish(req);
                    match r {
                        Ok(info) => this.send(req, Message::QueryReply { info }),
                        Err(e) => this.fail(req, e),
                    }
                });
            }
            Message::Close { handle } => {
                let this = self.clone();
                tokio::spawn(async move { this.backend.close(handle).await });
            }
            Message::Mutate { op } => {
                let this = self.clone();
                let cx = self.register(req);
                tokio::spawn(async move {
                    let r = this.backend.mutate(op, &cx).await;
                    this.finish(req);
                    match r {
                        // 变更类操作没有返回值，用 `End` 表示"做完了"
                        Ok(()) => this.send(
                            req,
                            Message::End {
                                summary: Summary::default(),
                            },
                        ),
                        Err(e) => this.fail(req, e),
                    }
                });
            }
            Message::Transfer { plan } => {
                let this = self.clone();
                let cx = self.register(req);
                tokio::spawn(async move {
                    let mut sink = ProgressSink {
                        out: this.out.clone(),
                        req,
                    };
                    let r = this.backend.transfer(&plan, &mut sink, &cx).await;
                    this.finish(req);
                    match r {
                        Ok(report) => this.send(req, Message::Done { report }),
                        Err(e) => this.fail(req, e),
                    }
                });
            }
            Message::Watch { path, recursive } => {
                let this = self.clone();
                let cx = self.register(req);
                tokio::spawn(async move {
                    let events = Arc::new(EventOut {
                        out: this.out.clone(),
                    });
                    let r = this.backend.watch(&path, recursive, events, &cx).await;
                    this.finish(req);
                    match r {
                        Ok(()) => this.send(
                            req,
                            Message::End {
                                summary: Summary::default(),
                            },
                        ),
                        Err(e) => this.fail(req, e),
                    }
                });
            }
            Message::Unwatch { path } => {
                let this = self.clone();
                tokio::spawn(async move {
                    match this.backend.unwatch(&path).await {
                        Ok(()) => this.send(
                            req,
                            Message::End {
                                summary: Summary::default(),
                            },
                        ),
                        Err(e) => this.fail(req, e),
                    }
                });
            }
            Message::ConflictAnswer { .. } => {
                // V1 没有任何后端会发 `ConflictAsk`，收到回答就是客户端搞错了
                self.fail(
                    req,
                    Error::new(ErrorKind::NotSupported, "当前没有待回答的冲突"),
                );
            }
            other => {
                // 客户端发来"回答"类消息：协议用错了，明确告诉它
                self.fail(
                    req,
                    Error::new(
                        ErrorKind::NotSupported,
                        format!("worker 不接受 {:?}", other.kind()),
                    ),
                );
            }
        }
    }
}

/// 枚举/查询的出口：直接把 `Sink` 调用变成 `Rows`/`End`/`Fail` 帧。
struct RowsSink {
    out: mpsc::UnboundedSender<Outgoing>,
    inflight: Arc<std::sync::atomic::AtomicUsize>,
    req: ReqId,
    finished: AtomicBool,
}

impl RowsSink {
    fn emit(&self, message: Message) {
        // 行批次：队列太深就先歇一下（背压）。控制帧（`End`/`Fail`）走
        // `emit_now`——它们不能被行挡住，否则客户端永远等不到结束。
        while self.inflight.load(std::sync::atomic::Ordering::Relaxed) > HIGH_WATER {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        self.emit_now(message);
    }

    fn emit_now(&self, message: Message) {
        if let Ok(bytes) = Frame::new(self.req, message).encode() {
            self.inflight
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let _ = self.out.send(Outgoing {
                bytes,
                fds: Vec::new(),
            });
        }
    }
}

impl Sink for RowsSink {
    fn rows(&mut self, rows: Vec<FileInfo>) {
        if rows.is_empty() {
            return;
        }
        self.emit(Message::Rows { rows });
    }

    fn progress(&mut self, progress: Progress) {
        self.emit(Message::Progress { progress });
    }

    fn done(&mut self, summary: Summary) {
        self.emit_now(Message::End { summary });
        self.finished.store(true, Ordering::Relaxed);
    }

    fn fail(&mut self, error: Error) {
        self.emit_now(Message::Fail { error });
        self.finished.store(true, Ordering::Relaxed);
    }
}

/// 传输的出口：只转发进度。逐条结果走 `transfer()` 的返回值（`Done` 帧）。
struct ProgressSink {
    out: mpsc::UnboundedSender<Outgoing>,
    req: ReqId,
}

impl Sink for ProgressSink {
    fn rows(&mut self, _rows: Vec<FileInfo>) {}
    fn progress(&mut self, progress: Progress) {
        if let Ok(bytes) = Frame::new(self.req, Message::Progress { progress }).encode() {
            let _ = self.out.send(Outgoing {
                bytes,
                fds: Vec::new(),
            });
        }
    }
    fn done(&mut self, _summary: Summary) {}
    fn fail(&mut self, _error: Error) {}
}

/// 监视事件的出口：主动帧（`req = 0`）。
struct EventOut {
    out: mpsc::UnboundedSender<Outgoing>,
}

impl EventSink for EventOut {
    fn send(&self, event: Event) {
        if let Ok(bytes) = Frame::new(ReqId::NONE, Message::Event { event }).encode() {
            let _ = self.out.send(Outgoing {
                bytes,
                fds: Vec::new(),
            });
        }
    }
}

/// 串行写。fd 与"它属于哪一帧"绑在同一次 `sendmsg` 上，所以只能有一个写者。
async fn writer_loop(
    afd: Arc<AsyncFd<OwnedFd>>,
    mut rx: mpsc::UnboundedReceiver<Outgoing>,
    inflight: Arc<std::sync::atomic::AtomicUsize>,
) {
    while let Some(out) = rx.recv().await {
        inflight.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        let fds: Vec<std::os::fd::RawFd> = out.fds.iter().map(|f| f.as_raw_fd()).collect();
        let mut written = 0;
        while written < out.bytes.len() {
            let mut guard = match afd.writable().await {
                Ok(g) => g,
                Err(_) => return,
            };
            let res = guard.try_io(|inner| {
                let rest = &out.bytes[written..];
                let attached: &[std::os::fd::RawFd] = if written == 0 { &fds } else { &[] };
                raw::send_all(inner.get_ref().as_raw_fd(), rest, attached)
            });
            match res {
                Ok(Ok(0)) => return,
                Ok(Ok(n)) => written += n,
                // 对端关了：这条连接结束，队列里剩下的没有意义
                Ok(Err(_)) => return,
                Err(_would_block) => continue,
            }
        }
        // `out.fds` 在这里 drop → 本地那份 fd 关掉（已经送到对面了）
    }
}

/// 读帧。半包靠 `pending` 累积，一次 `recvmsg` 可能解出多帧。
async fn reader_loop(afd: Arc<AsyncFd<OwnedFd>>, conn: Arc<Conn>) -> io::Result<()> {
    let mut pending: Vec<u8> = Vec::with_capacity(64 * 1024);
    let mut chunk = vec![0u8; 64 * 1024];
    let mut pending_fds: Vec<OwnedFd> = Vec::new();

    loop {
        loop {
            match Frame::decode(&pending) {
                Ok(Some((frame, used))) => {
                    pending.drain(..used);
                    let fds = std::mem::take(&mut pending_fds);
                    let this = conn.clone();
                    tokio::spawn(async move { this.dispatch(frame, fds).await });
                }
                Ok(None) => break,
                Err(e) => {
                    // 协议已经坏了：说一句再断，不要静默吞掉
                    conn.fail(ReqId::NONE, Error::new(ErrorKind::Other, describe(&e)));
                    return Ok(());
                }
            }
        }

        let mut guard = afd.readable().await?;
        let res = guard.try_io(|inner| {
            raw::recv_once(inner.get_ref().as_raw_fd(), &mut chunk, &mut pending_fds)
        });
        match res {
            Ok(Ok(0)) => return Ok(()), // 对端关闭
            Ok(Ok(n)) => pending.extend_from_slice(&chunk[..n]),
            Ok(Err(e)) => return Err(e),
            Err(_would_block) => continue,
        }
    }
}

fn describe(e: &WireError) -> String {
    e.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mojia_vfs_proto::{
        AttrSet, BackendId, Caps, EntryKind, FileId, Handle, MountSpec, MutateOp, OpenMode, Opened,
        Rights, SeekCaps, TransferPlan, TransferReport, VfsPath, WatchCaps,
    };
    use std::os::fd::{FromRawFd, RawFd};

    struct Fake {
        spec: MountSpec,
        caps: Caps,
    }

    #[async_trait::async_trait]
    impl Backend for Fake {
        fn spec(&self) -> &MountSpec {
            &self.spec
        }
        fn caps(&self) -> &Caps {
            &self.caps
        }
        async fn query(
            &self,
            path: &VfsPath,
            _attrs: AttrSet,
            cx: &Ctx,
        ) -> Result<FileInfo, Error> {
            cx.check()?;
            if path.as_str() == "/a.txt" {
                Ok(FileInfo::bare(
                    FileId::from_u64(1),
                    "a.txt",
                    EntryKind::File,
                ))
            } else {
                Err(Error::of(ErrorKind::NotFound))
            }
        }
        async fn enumerate(
            &self,
            _path: &VfsPath,
            _attrs: AttrSet,
            sink: &mut dyn Sink,
            cx: &Ctx,
        ) -> Result<(), Error> {
            cx.check()?;
            sink.rows(vec![
                FileInfo::bare(FileId::from_u64(1), "a.txt", EntryKind::File),
                FileInfo::bare(FileId::from_u64(2), "b", EntryKind::Dir),
            ]);
            sink.done(Summary {
                entries: 2,
                bytes: 0,
            });
            Ok(())
        }
        async fn open(
            &self,
            path: &VfsPath,
            mode: OpenMode,
            _cx: &Ctx,
        ) -> Result<crate::Opening, Error> {
            if path.as_str() != "/a.txt" {
                return Err(Error::of(ErrorKind::NotFound));
            }
            let f = std::fs::File::open("/dev/null").map_err(|e| Error::from_io(&e))?;
            let rights = if mode.contains(OpenMode::WRITE) {
                Rights::READ | Rights::WRITE
            } else {
                Rights::READ
            };
            Ok(crate::Opening::new(
                Handle::new(1),
                rights,
                FileInfo::bare(FileId::from_u64(1), "a.txt", EntryKind::File),
                f.into(),
            ))
        }
        async fn stat_handle(
            &self,
            _handle: Handle,
            _attrs: AttrSet,
            _cx: &Ctx,
        ) -> Result<FileInfo, Error> {
            Ok(FileInfo::bare(
                FileId::from_u64(1),
                "a.txt",
                EntryKind::File,
            ))
        }
        async fn close(&self, _handle: Handle) {}
        async fn mutate(&self, _op: MutateOp, _cx: &Ctx) -> Result<(), Error> {
            Ok(())
        }
        async fn transfer(
            &self,
            _plan: &TransferPlan,
            _sink: &mut dyn Sink,
            _cx: &Ctx,
        ) -> Result<TransferReport, Error> {
            Ok(TransferReport::default())
        }
    }

    fn fake() -> Arc<dyn Backend> {
        Arc::new(Fake {
            spec: MountSpec::new(BackendId::Local),
            caps: Caps::read_only(SeekCaps::Random, WatchCaps::Ids),
        })
    }

    fn pair() -> (OwnedFd, OwnedFd) {
        let mut fds = [0 as RawFd; 2];
        let rc = unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM, 0, fds.as_mut_ptr()) };
        assert_eq!(rc, 0);
        unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) }
    }

    /// 测试客户端：直接说协议，不走客户端库（客户端库还没写）。
    struct Client {
        fd: OwnedFd,
        pending: Vec<u8>,
        fds: Vec<OwnedFd>,
    }

    impl Client {
        fn new(fd: OwnedFd) -> Self {
            Self {
                fd,
                pending: Vec::new(),
                fds: Vec::new(),
            }
        }

        fn send(&self, req: ReqId, message: Message) {
            let bytes = Frame::new(req, message).encode().unwrap();
            raw::send_all(self.fd.as_raw_fd(), &bytes, &[]).unwrap();
        }

        fn recv(&mut self) -> (Frame, Vec<OwnedFd>) {
            loop {
                if let Some((frame, used)) = Frame::decode(&self.pending).unwrap() {
                    self.pending.drain(..used);
                    return (frame, std::mem::take(&mut self.fds));
                }
                let mut buf = [0u8; 64 * 1024];
                let mut fds = Vec::new();
                let n = raw::recv_once(self.fd.as_raw_fd(), &mut buf, &mut fds).unwrap();
                assert!(n > 0, "连接被意外关闭");
                self.pending.extend_from_slice(&buf[..n]);
                self.fds.extend(fds);
            }
        }
    }

    async fn setup() -> (Client, tokio::task::JoinHandle<io::Result<()>>) {
        let (server, client) = pair();
        let h = tokio::spawn(serve_stream(fake(), MountId::from_raw(7), server));
        (Client::new(client), h)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn hello_returns_mount_and_caps() {
        let (mut c, _h) = setup().await;
        c.send(ReqId::new(1), Message::Hello { proto: 1 });
        let (f, _) = c.recv();
        assert_eq!(f.req, ReqId::new(1));
        match f.message {
            Message::HelloReply {
                proto,
                mount,
                spec,
                caps,
            } => {
                assert_eq!(proto, mojia_vfs_proto::PROTO_VERSION);
                assert_eq!(mount, MountId::from_raw(7));
                assert_eq!(spec.backend, BackendId::Local);
                assert_eq!(caps.watch, WatchCaps::Ids);
            }
            other => panic!("期望 HelloReply，得到 {other:?}"),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn future_protocol_is_refused_politely() {
        let (mut c, _h) = setup().await;
        c.send(
            ReqId::new(1),
            Message::Hello {
                proto: mojia_vfs_proto::PROTO_VERSION + 1,
            },
        );
        let (f, _) = c.recv();
        assert!(
            matches!(f.message, Message::Fail { error } if error.kind == ErrorKind::NotSupported)
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn query_replies_and_errors_are_distinct() {
        let (mut c, _h) = setup().await;
        c.send(
            ReqId::new(2),
            Message::Query {
                path: VfsPath::new("/a.txt").unwrap(),
                attrs: AttrSet::BASIC,
            },
        );
        let (f, _) = c.recv();
        assert!(matches!(f.message, Message::QueryReply { .. }));

        c.send(
            ReqId::new(3),
            Message::Query {
                path: VfsPath::new("/nope").unwrap(),
                attrs: AttrSet::BASIC,
            },
        );
        let (f, _) = c.recv();
        assert!(matches!(f.message, Message::Fail { error } if error.kind == ErrorKind::NotFound));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn enumerate_streams_rows_then_end() {
        let (mut c, _h) = setup().await;
        c.send(
            ReqId::new(4),
            Message::Enumerate {
                path: VfsPath::root(),
                attrs: AttrSet::BASIC,
            },
        );
        let (f1, _) = c.recv();
        let rows = match f1.message {
            Message::Rows { rows } => rows,
            other => panic!("期望 Rows，得到 {other:?}"),
        };
        assert_eq!(rows.len(), 2);
        let (f2, _) = c.recv();
        assert!(matches!(f2.message, Message::End { summary } if summary.entries == 2));
        assert_eq!(f2.req, ReqId::new(4));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn open_sends_a_real_fd() {
        let (mut c, _h) = setup().await;
        c.send(
            ReqId::new(5),
            Message::Open {
                path: VfsPath::new("/a.txt").unwrap(),
                mode: OpenMode::READ,
            },
        );
        let (f, fds) = c.recv();
        assert_eq!(f.req, ReqId::new(5));
        let opened: Opened = match f.message {
            Message::Opened { opened } => opened,
            other => panic!("期望 Opened，得到 {other:?}"),
        };
        assert_eq!(opened.handle, Handle::new(1));
        assert_eq!(fds.len(), 1, "Opened 必须带一条 fd");
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { libc::fstat(fds[0].as_raw_fd(), &mut st) }, 0);
        // /dev/null 是个字符设备
        assert_eq!(st.st_mode & libc::S_IFMT, libc::S_IFCHR);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn ping_pong_and_stat_handle() {
        let (mut c, _h) = setup().await;
        c.send(ReqId::new(6), Message::Ping { nonce: 99 });
        let (f, _) = c.recv();
        assert!(matches!(f.message, Message::Pong { nonce: 99 }));

        c.send(
            ReqId::new(7),
            Message::StatHandle {
                handle: Handle::new(1),
                attrs: AttrSet::BASIC,
            },
        );
        let (f, _) = c.recv();
        assert!(matches!(f.message, Message::QueryReply { .. }));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn mutate_ends_with_empty_summary() {
        let (mut c, _h) = setup().await;
        c.send(
            ReqId::new(8),
            Message::Mutate {
                op: MutateOp::Mkdir {
                    path: VfsPath::new("/new").unwrap(),
                },
            },
        );
        let (f, _) = c.recv();
        assert!(matches!(f.message, Message::End { .. }));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn two_clients_share_one_backend() {
        let backend = fake();
        let (s1, c1) = pair();
        let (s2, c2) = pair();
        let h1 = tokio::spawn(serve_stream(backend.clone(), MountId::from_raw(1), s1));
        let h2 = tokio::spawn(serve_stream(backend, MountId::from_raw(1), s2));
        let mut a = Client::new(c1);
        let mut b = Client::new(c2);
        a.send(ReqId::new(1), Message::Hello { proto: 1 });
        b.send(ReqId::new(1), Message::Hello { proto: 1 });
        assert!(matches!(a.recv().0.message, Message::HelloReply { .. }));
        assert!(matches!(b.recv().0.message, Message::HelloReply { .. }));
        h1.abort();
        h2.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn closing_the_client_ends_the_session() {
        let (c, h) = setup().await;
        drop(c);
        let r = tokio::time::timeout(Duration::from_secs(2), h)
            .await
            .expect("连接该在 2 秒内结束")
            .unwrap();
        assert!(r.is_ok(), "正常关闭不该报错：{r:?}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn garbage_frame_gets_a_fail_and_disconnect() {
        let (mut c, h) = setup().await;
        let mut bad = vec![0u8; 11];
        bad[..4].copy_from_slice(&4u32.to_le_bytes());
        bad[4] = mojia_vfs_proto::Kind::Ping as u8;
        bad.extend_from_slice(b"\xff\xff\xff\xff");
        raw::send_all(c.fd.as_raw_fd(), &bad, &[]).unwrap();
        let (f, _) = c.recv();
        assert!(matches!(f.message, Message::Fail { .. }));
        assert_eq!(f.req, ReqId::NONE);
        let r = tokio::time::timeout(Duration::from_secs(2), h)
            .await
            .unwrap();
        assert!(r.unwrap().is_ok());
    }
}
