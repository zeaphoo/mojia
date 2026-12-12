//! mojia-vfs 的协议层：**类型与线格式，没有 I/O**。
//!
//! `docs/25` §8.1 的五层里最底下这一层：
//!
//! ```text
//! mojia-vfs-proto     ← 这里：纯类型 + 编解码
//!   ├── mojia-vfs          客户端（薄）：协议 + 连接 + 事件对账
//!   ├── mojia-vfs-backend  后端 trait + worker 骨架
//!   ├── mojia-vfsd         权威：挂载表 / 凭据 / 生命周期
//!   └── mojia-vfsd-*       各后端 worker（local / sftp / smb …）
//! ```
//!
//! ## 为什么单独一个 crate
//!
//! 因为**同一份类型要被四个进程角色同时用**。放进客户端里，worker 就得依赖客户端
//! （于是 worker 拖进 socket/事件对账/批量投递），放进 worker 里客户端就要依赖后端。
//! 单独一层之后依赖是一棵树，而且这一层没有 `tokio`、没有 `std::fs`、没有 GTK，
//! 所以能被 FUSE 桥、测试、甚至未来的非 Rust 工具复用。
//!
//! 验收就一条 `grep`（同 `docs/21` §4.1 的做法）：
//!
//! ```bash
//! grep -rn 'std::fs\|std::net\|tokio::\|gtk::\|gio::\|glib::' crates/mojia-vfs-proto/src \
//!   | grep -v ':[0-9]\+:[[:space:]]*//'   # 必须为空（注释里提到不算）
//! ```
//!
//! ## 名字的含义
//!
//! - **地址**是 `(mount, path)`，不是 URI（[`Location`]、[`Address`]）；
//! - **身份**是 `FileId`，改名不变（[`FileId`]）；
//! - **能力**是 `Caps`，唯一真源（[`Caps`]）；
//! - **权限**分三层：挂载 `Caps` / 条目 `Perms` / 句柄 `Rights`；
//! - **错误**是 18 类闭集（[`ErrorKind`]）；
//! - **句柄**是 worker 分配的编号 + 一条数据 fd，不是路径（[`Handle`]）。

pub mod attr;
pub mod caps;
pub mod control;
pub mod error;
pub mod event;
mod flags;
pub mod id;
pub mod path;
pub mod sink;
pub mod spec;
pub mod transfer;
pub mod wire;

pub use attr::{AttrSet, EntryKind, FileInfo, Perms, Timestamp};
pub use caps::{
    AuthCaps, Caps, Handle, Limits, LinkCaps, OpenMode, Opened, Rights, SeekCaps, TransferCaps,
    WatchCaps, WriteCaps, WritebackCaps,
};
pub use control::{ControlBody, ControlFrame, MountEntry};
pub use error::{Error, ErrorKind};
pub use event::{Event, Progress, Summary};
pub use id::{BackendId, FileId, MountId};
pub use path::{Location, PathError, VfsPath};
pub use sink::{NullSink, Sink};
pub use spec::{Address, MountSpec, UriError};
pub use transfer::{
    ConflictPolicy, TransferItem, TransferMode, TransferOutcome, TransferPlan, TransferReport,
};
pub use wire::{Frame, Kind, Message, MutateOp, ReqId, WireError, MAX_FRAME};

/// 数据面协议版本。**只增不改语义**：改了就抬版本，老 worker 会用 `Hello`
/// 回一条 `Fail(NotSupported)`，而不是把新字段当垃圾解析。
pub const PROTO_VERSION: u16 = 1;
