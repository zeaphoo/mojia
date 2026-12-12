//! 一条到 worker 的数据面连接（客户端侧）。
//!
//! 三个任务/结构：
//!
//! - **写**：所有出站帧走一条队列，单个任务 `sendmsg`（`SCM_RIGHTS` 与字节流绑定，
//!   不能并发写）。
//! - **读**：一个任务解帧，按 `req` 把回答投给对应等待者。
//! - **等待表**：`req → 等待者`。一次性请求用 `One`，流式用 `Stream`。
//!
//! 对外的等待用 `std::sync::mpsc`，**不是** tokio 的——公开 API 不能出现 tokio 类型
//! （`docs/25` §4.6），而且调用方（GTK 的 I/O 线程）本来就想要一个能 `recv_timeout`
//! 的东西。

use std::collections::HashMap;
use std::os::fd::{AsRawFd, OwnedFd};
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mojia_vfs_io as raw;
use mojia_vfs_proto::{
    Caps, Error, ErrorKind, Event, FileInfo, Frame, Message, MountId, MountSpec, OpenMode, Opened,
    ReqId, VfsPath, PROTO_VERSION,
};
use tokio::io::unix::AsyncFd;
use tokio::sync::mpsc as tmpsc;

use crate::listing::{Listing, ListingEvent, Transfer, TransferEvent};

/// 一次性请求的默认等待上限。远程后端慢起来真的会慢，但"永远等"更糟。
const CALL_TIMEOUT: Duration = Duration::from_secs(60);

/// 一次回答：消息 + 随行 fd（只有 `Opened` 会带）。
pub(crate) struct Reply {
    pub message: Message,
    pub fds: Vec<OwnedFd>,
}

pub(crate) enum Pending {
    One(Sender<Reply>),
    Stream(Sender<ListingEvent>),
    Transfer(Sender<TransferEvent>),
}

struct Out {
    bytes: Vec<u8>,
    fds: Vec<OwnedFd>,
}

pub(crate) struct Conn {
    pub mount: MountId,
    pub spec: MountSpec,
    pub caps: Caps,
    out: tmpsc::UnboundedSender<Out>,
    pending: Mutex<HashMap<u32, Pending>>,
    next: AtomicU32,
    watches: Mutex<Vec<(VfsPath, Sender<Event>)>>,
}

impl Conn {
    /// 连上 worker 并握手。`expect` 用来核对"这个 socket 确实是那个 mount"。
    pub(crate) async fn connect(
        socket: &Path,
        expect: MountId,
        spec: MountSpec,
        caps: Caps,
    ) -> Result<Arc<Self>, Error> {
        let stream = tokio::net::UnixStream::connect(socket)
            .await
            .map_err(|e| Error::new(ErrorKind::Io, format!("连不上 worker：{e}")))?;
        let (mut r, mut w) = stream.into_split();

        let bytes = Frame::new(
            ReqId::new(1),
            Message::Hello {
                proto: PROTO_VERSION,
            },
        )
        .encode()
        .map_err(|e| Error::new(ErrorKind::Other, e.to_string()))?;
        tokio::io::AsyncWriteExt::write_all(&mut w, &bytes)
            .await
            .map_err(|e| Error::new(ErrorKind::Io, e.to_string()))?;

        let mut buf = Vec::new();
        let mut chunk = [0u8; 8192];
        let handshake = loop {
            let n = tokio::time::timeout(
                CALL_TIMEOUT,
                tokio::io::AsyncReadExt::read(&mut r, &mut chunk),
            )
            .await
            .map_err(|_| Error::of(ErrorKind::Timeout))?
            .map_err(|e| Error::new(ErrorKind::Io, e.to_string()))?;
            if n == 0 {
                return Err(Error::new(ErrorKind::Io, "worker 在握手时关掉了连接"));
            }
            buf.extend_from_slice(&chunk[..n]);
            match Frame::decode(&buf) {
                Ok(Some((frame, _))) => break frame.message,
                Ok(None) => continue,
                Err(e) => return Err(Error::new(ErrorKind::Other, e.to_string())),
            }
        };
        let (mount, worker_caps) = match handshake {
            Message::HelloReply { mount, caps, .. } => (mount, caps),
            Message::Fail { error } => return Err(error),
            other => {
                return Err(Error::new(
                    ErrorKind::Other,
                    format!("握手时收到 {other:?}"),
                ))
            }
        };
        if mount != expect {
            return Err(Error::new(
                ErrorKind::Other,
                format!("worker 的 mount id 是 {mount}，要的是 {expect}"),
            ));
        }
        // 能力以 worker 为准：vfsd 缓存的可能是上一个 worker 的
        let caps = if worker_caps == caps {
            caps
        } else {
            worker_caps
        };

        let fd: OwnedFd = r
            .reunite(w)
            .map_err(|_| Error::new(ErrorKind::Io, "连接重组失败"))?
            .into_std()
            .map_err(|e| Error::new(ErrorKind::Io, e.to_string()))?
            .into();
        raw::set_nonblocking(fd.as_raw_fd())
            .map_err(|e| Error::new(ErrorKind::Io, e.to_string()))?;
        // SAFETY: fd 归 OwnedFd 所有，注册期间不会被替换或关闭
        let afd = Arc::new(
            unsafe { AsyncFd::register(fd) }
                .map_err(|e| Error::new(ErrorKind::Io, e.to_string()))?,
        );

        let (tx, rx) = tmpsc::unbounded_channel();
        let conn = Arc::new(Self {
            mount,
            spec,
            caps,
            out: tx,
            pending: Mutex::new(HashMap::new()),
            next: AtomicU32::new(1),
            watches: Mutex::new(Vec::new()),
        });

        tokio::spawn(write_loop(afd.clone(), rx));
        tokio::spawn(read_loop(afd, conn.clone()));
        Ok(conn)
    }

