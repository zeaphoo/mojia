//! 能力（`Caps`）与句柄权限（`Rights`）。
//!
//! ## 为什么能力是显式的
//!
//! POSIX 的世界里"能不能做"是**试了才知道**（`ENOSYS` / `EPERM` / `EROFS` 各自解释）。
//! 跨后端时这套彻底崩掉：SMB 不支持符号链接、MTP 不支持随机读、DAV 不支持原子改名。
//! 如果不在挂载时就问清"你支持什么"，UI 只能长成"看起来都能点，点了逐个报错"
//! （`docs/25` §3 C6 规则 1、2）。
//!
//! 所以：**`Caps` 是唯一真源**，`Rights` 是它在单个句柄上的实际投影。
//!
//! ```text
//! Caps  : 这个挂载支不支持写 / seek / 监视 / 服务端复制 …（挂载时一次问清）
//! Perms : 这个条目允不允许写 / 删 / 改名 …（枚举时逐条给）
//! Rights: 这个已经打开的句柄实际能给什么 …（open 的返回值）
//! ```
//!
//! 三者都在，是因为它们回答的是不同问题：只读挂载（`Caps`）里仍可能有可写的条目（`Perms`），
//! 可写的条目也可能因为服务器锁而只给只读句柄（`Rights`）。

use std::time::Duration;

use bitflags::bitflags;
use serde::{Deserialize, Serialize};

use crate::attr::FileInfo;
use crate::flags::flags_serde;

bitflags! {
    /// 句柄**实际**权限。`open` 的返回值，不是请求。
    #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
    pub struct Rights: u32 {
        const READ = 1 << 0;
        const WRITE = 1 << 1;
        const SEEK = 1 << 2;
        const TRUNCATE = 1 << 3;
        const APPEND = 1 << 4;
    }
}

flags_serde!(Rights => u32);

bitflags! {
    /// `open` 的请求。**请求 ≠ 结果**：`Opened.rights` 才是真的。
    #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
    pub struct OpenMode: u32 {
        const READ = 1 << 0;
        const WRITE = 1 << 1;
        const CREATE = 1 << 2;
        const TRUNCATE = 1 << 3;
        const APPEND = 1 << 4;
        const EXCLUSIVE = 1 << 5;

        /// 只读打开（最常见的默认值）。
        const READ_ONLY = Self::READ.bits();
        /// `w` 的语义：写 + 创建 + 截断。
        const WRITE_TRUNCATE = Self::WRITE.bits() | Self::CREATE.bits() | Self::TRUNCATE.bits();
    }
}

flags_serde!(OpenMode => u32);

/// 句柄：**worker 分配的编号，不是客户端进程里的 fd**。
///
/// 数据 fd 在 `open` 时随 `SCM_RIGHTS` 单独送过来，客户端进程里拿到的号必然与 worker 的
/// 不同，所以协议里只能传编号。`close` 必须显式发：客户端 `close(fd)` 不会通知 worker，
/// 少了这条帧，worker 端就漏一条 fd。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Handle(u64);

impl Handle {
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    pub const fn raw(self) -> u64 {
        self.0
    }
}

/// `open` 的回答（fd 不在这里：它走 `SCM_RIGHTS`）。
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Opened {
    pub handle: Handle,
    pub rights: Rights,
    /// 打开那一刻的属性快照。省掉一次 `stat_handle`，也让"打开的是哪个文件"有据可查。
    pub info: FileInfo,
}

bitflags! {
    /// 写类操作。**逐项**，不是一个大 `bool`：SMB 能建能删但不能符号链接，
    /// 只给一个 `writable` 就得让 UI 去猜。
    #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
    pub struct WriteCaps: u16 {
        const CREATE = 1 << 0;
        const RENAME = 1 << 1;
        const DELETE = 1 << 2;
        const TRASH = 1 << 3;
        const SYMLINK = 1 << 4;
        /// 改名是原子的（`rename(2)` / SMB `MOVE`）。不原子时"先删后建"会丢文件。
        const ATOMIC_RENAME = 1 << 5;

        const ALL = Self::CREATE.bits() | Self::RENAME.bits() | Self::DELETE.bits()
            | Self::TRASH.bits() | Self::SYMLINK.bits() | Self::ATOMIC_RENAME.bits();
    }
}

flags_serde!(WriteCaps => u16);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeekCaps {
    /// 只能顺序读（MTP、某些 HTTP 流）。
    None,
    /// 能往前跳，不能回退。
    ForwardOnly,
    Random,
}

