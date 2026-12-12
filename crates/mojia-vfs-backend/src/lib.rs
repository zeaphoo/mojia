//! 后端契约：**worker 只需要实现这一个 trait**。
//!
//! `docs/25` §8.1 的第二层。它只依赖 `mojia-vfs-proto`——**不依赖客户端**。
//! 这条依赖方向是刻意的：如果后端能用客户端的类型，就会有人在后端里写
//! "重试三次"、"缓存结果"、"对账事件"，而这些全都属于客户端/权威的职责
//! （`docs/25` §4.1 铁律 A、D）。
//!
//! ## 写一个后端要回答的四个问题
//!
//! 1. **`caps()` 是什么**：不支持的就在 `Caps` 里写 false，方法返回 `NotSupported`。
//!    **不许**"看起来能用，用了才报错"（§3 C6 规则 2）。
//! 2. **`FileId` 从哪来**：改名不变的原生标识优先；没有就用路径合成，
//!    并在 `Renamed` 事件里迁移（§3 C2）。
//! 3. **哪些操作是原子的**：`rename` 不原子就别在 `WriteCaps::ATOMIC_RENAME` 里说谎。
//! 4. **失败怎么收敛**：任何底层错误都要变成 18 类之一（[`ErrorKind`]），
//!    原文留在 `Error::message`。
//!
//! ## 一个后端的形状
//!
//! ```rust,ignore
//! struct LocalBackend { root: PathBuf, caps: Caps }
//!
//! #[async_trait::async_trait]
//! impl Backend for LocalBackend {
//!     fn caps(&self) -> &Caps { &self.caps }
//!     async fn query(&self, path: &VfsPath, attrs: AttrSet, cx: &Ctx) -> Result<FileInfo, Error> {
//!         cx.check()?;
//!         // …statx / lstat…
//!     }
//!     // 其余方法…
//! }
//! ```
//!
//! 句柄相关的实现有一处容易搞错：`open` 返回的 fd 会被 `SCM_RIGHTS` 送给客户端，
//! 但**后端自己也要留一份**（`stat_handle` 要用，而且客户端 `close(fd)` 不会通知
//! 任何人）。所以 [`Opening`] 里既有要送出去的 `fd`，也有 worker 记在表里的 `handle`。

use std::os::fd::OwnedFd;

use async_trait::async_trait;
use mojia_vfs_proto::{
    AttrSet, Caps, Error, ErrorKind, Event, FileInfo, Handle, MountSpec, MutateOp, OpenMode,
    Opened, Rights, Sink, TransferPlan, TransferReport, VfsPath,
};

pub mod ctx;
pub mod serve;

/// 传输层在 `mojia-vfs-io`（客户端也要用，不能挂在 backend 上）。
pub use mojia_vfs_io as io;

pub use ctx::{CancelHandle, Ctx};
pub use serve::{serve_at, serve_stream};

/// `open` 的完整结果：协议要发的那部分 + 一条真实的数据 fd。
#[derive(Debug)]
pub struct Opening {
    /// `handle` / `rights` / `info`——原样进 `Opened` 帧。
    pub opened: Opened,
    /// 数据面 fd。worker 会 `SCM_RIGHTS` 送出去，并自己留一份（或按需 dup）。
    pub fd: OwnedFd,
}

impl Opening {
    pub fn new(handle: Handle, rights: Rights, info: FileInfo, fd: OwnedFd) -> Self {
        Self {
            opened: Opened {
                handle,
                rights,
                info,
            },
            fd,
        }
    }
}

/// 事件的出口。`watch` 返回之后事件还在来，所以它是 `&self` 而不是 `&mut self`。
///
/// 刻意**不认识**任何执行器：worker 的实现就是"往数据 socket 写一帧"。
pub trait EventSink: Send + Sync + 'static {
    fn send(&self, event: Event);
}

/// 丢弃所有事件（测试 / `Caps::watch = None` 的后端）。
#[derive(Clone, Copy, Debug, Default)]
pub struct NullEvents;

impl EventSink for NullEvents {
    fn send(&self, _event: Event) {}
}