    fn next_req(&self) -> ReqId {
        ReqId::new(self.next.fetch_add(1, Ordering::Relaxed))
    }

    fn register(&self, req: ReqId, pending: Pending) {
        self.pending.lock().unwrap().insert(req.raw(), pending);
    }

    fn take(&self, req: ReqId) -> Option<Pending> {
        self.pending.lock().unwrap().remove(&req.raw())
    }

    /// 只发不等（`Close`/`Cancel`/`Unwatch` 这类"说完就算"的帧）。
    pub(crate) fn fire(&self, message: Message) {
        let req = self.next_req();
        self.fire_req(req, message);
    }

    fn fire_req(&self, req: ReqId, message: Message) {
        match Frame::new(req, message).encode() {
            Ok(bytes) => {
                let _ = self.out.send(Out {
                    bytes,
                    fds: Vec::new(),
                });
            }
            Err(e) => eprintln!("mojia-vfs: 编码失败：{e}"),
        }
    }

    /// 发一个请求并等回答。`Err` 只表示"没拿到正常回答"。
    pub(crate) fn call(&self, message: Message) -> Result<Reply, Error> {
        self.call_timeout(message, CALL_TIMEOUT)
    }

    pub(crate) fn call_timeout(&self, message: Message, timeout: Duration) -> Result<Reply, Error> {
        let (tx, rx) = std::sync::mpsc::channel();
        let req = self.next_req();
        self.register(req, Pending::One(tx));
        self.fire_req(req, message);
        match rx.recv_timeout(timeout) {
            Ok(reply) => {
                // 一次性请求：不管成功失败，等待表里都不该再有它
                self.take(req);
                match reply.message {
                    Message::Fail { error } => Err(error),
                    _ => Ok(reply),
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                self.cancel(req);
                Err(Error::of(ErrorKind::Timeout))
            }
            Err(RecvTimeoutError::Disconnected) => {
                Err(Error::new(ErrorKind::NotMounted, "worker 连接已断开"))
            }
        }
    }

    /// 取消：把等待表里那条摘掉，并告诉 worker 别再算了。
    pub(crate) fn cancel(&self, req: ReqId) {
        self.take(req);
        self.fire(Message::Cancel { target: req });
    }

    pub(crate) fn query(
        &self,
        path: &VfsPath,
        attrs: mojia_vfs_proto::AttrSet,
    ) -> Result<FileInfo, Error> {
        let reply = self.call(Message::Query {
            path: path.clone(),
            attrs,
        })?;
        match reply.message {
            Message::QueryReply { info } => Ok(info),
            other => Err(unexpected("Query", &other)),
        }
    }

    pub(crate) fn open(&self, path: &VfsPath, mode: OpenMode) -> Result<(Opened, OwnedFd), Error> {
        let reply = self.call(Message::Open {
            path: path.clone(),
            mode,
        })?;
        let opened = match reply.message {
            Message::Opened { opened } => opened,
            other => return Err(unexpected("Open", &other)),
        };
        let fd = reply
            .fds
            .into_iter()
            .next()
            .ok_or_else(|| Error::new(ErrorKind::Io, "Opened 没带 fd"))?;
        Ok((opened, fd))
    }

    pub(crate) fn start_listing(
        self: &Arc<Self>,
        path: &VfsPath,
        attrs: mojia_vfs_proto::AttrSet,
    ) -> Result<Listing, Error> {
        let (tx, rx) = std::sync::mpsc::channel();
        let req = self.next_req();
        self.register(req, Pending::Stream(tx));
        self.fire_req(
            req,
            Message::Enumerate {
                path: path.clone(),
                attrs,
            },
        );
        Ok(Listing::new(self.clone(), rx, req))
    }

    pub(crate) fn start_transfer(
        self: &Arc<Self>,
        plan: mojia_vfs_proto::TransferPlan,
    ) -> Result<Transfer, Error> {
        let (tx, rx) = std::sync::mpsc::channel();
        let req = self.next_req();
        self.register(req, Pending::Transfer(tx));
        self.fire_req(req, Message::Transfer { plan });
        Ok(Transfer::new(self.clone(), rx, req))
    }

    pub(crate) fn watch(&self, path: &VfsPath, recursive: bool) -> Result<Receiver<Event>, Error> {
        let (tx, rx) = std::sync::mpsc::channel();
        self.watches.lock().unwrap().push((path.clone(), tx));
        let reply = self.call(Message::Watch {
            path: path.clone(),
            recursive,
        })?;
        match reply.message {
            Message::End { .. } => Ok(rx),
            other => Err(unexpected("Watch", &other)),
        }
    }

    pub(crate) fn unwatch(&self, path: &VfsPath) {
        self.watches.lock().unwrap().retain(|(p, _)| p != path);
        self.fire(Message::Unwatch { path: path.clone() });
    }

    /// 把一帧投给等待者。`req == 0` 是主动事件。
    fn deliver(&self, frame: Frame, fds: Vec<OwnedFd>) {
        if frame.req.is_none() {
            if let Message::Event { event } = frame.message {
                let watches = self.watches.lock().unwrap();
                for (path, tx) in watches.iter() {
                    let hit = match event.path() {
                        Some(p) => {
                            p == path || p.as_str().starts_with(&format!("{}/", path.as_str()))
                        }
                        // 整片失效：通知所有订阅者，宁可多刷
                        None => true,
                    };
                    if hit {
                        let _ = tx.send(event.clone());
                    }
                }
            }
            return;
        }

        let pending = self.pending.lock().unwrap().remove(&frame.req.raw());
        match pending {
            Some(Pending::One(tx)) => {
                let _ = tx.send(Reply {
                    message: frame.message,
                    fds,
                });
            }
            Some(Pending::Transfer(tx)) => {
                let done = match &frame.message {
                    Message::Progress { progress } => {
                        let _ = tx.send(TransferEvent::Progress(progress.clone()));
                        false
                    }
                    Message::Done { report } => {
                        let _ = tx.send(TransferEvent::Done(report.clone()));
                        true
                    }
                    Message::Fail { error } => {
                        let _ = tx.send(TransferEvent::Failed(error.clone()));
                        true
                    }
                    _ => false,
                };
                if !done {
                    self.pending
                        .lock()
                        .unwrap()
                        .insert(frame.req.raw(), Pending::Transfer(tx));
                }
            }
            Some(Pending::Stream(tx)) => {
                let done = match &frame.message {
                    Message::Rows { rows } => {
                        let _ = tx.send(ListingEvent::Rows(rows.clone()));
                        false
                    }
                    Message::Progress { progress } => {
                        let _ = tx.send(ListingEvent::Progress(progress.clone()));
                        false
                    }
                    Message::End { summary } => {
                        let _ = tx.send(ListingEvent::End(*summary));
                        true
                    }
                    Message::Fail { error } => {
                        let _ = tx.send(ListingEvent::Failed(error.clone()));
                        true
                    }
                    _ => false,
                };
                // 没结束就放回去，后续帧还要用这个通道
                if !done {
                    self.pending
                        .lock()
                        .unwrap()
                        .insert(frame.req.raw(), Pending::Stream(tx));
                }
            }
            None => {}
        }
    }
}

fn unexpected(what: &str, got: &Message) -> Error {
    Error::new(
        ErrorKind::Other,
        format!("{what} 的回答不是预期的：{got:?}"),
    )
}

async fn write_loop(afd: Arc<AsyncFd<OwnedFd>>, mut rx: tmpsc::UnboundedReceiver<Out>) {
    while let Some(out) = rx.recv().await {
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
                Ok(Err(_)) => return,
                Err(_would_block) => continue,
            }
        }
    }
}