impl SeekCaps {
    pub fn can_seek(self) -> bool {
        !matches!(self, Self::None)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WatchCaps {
    None,
    /// 只能轮询，`n` 是**契约**：UI 必须按它刷新。
    Poll(Duration),
    /// 能给名字（inotify 溢出的降级形态）。
    Names,
    /// 能给 `FileId`——唯一能做"重命名后选中不丢"的档位。
    Ids,
}

impl WatchCaps {
    pub fn is_supported(self) -> bool {
        !matches!(self, Self::None)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
pub struct TransferCaps {
    /// 服务端复制（SMB `COPY`、DAV `COPY`）。false 时由 worker 读+写。
    pub server_side_copy: bool,
    pub server_side_move: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WritebackCaps {
    /// 不回写。`materialize` 之后只能"另存为 + 手动上传"。
    None,
    /// 能拿到版本标识（DAV `getetag` / SMB file id + write time / size + mtime）。
    DetectVersion,
    /// 判定不了远端是否变过 → 只允许显式上传，且上传前必须提示。
    ManualOnly,
}

bitflags! {
    #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
    pub struct LinkCaps: u8 {
        const SYMLINK = 1 << 0;
        const HARDLINK = 1 << 1;
        /// Windows/SMB 的 junction。
        const JUNCTION = 1 << 2;
    }
}

flags_serde!(LinkCaps => u8);

/// 后端的硬上限。`u64::MAX` 表示"不知道/不限制"——**不是**"限制是 2^64"。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct Limits {
    pub max_name_len: u64,
    pub max_path_len: u64,
    pub max_file_size: u64,
}

impl Limits {
    pub const UNKNOWN: Self = Self {
        max_name_len: u64::MAX,
        max_path_len: u64::MAX,
        max_file_size: u64::MAX,
    };

    pub fn name_len_known(&self) -> Option<u64> {
        (self.max_name_len != u64::MAX).then_some(self.max_name_len)
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self::UNKNOWN
    }
}

bitflags! {
    /// 这个挂载要哪种凭据。可组合（先密钥，失败再问密码）。
    #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
    pub struct AuthCaps: u8 {
        const NONE = 1 << 0;
        const PASSWORD = 1 << 1;
        const KEY = 1 << 2;
        const OAUTH = 1 << 3;
        const OTP = 1 << 4;
    }
}

flags_serde!(AuthCaps => u8);

/// 一个挂载的能力清单。**UI 的灰/隐全看它**。
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Caps {
    pub write: WriteCaps,
    pub seek: SeekCaps,
    pub append: bool,
    pub truncate: bool,
    pub watch: WatchCaps,
    pub transfer: TransferCaps,
    pub writeback: WritebackCaps,
    pub links: LinkCaps,
    pub limits: Limits,
    /// 建议并行度（枚举/上传）。`0` 视为 1：并行度是建议，不是契约。
    pub concurrency: u16,
    pub auth: AuthCaps,
}

impl Caps {
    /// 只读挂载：能看、能读，什么都不能改。
    pub fn read_only(seek: SeekCaps, watch: WatchCaps) -> Self {
        Self {
            write: WriteCaps::empty(),
            seek,
            append: false,
            truncate: false,
            watch,
            transfer: TransferCaps::default(),
            writeback: WritebackCaps::None,
            links: LinkCaps::empty(),
            limits: Limits::UNKNOWN,
            concurrency: 1,
            auth: AuthCaps::empty(),
        }
    }

    /// 有效并行度：`0` 当 1，避免调用方每次都要 `max(1)`。
    pub fn concurrency(&self) -> u16 {
        self.concurrency.max(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_mode_write_truncate_includes_create() {
        assert!(OpenMode::WRITE_TRUNCATE.contains(OpenMode::CREATE));
        assert!(OpenMode::WRITE_TRUNCATE.contains(OpenMode::TRUNCATE));
        assert!(!OpenMode::READ_ONLY.contains(OpenMode::WRITE));
    }

    #[test]
    fn rights_are_not_requested_mode() {
        // 请求读写、只拿到只读：这是合法回答（服务器锁），协议必须能表达
        let requested = OpenMode::READ | OpenMode::WRITE;
        let got = Rights::READ;
        assert!(requested.contains(OpenMode::WRITE));
        assert!(!got.contains(Rights::WRITE));
    }

    #[test]
    fn read_only_caps_forbid_every_write() {
        let caps = Caps::read_only(SeekCaps::Random, WatchCaps::Ids);
        assert!(caps.write.is_empty());
        assert!(!caps.append && !caps.truncate);
        assert_eq!(caps.writeback, WritebackCaps::None);
        assert!(caps.seek.can_seek());
        assert!(caps.watch.is_supported());
    }

    #[test]
    fn concurrency_zero_means_one() {
        let mut caps = Caps::read_only(SeekCaps::Random, WatchCaps::None);
        caps.concurrency = 0;
        assert_eq!(caps.concurrency(), 1);
    }

    #[test]
    fn unknown_limits_are_explicit() {
        assert_eq!(Limits::default(), Limits::UNKNOWN);
        assert_eq!(Limits::default().name_len_known(), None);
        let known = Limits {
            max_name_len: 255,
            ..Limits::UNKNOWN
        };
        assert_eq!(known.name_len_known(), Some(255));
    }

    #[test]
    fn flags_ignore_unknown_bits_on_the_wire() {
        let v = serde_json::to_string(&WriteCaps::ALL).unwrap();
        assert_eq!(v, WriteCaps::ALL.bits().to_string());
        let parsed: WriteCaps = serde_json::from_str(&format!("{}", 0xffffu32)).unwrap();
        assert_eq!(parsed, WriteCaps::ALL);
    }

    #[test]
    fn watch_caps_poll_carries_its_interval() {
        let w = WatchCaps::Poll(Duration::from_secs(5));
        let j = serde_json::to_string(&w).unwrap();
        assert_eq!(serde_json::from_str::<WatchCaps>(&j).unwrap(), w);
    }
}
