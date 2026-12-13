//! 流式结果：`Listing`（枚举）与 `Watch`（变更）。
//!
//! 两者都是**可 drop 的对象**：drop 就取消，不用调用方记得"收尾"。
//! 这一条很重要——文件管理器在用户狂按方向键时会丢掉大量枚举，漏掉一个 `Cancel`
//! 就是一个还在跑的后端任务。
//!
//! 等待是阻塞的（`next_timeout`），因为消费方（GTK 的 I/O 线程）本来就是这么工作的；
//! 想接主循环的调用方拿 `next_timeout(0)` 轮询，或用 `spawn` 到自己的线程
//! ——`docs/25` §4.6：**桥在消费方**，核心不认识任何主循环。

use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

use mojia_vfs_proto::{Error, ErrorKind, Event, FileInfo, Progress, ReqId, Summary, VfsPath};

use crate::conn::Conn;

/// 枚举/长操作的一次输出。
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ListingEvent {
    /// 一批行（首批小、之后 512，`docs/20` §4.3）。
    Rows(Vec<FileInfo>),
    Progress(Progress),
    /// 正常结束。**之前收到的行依然有效**。
    End(Summary),
    Failed(Error),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WaitError {
    /// 到时间了，但流还在。
    Timeout,
    /// 连接断了 / 后台任务没了。
    Closed,
}

/// 一次枚举。drop 会发 `Cancel`（除非已经结束）。
pub struct Listing {
    conn: Arc<Conn>,
    rx: Receiver<ListingEvent>,
    req: ReqId,
    finished: bool,
}

impl Listing {
    pub(crate) fn new(conn: Arc<Conn>, rx: Receiver<ListingEvent>, req: ReqId) -> Self {
        Self {
            conn,
            rx,
            req,
            finished: false,
        }
    }

    /// 阻塞取下一条。结束或断开时返回 `None`。
    ///
    /// 不叫 `next`：它和 `Iterator::next` 的语义不一样（这里一批一批地给，
    /// 而且会阻塞）。
    pub fn recv(&mut self) -> Option<ListingEvent> {
        self.recv_timeout(Duration::from_secs(3600)).ok()
    }

    /// 带超时。超时返回 `Err(Timeout)`，**不是** `None`——两者含义完全不同。
    pub fn recv_timeout(&mut self, wait: Duration) -> Result<ListingEvent, WaitError> {
        match self.rx.recv_timeout(wait) {
            Ok(ev) => {
                if matches!(ev, ListingEvent::End(_) | ListingEvent::Failed(_)) {
                    self.finished = true;
                }
                Ok(ev)
            }
            Err(RecvTimeoutError::Timeout) => Err(WaitError::Timeout),
            Err(RecvTimeoutError::Disconnected) => Err(WaitError::Closed),
        }
    }

    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// 提前放弃。等价于 drop，但可以显式表达"用户点了取消"。
    pub fn cancel(mut self) {
        self.cancel_inner();
    }

    fn cancel_inner(&mut self) {
        if !self.finished {
            self.finished = true;
            self.conn.cancel(self.req);
        }
    }
}

impl Drop for Listing {
    fn drop(&mut self) {
        self.cancel_inner();
    }
}

/// 复制/移动的一次输出。逐条结果在 `Done` 里，**不折叠成一个 `Result`**。
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum TransferEvent {
    Progress(Progress),
    Done(mojia_vfs_proto::TransferReport),
    Failed(Error),
}

/// 一次复制/移动。drop 会发 `Cancel`（除非已经结束）。
pub struct Transfer {
    /// 跨 mount 的传输由客户端自己搬字节，没有 worker 的请求号。
    conn: Option<Arc<Conn>>,
    rx: Receiver<TransferEvent>,
    req: ReqId,
    /// 跨 mount 时的取消标志。
    cancel: Option<Arc<std::sync::atomic::AtomicBool>>,
    finished: bool,
}

impl Transfer {
    pub(crate) fn new(conn: Arc<Conn>, rx: Receiver<TransferEvent>, req: ReqId) -> Self {
        Self {
            conn: Some(conn),
            rx,
            req,
            cancel: None,
            finished: false,
        }
    }

    /// 跨 mount 的传输：没有 worker 请求，靠一个共享标志取消。
    pub(crate) fn detached(
        rx: Receiver<TransferEvent>,
        cancel: Arc<std::sync::atomic::AtomicBool>,
    ) -> Self {
        Self {
            conn: None,
            rx,
            req: ReqId::default(),
            cancel: Some(cancel),
            finished: false,
        }
    }

    pub fn recv_timeout(&mut self, wait: Duration) -> Result<TransferEvent, WaitError> {
        match self.rx.recv_timeout(wait) {
            Ok(ev) => {
                if matches!(ev, TransferEvent::Done(_) | TransferEvent::Failed(_)) {
                    self.finished = true;
                }
                Ok(ev)
            }
            Err(RecvTimeoutError::Timeout) => Err(WaitError::Timeout),
            Err(RecvTimeoutError::Disconnected) => Err(WaitError::Closed),
        }
    }

    /// 阻塞到结束，返回逐条结果。
    pub fn finish(mut self) -> Result<mojia_vfs_proto::TransferReport, Error> {
        loop {
            match self.recv_timeout(Duration::from_secs(3600)) {
                Ok(TransferEvent::Progress(_)) => continue,
                Ok(TransferEvent::Done(report)) => return Ok(report),
                Ok(TransferEvent::Failed(e)) => return Err(e),
                Err(WaitError::Closed) => {
                    return Err(Error::new(ErrorKind::NotMounted, "传输中途断开"))
                }
                Err(WaitError::Timeout) => {
                    return Err(Error::of(ErrorKind::Timeout));
                }
            }
        }
    }

    pub fn cancel(mut self) {
        self.cancel_inner();
    }

    /// 请求取消但**继续收**终态：worker 可能已经把这一项做完了，
    /// 调用方需要知道真实结果（"取消了但文件其实已经在了"不能谎报成取消）。
    pub fn request_cancel(&mut self) {
        if self.finished {
            return;
        }
        if let Some(conn) = &self.conn {
            conn.fire(mojia_vfs_proto::Message::Cancel { target: self.req });
        }
        if let Some(cancel) = &self.cancel {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    fn cancel_inner(&mut self) {
        if self.finished {
            return;
        }
        self.finished = true;
        if let Some(conn) = &self.conn {
            conn.cancel(self.req);
        }
        if let Some(cancel) = &self.cancel {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

impl Drop for Transfer {
    fn drop(&mut self) {
        self.cancel_inner();
    }
}

/// 一个目录（或子树）的变更订阅。drop 会发 `Unwatch`。
pub struct Watch {
    conn: Arc<Conn>,
    path: VfsPath,
    rx: Receiver<Event>,
}

impl Watch {
    pub(crate) fn new(conn: Arc<Conn>, path: VfsPath, rx: Receiver<Event>) -> Self {
        Self { conn, path, rx }
    }

    /// 阻塞等下一条事件。
    pub fn recv_timeout(&mut self, wait: Duration) -> Result<Event, WaitError> {
        match self.rx.recv_timeout(wait) {
            Ok(e) => Ok(e),
            Err(RecvTimeoutError::Timeout) => Err(WaitError::Timeout),
            Err(RecvTimeoutError::Disconnected) => Err(WaitError::Closed),
        }
    }

    pub fn path(&self) -> &VfsPath {
        &self.path
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.conn.unwatch(&self.path);
    }
}

/// 把"一次枚举"收成一个 `Vec`。**只给测试与小目录用**——大目录请用 `Listing`。
pub fn collect(listing: &mut Listing) -> Result<Vec<FileInfo>, Error> {
    let mut out = Vec::new();
    loop {
        match listing.recv() {
            Some(ListingEvent::Rows(rows)) => out.extend(rows),
            Some(ListingEvent::Progress(_)) => {}
            Some(ListingEvent::End(_)) => return Ok(out),
            Some(ListingEvent::Failed(e)) => return Err(e),
            None => return Err(Error::new(ErrorKind::NotMounted, "枚举中途断开")),
        }
    }
}
