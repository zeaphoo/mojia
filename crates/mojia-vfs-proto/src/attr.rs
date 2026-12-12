//! 条目属性：`AttrSet`（要什么）、`FileInfo`（给什么）、`Timestamp`。
//!
//! ## 属性是按需的，不是"一个结构体装全部"
//!
//! `docs/20` 实测：逐行去查昂贵属性（内容探测、图标、权限）让 2 万个本地文件慢约 3 倍。
//! 所以枚举时只请求 [`AttrSet::BASIC`]（廉价属性），要更多信息就二次 `query`。
//! 缺的属性留 `None`——**不许用 0 / 空串冒充**（那会让 UI 把"不知道"显示成"是 0 字节"）。

use bitflags::bitflags;
use serde::{Deserialize, Serialize};

use crate::flags::flags_serde;

bitflags! {
    /// 请求哪些属性。`name` 不在里面：枚举的每一行**必然**有名字（否则它没法被寻址）。
    #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
    pub struct AttrSet: u16 {
        /// 稳定身份。几乎总要，但要允许"只想知道名字"的极简枚举。
        const ID = 1 << 0;
        const SIZE = 1 << 1;
        const MTIME = 1 << 2;
        const KIND = 1 << 3;
        /// 条目级权限（能不能写/删/改名），不是 POSIX mode。
        const PERMS = 1 << 4;
        /// MIME。拿不到就不填，由调用方按扩展名兜底（`docs/20` §3.4）。
        const CONTENT_TYPE = 1 << 5;
        /// 主题图标名（`folder`、`text-x-generic` …）。后端可以不给，UI 会自己猜。
        const ICON = 1 << 6;
        /// 符号链接指向的原始字符串（可能是相对路径，所以不是 `VfsPath`）。
        const SYMLINK_TARGET = 1 << 7;
        /// `unix::mode` 的权限位（`0o755` 这种）。详情面板要它。
        const MODE = 1 << 8;
        /// 属主/属组名。要查 passwd/group，所以单独一位、**不在** `BASIC` 里。
        const OWNER = 1 << 9;

        /// 枚举时请求的廉价集合。**新增昂贵属性时不要往这里加**。
        const BASIC = Self::ID.bits() | Self::SIZE.bits() | Self::MTIME.bits()
            | Self::KIND.bits() | Self::PERMS.bits();

        const ALL = Self::ID.bits() | Self::SIZE.bits() | Self::MTIME.bits()
            | Self::KIND.bits() | Self::PERMS.bits() | Self::CONTENT_TYPE.bits()
            | Self::ICON.bits() | Self::SYMLINK_TARGET.bits() | Self::MODE.bits()
            | Self::OWNER.bits();
    }
}

flags_serde!(AttrSet => u16);

/// 条目类型。只有四类：文件管理器的 UI 只需要区分"能进去"和"不能进去"。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    Dir,
    File,
    Symlink,
    /// socket / fifo / 设备 / 后端说不清的类型。
    Other,
}

impl EntryKind {
    pub fn is_dir(self) -> bool {
        matches!(self, Self::Dir)
    }
}

bitflags! {
    /// 条目级权限：**"我现在能不能对它做这件事"**，由后端结合挂载能力与服务器 ACL 给出。
    ///
    /// 与 [`crate::Caps`] 的分工：`Caps` 说"这个挂载支不支持这个动作"，
    /// `Perms` 说"这一个条目允不允许"。两者都真，UI 才让点。
    #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
    pub struct Perms: u8 {
        const READ = 1 << 0;
        const WRITE = 1 << 1;
        const DELETE = 1 << 2;
        const RENAME = 1 << 3;
        const TRASH = 1 << 4;

        const ALL = Self::READ.bits() | Self::WRITE.bits() | Self::DELETE.bits()
            | Self::RENAME.bits() | Self::TRASH.bits();
    }
}

flags_serde!(Perms => u8);

/// 时间戳：`SystemTime` 的线格式（serde 没有现成实现，且要能存进 CBOR）。
///
/// 保留纳秒，因为 `writeback = DetectVersion` 要用 `size + mtime` 判断"远端变过没有"，
/// 秒级精度在快速保存时会漏判。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
pub struct Timestamp {
    /// Unix 纪元起的秒（可为负：1970 之前的文件确实存在）。
    pub secs: i64,
    /// 0..1e9
    pub nanos: u32,
}

impl Timestamp {
    pub const UNIX_EPOCH: Self = Self { secs: 0, nanos: 0 };

    pub fn new(secs: i64, nanos: u32) -> Self {
        Self { secs, nanos }
    }