/// 一个挂载的后端。
///
/// `&self` 而不是 `&mut self`：同一个挂载上会有并发操作（枚举 A 目录时打开 B 文件），
/// 后端自己用内部可变性管理连接池/句柄表。
#[async_trait]
pub trait Backend: Send + Sync + 'static {
    /// 这个挂载是什么（`vfsd` 用它核对）。
    fn spec(&self) -> &MountSpec;

    /// 能力清单。**唯一真源**，`Hello` 时就发给客户端。
    fn caps(&self) -> &Caps;

    // ── 读 ──

    /// 单条属性查询。`attrs` 之外的字段留 `None`。
    async fn query(&self, path: &VfsPath, attrs: AttrSet, cx: &Ctx) -> Result<FileInfo, Error>;

    /// 流式枚举。分批 `sink.rows()`，最后 `sink.done()`；出错 `sink.fail()` 并返回 `Err`。
    ///
    /// 两个约定：
    /// - **已经投递的行依然有效**（部分成功是合法结果）；
    /// - 每批之间调 `cx.check()`，取消后立刻停下并清理。
    async fn enumerate(
        &self,
        path: &VfsPath,
        attrs: AttrSet,
        sink: &mut dyn Sink,
        cx: &Ctx,
    ) -> Result<(), Error>;

    // ── 句柄 I/O ──

    /// 打开。返回的 `rights` 是**实际**权限，可能比请求的少（只读挂载、服务器锁）。
    async fn open(&self, path: &VfsPath, mode: OpenMode, cx: &Ctx) -> Result<Opening, Error>;

    /// `fstat` 语义。句柄之后不再有路径（§3 C3）。
    async fn stat_handle(
        &self,
        handle: Handle,
        attrs: AttrSet,
        cx: &Ctx,
    ) -> Result<FileInfo, Error>;

    /// 关闭。**幂等**：重复关闭同一个句柄不算错误（客户端崩溃重连时会重发）。
    async fn close(&self, handle: Handle);

    // ── 变更 ──

    async fn mutate(&self, op: MutateOp, cx: &Ctx) -> Result<(), Error>;

    /// 复制/移动。默认实现是"不支持"——只有 `Caps.transfer` 里说支持的后端才该覆盖它。
    ///
    /// 同 mount 优先走服务端语义；退化成读+写时也要按 `docs/20` §6.1 的 8 条规则
    /// （先写临时名、原子改名、失败清理）。
    async fn transfer(
        &self,
        _plan: &TransferPlan,
        _sink: &mut dyn Sink,
        _cx: &Ctx,
    ) -> Result<TransferReport, Error> {
        Err(Error::new(
            ErrorKind::NotSupported,
            "这个后端没有实现 transfer",
        ))
    }

    // ── 监视 ──

    /// 开始监视。事件走 `events`，**带 `FileId`**；只能给名字的后端要在
    /// `Caps.watch` 里降级成 `Names`（§3 C5）。
    async fn watch(
        &self,
        _path: &VfsPath,
        _recursive: bool,
        _events: std::sync::Arc<dyn EventSink>,
        _cx: &Ctx,
    ) -> Result<(), Error> {
        Err(Error::new(
            ErrorKind::NotSupported,
            "这个后端没有实现 watch",
        ))
    }

    async fn unwatch(&self, _path: &VfsPath) -> Result<(), Error> {
        Err(Error::new(
            ErrorKind::NotSupported,
            "这个后端没有实现 watch",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mojia_vfs_proto::{
        BackendId, EntryKind, FileId, NullSink, OpenMode, SeekCaps, Summary, WatchCaps, WriteCaps,
    };
    use std::collections::BTreeMap;
    use std::os::fd::OwnedFd;

    /// 一个只读的假后端：证明 trait 可被实现，且默认实现的行为符合预期。
    struct Fake {
        spec: MountSpec,
        caps: Caps,
        files: BTreeMap<String, FileInfo>,
    }

    impl Fake {
        fn new() -> Self {
            let mut files = BTreeMap::new();
            files.insert(
                "/a.txt".to_string(),
                FileInfo::bare(FileId::from_u64(1), "a.txt", EntryKind::File),
            );
            let mut caps = Caps::read_only(SeekCaps::Random, WatchCaps::Ids);
            caps.write = WriteCaps::empty();
            Self {
                spec: MountSpec::new(BackendId::Local),
                caps,
                files,
            }
        }
    }

    #[async_trait]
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
            self.files
                .get(path.as_str())
                .cloned()
                .ok_or_else(|| Error::of(ErrorKind::NotFound))
        }

        async fn enumerate(
            &self,
            path: &VfsPath,
            _attrs: AttrSet,
            sink: &mut dyn Sink,
            cx: &Ctx,
        ) -> Result<(), Error> {
            cx.check()?;
            let rows: Vec<FileInfo> = self
                .files
                .values()
                .filter(|f| {
                    // 只列根下的条目
                    path.as_str() == "/" || f.name == "a.txt"
                })
                .cloned()
                .collect();
            let n = rows.len() as u64;
            sink.rows(rows);
            sink.done(Summary {
                entries: n,
                bytes: 0,
            });
            Ok(())
        }

        async fn open(
            &self,
            _path: &VfsPath,
            _mode: OpenMode,
            _cx: &Ctx,
        ) -> Result<Opening, Error> {
            Err(Error::of(ErrorKind::ReadOnly))
        }

        async fn stat_handle(
            &self,
            _handle: Handle,
            _attrs: AttrSet,
            _cx: &Ctx,
        ) -> Result<FileInfo, Error> {
            Err(Error::of(ErrorKind::NotSupported))
        }

        async fn close(&self, _handle: Handle) {}

        async fn mutate(&self, _op: MutateOp, _cx: &Ctx) -> Result<(), Error> {
            Err(Error::of(ErrorKind::ReadOnly))
        }
    }

    /// 收集 sink，验证"部分成功"能被如实记录。
    #[derive(Default)]
    struct Collect {
        rows: Vec<FileInfo>,
        done: Option<Summary>,
        failed: Option<Error>,
    }

    impl Sink for Collect {
        fn rows(&mut self, rows: Vec<FileInfo>) {
            self.rows.extend(rows);
        }
        fn progress(&mut self, _p: mojia_vfs_proto::Progress) {}
        fn done(&mut self, s: Summary) {
            self.done = Some(s);
        }
        fn fail(&mut self, e: Error) {
            self.failed = Some(e);
        }
    }

    #[tokio::test]
    async fn fake_backend_satisfies_the_contract() {
        let b = Fake::new();
        let cx = Ctx::new();

        assert_eq!(b.spec().backend, BackendId::Local);
        assert!(b.caps().write.is_empty());

        let info = b
            .query(&VfsPath::new("/a.txt").unwrap(), AttrSet::BASIC, &cx)
            .await
            .unwrap();
        assert_eq!(info.id, FileId::from_u64(1));
        assert_eq!(
            b.query(&VfsPath::new("/nope").unwrap(), AttrSet::BASIC, &cx)
                .await
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );

        let mut sink = Collect::default();
        b.enumerate(&VfsPath::root(), AttrSet::BASIC, &mut sink, &cx)
            .await
            .unwrap();
        assert_eq!(sink.rows.len(), 1);
        assert_eq!(sink.done.unwrap().entries, 1);
        assert!(sink.failed.is_none());
    }

    #[tokio::test]
    async fn cancel_reaches_the_backend() {
        let b = Fake::new();
        let cx = Ctx::new();
        cx.handle().cancel();
        assert_eq!(
            b.query(&VfsPath::new("/a.txt").unwrap(), AttrSet::BASIC, &cx)
                .await
                .unwrap_err()
                .kind,
            ErrorKind::Cancelled
        );
    }

    #[tokio::test]
    async fn unimplemented_capabilities_are_not_supported() {
        let b = Fake::new();
        let cx = Ctx::new();
        let plan = TransferPlan {
            items: vec![],
            mode: mojia_vfs_proto::TransferMode::Copy,
            on_conflict: mojia_vfs_proto::ConflictPolicy::Skip,
        };
        let mut sink = NullSink;
        assert_eq!(
            b.transfer(&plan, &mut sink, &cx).await.unwrap_err().kind,
            ErrorKind::NotSupported
        );
        assert_eq!(
            b.watch(
                &VfsPath::root(),
                false,
                std::sync::Arc::new(NullEvents),
                &cx
            )
            .await
            .unwrap_err()
            .kind,
            ErrorKind::NotSupported
        );
        assert_eq!(
            b.unwatch(&VfsPath::root()).await.unwrap_err().kind,
            ErrorKind::NotSupported
        );
    }

    #[tokio::test]
    async fn readonly_backend_refuses_to_open_for_writing() {
        let b = Fake::new();
        let err = b
            .open(
                &VfsPath::new("/a.txt").unwrap(),
                OpenMode::WRITE_TRUNCATE,
                &Ctx::new(),
            )
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::ReadOnly);
    }

    #[test]
    fn opening_carries_both_handle_and_fd() {
        // 编译期就够：`Opening` 必须同时有协议部分与真实 fd
        fn takes(o: Opening) -> (Opened, OwnedFd) {
            (o.opened, o.fd)
        }
        let _ = takes;
    }
}
