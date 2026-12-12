//! 数据面帧：11 字节定长头 + CBOR body（+ 可选的 `SCM_RIGHTS` fd）。
//!
//! ```text
//! +--------+--------+--------+----------+------------------+
//! | len u32| kind u8| req u32| flags u16| body (len 字节)  |
//! +--------+--------+--------+----------+------------------+
//!          len 只是 body 的长度；整帧 = 11 + len
//! ```
//!
//! ## 几个刻意的选择
//!
//! - **不用 GVariant**：那是 GIO 的世界，我们要能脱离 GLib 独立存在。
//! - **CBOR 而不是 JSON**：枚举一次 512 行，`FileInfo` 是定形的结构体，CBOR 比 JSON 小
//!   一半、不用手写 `serde_json::Value` 转换；而控制面（挂载表/凭据，一次几条）用
//!   行分隔 JSON，便于 `socat`/`jq` 直接调试——两条通道的格式故意不同。
//! - **`len` 只是 body**：早期设计把"整帧长度"写进头里，于是"读头 → 算长度 → 再读"要
//!   两轮加减；现在 `11 + len` 一步到位，且 1 MiB 上限可以在**分配之前**检查。
//! - **fd 不进 body**：`Opened` 的 body 里只有 `handle`/`rights`/`info`，数据 fd 走
//!   `SCM_RIGHTS` 附带在同一个 `sendmsg` 上（≤4 个）。把 fd 塞进 CBOR 是不可能的，
//!   塞进整数再在对面"猜"更是错的——fd 是内核对象，只能由内核转交。
//! - **未知 `flags` 必须忽略**：前向兼容。老客户端读到新 flag 时唯一正确的反应是
//!   "不认识，当没有"，而不是让整条连接挂掉。
//!
//! ## 帧与消息
//!
//! [`Message`] 是枚举，`kind` 由变体决定（[`Message::kind`]），所以线上不会出现
//! "kind 说 Query、body 是 Rows"这种自相矛盾的帧。

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::attr::{AttrSet, FileInfo};
use crate::caps::{Caps, Handle, OpenMode, Opened};
use crate::error::Error;
use crate::event::{Event, Progress, Summary};
use crate::id::MountId;
use crate::path::VfsPath;
use crate::spec::MountSpec;
use crate::transfer::{ConflictPolicy, TransferItem, TransferPlan, TransferReport};

/// 单帧 body 上限。超过就拆帧（`Rows` 本来就可以多帧）。
pub const MAX_FRAME: usize = 1 << 20;

/// 头部长度：`len u32` + `kind u8` + `req u32` + `flags u16`。
pub const HEADER_LEN: usize = 11;

/// 请求编号。`0` 表示**不是回答任何人**（事件、心跳、主动推送）。
#[derive(
    Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct ReqId(u32);

impl ReqId {
    /// 主动帧（事件/心跳）用的编号。
    pub const NONE: Self = Self(0);

    pub const fn new(raw: u32) -> Self {
        Self(raw)
    }

    pub const fn raw(self) -> u32 {
        self.0
    }

    pub fn is_none(self) -> bool {
        self.0 == 0
    }
}

/// 帧类型。`kind` 字节就是它的判别值——**不要重排**，线上格式会变。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
#[repr(u8)]
pub enum Kind {
    Hello = 1,
    HelloReply = 2,
    Query = 3,
    QueryReply = 4,
    Enumerate = 5,
    Rows = 6,
    End = 7,
    Fail = 8,
    Open = 9,
    Opened = 10,
    StatHandle = 11,
    Close = 12,
    Mutate = 13,
    Transfer = 14,
    Progress = 15,
    Done = 16,
    Watch = 17,
    Unwatch = 18,
    Event = 19,
    Cancel = 20,
    Ping = 21,
    Pong = 22,
    ConflictAsk = 23,
    ConflictAnswer = 24,
}

impl Kind {
    pub fn from_u8(b: u8) -> Result<Self, WireError> {
        Ok(match b {
            1 => Self::Hello,
            2 => Self::HelloReply,
            3 => Self::Query,
            4 => Self::QueryReply,
            5 => Self::Enumerate,
            6 => Self::Rows,
            7 => Self::End,
            8 => Self::Fail,
            9 => Self::Open,
            10 => Self::Opened,
            11 => Self::StatHandle,
            12 => Self::Close,
            13 => Self::Mutate,
            14 => Self::Transfer,
            15 => Self::Progress,
            16 => Self::Done,
            17 => Self::Watch,
            18 => Self::Unwatch,
            19 => Self::Event,
            20 => Self::Cancel,
            21 => Self::Ping,
            22 => Self::Pong,
            23 => Self::ConflictAsk,
            24 => Self::ConflictAnswer,
            other => return Err(WireError::UnknownKind(other)),
        })
    }
}