    pub fn from_system_time(t: std::time::SystemTime) -> Self {
        match t.duration_since(std::time::SystemTime::UNIX_EPOCH) {
            Ok(d) => Self {
                secs: d.as_secs() as i64,
                nanos: d.subsec_nanos(),
            },
            Err(e) => {
                let d = e.duration();
                // 负时间：把纳秒借位成"下一个整秒"，保证 (secs, nanos) 的唯一表示
                if d.subsec_nanos() == 0 {
                    Self {
                        secs: -(d.as_secs() as i64),
                        nanos: 0,
                    }
                } else {
                    Self {
                        secs: -(d.as_secs() as i64) - 1,
                        nanos: 1_000_000_000 - d.subsec_nanos(),
                    }
                }
            }
        }
    }

    pub fn to_system_time(self) -> std::time::SystemTime {
        let base = std::time::SystemTime::UNIX_EPOCH;
        if self.secs >= 0 {
            base + std::time::Duration::new(self.secs as u64, self.nanos)
        } else {
            // 负数秒 + 非零纳秒是**小数**（-1 + 0.999999999 = -1ns），
            // 不是"再往前一秒"——直接 base - Duration::new(1, 999999999) 会多减一秒。
            base - std::time::Duration::from_secs(self.secs.unsigned_abs())
                + std::time::Duration::from_nanos(self.nanos as u64)
        }
    }
}

/// 一行结果：枚举给的一行，或 `query` 的一个回答。
///
/// 字段全部按请求的 `AttrSet` 填；**没请求/拿不到的都是 `None`**。
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct FileInfo {
    /// 稳定身份（mount 内唯一）。即使没请求 `AttrSet::ID`，这个字段也必须在：
    /// 没有身份的条目在 UI 里等于"每次刷新都换一个对象"。
    pub id: crate::FileId,
    pub name: String,
    pub kind: EntryKind,
    pub size: Option<u64>,
    pub mtime: Option<Timestamp>,
    pub content_type: Option<String>,
    pub icon: Option<String>,
    pub perms: Perms,
    /// 符号链接的原始目标（可能相对、可能越界，所以不解析成 `VfsPath`）。
    pub target: Option<String>,
    /// `unix::mode` 的权限位（只请求了 [`AttrSet::MODE`] 时才有）。
    pub mode: Option<u32>,
    /// 属主名（只请求了 [`AttrSet::OWNER`] 时才有）。
    pub owner: Option<String>,
    /// 属组名。
    pub group: Option<String>,
}

impl FileInfo {
    /// 只带身份与名字的最小条目（测试与"只想知道有什么"的场景）。
    pub fn bare(id: crate::FileId, name: impl Into<String>, kind: EntryKind) -> Self {
        Self {
            id,
            name: name.into(),
            kind,
            size: None,
            mtime: None,
            content_type: None,
            icon: None,
            perms: Perms::empty(),
            target: None,
            mode: None,
            owner: None,
            group: None,
        }
    }

    pub fn is_dir(&self) -> bool {
        self.kind.is_dir()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FileId;
    use std::time::{Duration, SystemTime};

    #[test]
    fn basic_excludes_expensive_attrs() {
        assert!(AttrSet::BASIC.contains(AttrSet::SIZE));
        assert!(AttrSet::BASIC.contains(AttrSet::PERMS));
        assert!(!AttrSet::BASIC.contains(AttrSet::CONTENT_TYPE));
        assert!(!AttrSet::BASIC.contains(AttrSet::ICON));
        assert!(AttrSet::ALL.contains(AttrSet::BASIC));
    }

    #[test]
    fn attrsets_serialize_as_one_integer() {
        let bits = serde_json::to_string(&AttrSet::BASIC).unwrap();
        assert_eq!(bits, AttrSet::BASIC.bits().to_string());
        // 未知位被丢掉，不报错（前向兼容）
        let wider: AttrSet =
            serde_json::from_str(&(AttrSet::ALL.bits() as u64 | 0x8000).to_string()).unwrap();
        assert_eq!(wider, AttrSet::ALL);
    }

    #[test]
    fn timestamp_roundtrips_system_time() {
        for t in [
            SystemTime::UNIX_EPOCH,
            SystemTime::UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_789),
            // 1970 之前
            SystemTime::UNIX_EPOCH - Duration::new(86_400, 0),
            SystemTime::UNIX_EPOCH - Duration::new(0, 1),
        ] {
            let ts = Timestamp::from_system_time(t);
            assert_eq!(ts.to_system_time(), t, "{ts:?}");
        }
    }

    #[test]
    fn negative_timestamps_are_canonical() {
        let a = Timestamp::from_system_time(SystemTime::UNIX_EPOCH - Duration::new(1, 0));
        assert_eq!(a, Timestamp::new(-1, 0));
        let b = Timestamp::from_system_time(SystemTime::UNIX_EPOCH - Duration::new(0, 500_000_000));
        assert_eq!(b, Timestamp::new(-1, 500_000_000));
    }

    #[test]
    fn bare_info_has_no_guessed_values() {
        let i = FileInfo::bare(FileId::from_u64(1), "a.txt", EntryKind::File);
        assert_eq!(i.size, None);
        assert_eq!(i.mtime, None);
        assert_eq!(i.perms, Perms::empty());
        assert!(!i.is_dir());
    }
}