async fn read_loop(afd: Arc<AsyncFd<OwnedFd>>, conn: Arc<Conn>) {
    let mut pending: Vec<u8> = Vec::with_capacity(64 * 1024);
    let mut chunk = vec![0u8; 64 * 1024];
    let mut fds: Vec<OwnedFd> = Vec::new();
    loop {
        loop {
            match Frame::decode(&pending) {
                Ok(Some((frame, used))) => {
                    pending.drain(..used);
                    conn.deliver(frame, std::mem::take(&mut fds));
                }
                Ok(None) => break,
                Err(e) => {
                    // 协议坏了：让所有等待者以 NotMounted 结束，而不是永远挂着
                    eprintln!("mojia-vfs: 数据面解码失败：{e}");
                    conn.pending.lock().unwrap().clear();
                    return;
                }
            }
        }
        let mut guard = match afd.readable().await {
            Ok(g) => g,
            Err(_) => return,
        };
        let res =
            guard.try_io(|inner| raw::recv_once(inner.get_ref().as_raw_fd(), &mut chunk, &mut fds));
        match res {
            Ok(Ok(0)) => {
                conn.pending.lock().unwrap().clear();
                return;
            }
            Ok(Ok(n)) => pending.extend_from_slice(&chunk[..n]),
            Ok(Err(_)) => {
                conn.pending.lock().unwrap().clear();
                return;
            }
            Err(_would_block) => continue,
        }
    }
}