/// 变更操作。`rename` 单独一条（不是"移动"的特例）：它**改变地址**，且常需原子性。
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum MutateOp {
    Mkdir {
        path: VfsPath,
    },
    Rename {
        from: VfsPath,
        to: VfsPath,
    },
    Delete {
        path: VfsPath,
    },
    Trash {
        paths: Vec<VfsPath>,
    },
    Symlink {
        /// 链接内容，原样写（可能是相对路径）。
        target: String,
        path: VfsPath,
    },
}

/// 一条消息。方向的约定写在每个变体的注释里。
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Message {
    // ── 握手 ──
    /// C→S：我支持到第几版协议。
    Hello {
        proto: u16,
    },
    /// S→C：这是哪个挂载、能力如何。**能力在枚举之前就到手**，
    /// 所以 UI 打开目录前就知道"这里不能改名"（`docs/25` §5.4）。
    HelloReply {
        proto: u16,
        mount: MountId,
        spec: MountSpec,
        caps: Caps,
    },

    // ── 读 ──
    Query {
        path: VfsPath,
        attrs: AttrSet,
    },
    QueryReply {
        info: FileInfo,
    },
    Enumerate {
        path: VfsPath,
        attrs: AttrSet,
    },
    /// S→C：一批行。可多帧；`End` 之前都算还没完。
    Rows {
        rows: Vec<FileInfo>,
    },
    /// S→C：正常结束。**先 `End` 后断开**，不要用 EOF 当结束信号
    /// （半关闭和"传输错误"在 socket 上分不开）。
    End {
        summary: Summary,
    },
    /// S→C：出错。已经投递的 `Rows` 依然有效。
    Fail {
        error: Error,
    },

    // ── 句柄 I/O ──
    Open {
        path: VfsPath,
        mode: OpenMode,
    },
    /// S→C：句柄 + 实际权限；数据 fd 在同一个 `sendmsg` 的 `SCM_RIGHTS` 里。
    Opened {
        opened: Opened,
    },
    StatHandle {
        handle: Handle,
        attrs: AttrSet,
    },
    /// 双向：客户端关句柄；worker 也用它告知"这个句柄没了"。
    Close {
        handle: Handle,
    },

    // ── 变更 ──
    Mutate {
        op: MutateOp,
    },
    Transfer {
        plan: TransferPlan,
    },
    /// S→C：进度（长操作必须有，`docs/25` §3 C6 规则 5）。
    Progress {
        progress: Progress,
    },
    /// S→C：传输结束，逐条结果。
    Done {
        report: TransferReport,
    },
    /// S→C：`ConflictPolicy::Ask` 的一问一答（见 [`ConflictPolicy::Ask`]）。
    ConflictAsk {
        item: TransferItem,
    },
    /// C→S：用户对上面那一问的回答。
    ConflictAnswer {
        policy: ConflictPolicy,
    },

    // ── 监视 ──
    Watch {
        path: VfsPath,
        /// 是否递归监视整棵子树。
        recursive: bool,
    },
    Unwatch {
        path: VfsPath,
    },
    /// S→C：变更事件（`req` 为 [`ReqId::NONE`]）。
    Event {
        event: Event,
    },

    // ── 横切 ──
    /// 取消某个在飞的请求。取消后**不留半成品**（暂存文件必须清理）。
    Cancel {
        target: ReqId,
    },
    Ping {
        nonce: u64,
    },
    Pong {
        nonce: u64,
    },
}

impl Message {
    pub fn kind(&self) -> Kind {
        match self {
            Self::Hello { .. } => Kind::Hello,
            Self::HelloReply { .. } => Kind::HelloReply,
            Self::Query { .. } => Kind::Query,
            Self::QueryReply { .. } => Kind::QueryReply,
            Self::Enumerate { .. } => Kind::Enumerate,
            Self::Rows { .. } => Kind::Rows,
            Self::End { .. } => Kind::End,
            Self::Fail { .. } => Kind::Fail,
            Self::Open { .. } => Kind::Open,
            Self::Opened { .. } => Kind::Opened,
            Self::StatHandle { .. } => Kind::StatHandle,
            Self::Close { .. } => Kind::Close,
            Self::Mutate { .. } => Kind::Mutate,
            Self::Transfer { .. } => Kind::Transfer,
            Self::Progress { .. } => Kind::Progress,
            Self::Done { .. } => Kind::Done,
            Self::ConflictAsk { .. } => Kind::ConflictAsk,
            Self::ConflictAnswer { .. } => Kind::ConflictAnswer,
            Self::Watch { .. } => Kind::Watch,
            Self::Unwatch { .. } => Kind::Unwatch,
            Self::Event { .. } => Kind::Event,
            Self::Cancel { .. } => Kind::Cancel,
            Self::Ping { .. } => Kind::Ping,
            Self::Pong { .. } => Kind::Pong,
        }
    }

    /// 这条消息是不是"回答"（`req` 必须非零）。
    pub fn is_reply(&self) -> bool {
        matches!(
            self,
            Self::HelloReply { .. }
                | Self::QueryReply { .. }
                | Self::Rows { .. }
                | Self::End { .. }
                | Self::Fail { .. }
                | Self::Opened { .. }
                | Self::Progress { .. }
                | Self::Done { .. }
                | Self::ConflictAsk { .. }
                | Self::Pong { .. }
        )
    }
}

/// 一帧：`req` 关联请求与回答，`flags` 预留（未知位必须忽略）。
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Frame {
    pub req: ReqId,
    pub flags: u16,
    pub message: Message,
}

/// 保留位；目前一个都没定义。读到非零值就**原样带着**，别报错。
pub mod flags {
    pub const NONE: u16 = 0;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WireError {
    /// 帧头说 `len` 超过 [`MAX_FRAME`]。在分配之前就拒。
    TooLarge {
        len: u32,
    },
    UnknownKind(u8),
    /// body 不是这条消息的合法 CBOR。
    BadBody(String),
}

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge { len } => {
                write!(f, "帧太大：{len} 字节 > {MAX_FRAME}")
            }
            Self::UnknownKind(k) => write!(f, "未知帧类型 {k}"),
            Self::BadBody(e) => write!(f, "帧体解不开：{e}"),
        }
    }
}

impl std::error::Error for WireError {}

impl Frame {
    pub fn new(req: ReqId, message: Message) -> Self {
        Self {
            req,
            flags: flags::NONE,
            message,
        }
    }

    /// 编码成完整一帧（头 + body）。body 超过 [`MAX_FRAME`] 时报错——
    /// 调用方负责拆（`Rows` 分批），**不要**让编解码层偷偷拆，那样接收端看到的
    /// 就不是它请求的那一条消息了。
    pub fn encode(&self) -> Result<Vec<u8>, WireError> {
        let mut body = Vec::new();
        ciborium::ser::into_writer(&self.message, &mut body)
            .map_err(|e| WireError::BadBody(e.to_string()))?;
        if body.len() > MAX_FRAME {
            return Err(WireError::TooLarge {
                len: body.len() as u32,
            });
        }
        let mut out = Vec::with_capacity(HEADER_LEN + body.len());
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.push(self.message.kind() as u8);
        out.extend_from_slice(&self.req.raw().to_le_bytes());
        out.extend_from_slice(&self.flags.to_le_bytes());
        out.extend_from_slice(&body);
        Ok(out)
    }

    /// 从缓冲区解一帧。
    ///
    /// - `Ok(None)`：**还不够**（半个头、或 body 没到齐）。调用方继续读，不要当错误。
    /// - `Ok(Some((frame, consumed)))`：成功，`consumed` 是吃掉的字节数，
    ///   缓冲区里可能还有下一帧。
    pub fn decode(buf: &[u8]) -> Result<Option<(Self, usize)>, WireError> {
        if buf.len() < HEADER_LEN {
            return Ok(None);
        }
        let len = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
        if len as usize > MAX_FRAME {
            return Err(WireError::TooLarge { len });
        }
        let kind = Kind::from_u8(buf[4])?;
        let req = ReqId::new(u32::from_le_bytes([buf[5], buf[6], buf[7], buf[8]]));
        let fl = u16::from_le_bytes([buf[9], buf[10]]);
        let total = HEADER_LEN + len as usize;
        if buf.len() < total {
            return Ok(None);
        }
        let body = &buf[HEADER_LEN..total];
        let message: Message = ciborium::de::from_reader(body)
            .map_err(|e: ciborium::de::Error<std::io::Error>| WireError::BadBody(e.to_string()))?;
        // kind 字节与 body 必须一致：不一致说明对端编码器坏了，早报早好
        if message.kind() != kind {
            return Err(WireError::BadBody(format!(
                "kind 字节是 {kind:?}，body 却是 {:?}",
                message.kind()
            )));
        }
        Ok(Some((
            Self {
                req,
                flags: fl,
                message,
            },
            total,
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attr::{EntryKind, Perms};
    use crate::caps::{Rights, SeekCaps, WatchCaps, WriteCaps};
    use crate::error::ErrorKind;
    use crate::event::Summary;
    use crate::id::FileId;
    use crate::path::Location;
    use crate::transfer::{TransferMode, TransferOutcome};

    fn p(s: &str) -> VfsPath {
        VfsPath::new(s).unwrap()
    }

    fn caps() -> Caps {
        let mut c = Caps::read_only(SeekCaps::Random, WatchCaps::Ids);
        c.write = WriteCaps::CREATE | WriteCaps::RENAME;
        c
    }

    fn info() -> FileInfo {
        FileInfo {
            id: FileId::from_u64(7),
            name: "a.txt".into(),
            kind: EntryKind::File,
            size: Some(12),
            mtime: Some(crate::attr::Timestamp::new(1_700_000_000, 1)),
            content_type: Some("text/plain".into()),
            icon: None,
            perms: Perms::READ | Perms::WRITE,
            target: None,
            mode: None,
            owner: None,
            group: None,
        }
    }

    /// 每种消息都要能原样回来——这是协议层唯一的硬要求。
    fn all_messages() -> Vec<Message> {
        let loc = Location::new(MountId::from_raw(1), p("/a"));
        vec![
            Message::Hello { proto: 1 },
            Message::HelloReply {
                proto: 1,
                mount: MountId::from_raw(3),
                spec: MountSpec::new(crate::BackendId::Sftp).with("host", "nas"),
                caps: caps(),
            },
            Message::Query {
                path: p("/a"),
                attrs: AttrSet::BASIC,
            },
            Message::QueryReply { info: info() },
            Message::Enumerate {
                path: p("/"),
                attrs: AttrSet::ALL,
            },
            Message::Rows {
                rows: vec![info(), info()],
            },
            Message::End {
                summary: Summary {
                    entries: 2,
                    bytes: 24,
                },
            },
            Message::Fail {
                error: Error::new(ErrorKind::PermissionDenied, "EACCES"),
            },
            Message::Open {
                path: p("/a"),
                mode: OpenMode::WRITE_TRUNCATE,
            },
            Message::Opened {
                opened: Opened {
                    handle: Handle::new(9),
                    rights: Rights::READ | Rights::WRITE,
                    info: info(),
                },
            },
            Message::StatHandle {
                handle: Handle::new(9),
                attrs: AttrSet::BASIC,
            },
            Message::Close {
                handle: Handle::new(9),
            },
            Message::Mutate {
                op: MutateOp::Rename {
                    from: p("/a"),
                    to: p("/b"),
                },
            },
            Message::Mutate {
                op: MutateOp::Trash {
                    paths: vec![p("/a"), p("/b")],
                },
            },
            Message::Transfer {
                plan: TransferPlan {
                    items: vec![TransferItem {
                        from: loc.clone(),
                        to: loc.clone(),
                    }],
                    mode: TransferMode::Copy,
                    on_conflict: ConflictPolicy::Rename,
                },
            },
            Message::Progress {
                progress: Progress {
                    done: 3,
                    total: Some(10),
                    current: Some(p("/a/b")),
                },
            },
            Message::Done {
                report: TransferReport {
                    items: vec![TransferOutcome::Done {
                        to: loc.clone(),
                        bytes: 1,
                    }],
                },
            },
            Message::ConflictAsk {
                item: TransferItem {
                    from: loc.clone(),
                    to: loc,
                },
            },
            Message::ConflictAnswer {
                policy: ConflictPolicy::Overwrite,
            },
            Message::Watch {
                path: p("/"),
                recursive: true,
            },
            Message::Unwatch { path: p("/") },
            Message::Event {
                event: Event::Renamed {
                    from: FileId::from_u64(1),
                    from_path: p("/a"),
                    to: FileId::from_u64(1),
                    to_path: p("/b"),
                },
            },
            Message::Cancel {
                target: ReqId::new(4),
            },
            Message::Ping { nonce: 42 },
            Message::Pong { nonce: 42 },
        ]
    }

    #[test]
    fn every_message_roundtrips() {
        for msg in all_messages() {
            let frame = Frame::new(ReqId::new(7), msg.clone());
            let bytes = frame.encode().unwrap();
            assert_eq!(
                &bytes[..4],
                &((bytes.len() - HEADER_LEN) as u32).to_le_bytes()
            );
            assert_eq!(bytes[4], msg.kind() as u8);
            let (back, used) = Frame::decode(&bytes).unwrap().expect("整帧该能解");
            assert_eq!(used, bytes.len());
            assert_eq!(back, frame, "{msg:?} 没能原样回来");
        }
    }

    #[test]
    fn partial_input_is_not_an_error() {
        let bytes = Frame::new(ReqId::NONE, Message::Ping { nonce: 1 })
            .encode()
            .unwrap();
        for cut in 0..bytes.len() {
            assert_eq!(Frame::decode(&bytes[..cut]).unwrap(), None, "cut={cut}");
        }
        assert!(Frame::decode(&bytes).unwrap().is_some());
    }

    #[test]
    fn stream_with_two_frames_reports_consumed() {
        let a = Frame::new(ReqId::new(1), Message::Ping { nonce: 1 })
            .encode()
            .unwrap();
        let b = Frame::new(ReqId::new(2), Message::Pong { nonce: 1 })
            .encode()
            .unwrap();
        let mut buf = a.clone();
        buf.extend_from_slice(&b);
        let (first, used) = Frame::decode(&buf).unwrap().unwrap();
        assert_eq!(used, a.len());
        assert_eq!(first.req, ReqId::new(1));
        let (second, used2) = Frame::decode(&buf[used..]).unwrap().unwrap();
        assert_eq!(used2, b.len());
        assert_eq!(second.req, ReqId::new(2));
    }

    #[test]
    fn oversize_is_rejected_before_reading() {
        // 只给头，body 一字节都没到：也必须立刻报太大，而不是等 1 GiB 到齐
        let mut head = vec![0u8; HEADER_LEN];
        head[..4].copy_from_slice(&(MAX_FRAME as u32 + 1).to_le_bytes());
        head[4] = Kind::Rows as u8;
        assert_eq!(
            Frame::decode(&head),
            Err(WireError::TooLarge {
                len: MAX_FRAME as u32 + 1
            })
        );
    }

    #[test]
    fn unknown_kind_byte_is_rejected() {
        let mut head = vec![0u8; HEADER_LEN];
        head[4] = 200;
        assert_eq!(Frame::decode(&head), Err(WireError::UnknownKind(200)));
    }

    #[test]
    fn kind_must_match_body() {
        let bytes = Frame::new(ReqId::NONE, Message::Ping { nonce: 1 })
            .encode()
            .unwrap();
        let mut broken = bytes.clone();
        broken[4] = Kind::Pong as u8;
        assert!(matches!(Frame::decode(&broken), Err(WireError::BadBody(_))));
    }

    #[test]
    fn garbage_body_is_a_wire_error() {
        let mut buf = vec![0u8; HEADER_LEN];
        buf[..4].copy_from_slice(&4u32.to_le_bytes());
        buf[4] = Kind::Ping as u8;
        buf.extend_from_slice(b"\xff\xff\xff\xff");
        assert!(matches!(Frame::decode(&buf), Err(WireError::BadBody(_))));
    }

    #[test]
    fn flags_are_carried_verbatim() {
        // 未知 flag 不许报错，也不许丢
        let mut frame = Frame::new(ReqId::NONE, Message::Ping { nonce: 1 });
        frame.flags = 0x8000;
        let bytes = frame.encode().unwrap();
        assert_eq!(Frame::decode(&bytes).unwrap().unwrap().0.flags, 0x8000);
    }

    #[test]
    fn req_id_zero_means_unsolicited() {
        assert!(ReqId::NONE.is_none());
        assert!(!ReqId::new(1).is_none());
        assert!(!Message::Event {
            event: Event::Invalid
        }
        .is_reply());
        assert!(Message::Rows { rows: vec![] }.is_reply());
    }
}
