//! 三种身份，别混用。
//!
//! - [`MountId`]：**会话内**的挂载编号，不持久化——持久化的是 [`MountSpec`]。
//!   它只是"这一次运行里的第几个挂载"，所以可以进 `HashMap`、可以进 socket 名，
//!   但**不能写进书签/历史**（下次启动就变了）。
//! - [`BackendId`]：后端类型（`local` / `sftp` / `smb` …），是 `MountSpec` 的一部分。
//!   已知的后端是枚举，未知的落进 `Other`——这样新后端配老 `vfsd` 时报的是
//!   "没有这个后端"，而不是"看不懂这个 spec"。
//! - [`FileId`]：**条目身份**，mount 内唯一、改名不变。
//!
//! ## 为什么 `FileId` 是地基
//!
//! 文件管理器的麻烦（选中丢失、滚动跳位、缩略图缓存错位、重命名后多出一行）
//! 全都源于"拿 URI 当身份"（`docs/25` §3 C2）。所以这里把规则写死：
//!
//! | 后端 | `FileId` 来源 | 改名后 |
//! |---|---|---|
//! | local | `(dev, ino)` | 不变 |
//! | SMB2 | 16 字节 `FileId` | 不变 |
//! | MTP | object handle | 不变 |
//! | 云盘 | object id | 不变 |
//! | DAV | **路径合成**（没有原生 id） | **会变**，靠 `Renamed` 事件迁移 |
//!
//! 最后一行是唯一的不完美，但它是**显式**的不完美：`Renamed` 事件同时带新旧 id
//! （`docs/25` §3 C5），客户端照它迁移缓存键即可，不需要每个 UI 自己想办法。

use std::fmt;

use serde::{Deserialize, Serialize};

/// 挂载的会话内编号。**不持久化**（持久化的是 [`MountSpec`]）。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MountId(u64);

impl MountId {
    /// 由权威（`vfsd`）分配的编号。别在别处造——两个进程造出同一个号就是灾难。
    pub const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    pub const fn raw(self) -> u64 {
        self.0
    }
}

impl fmt::Display for MountId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "m{:x}", self.0)
    }
}

impl fmt::Debug for MountId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MountId(m{:x})", self.0)
    }
}

/// 后端类型。已知的写成枚举（能 `match` 穷举），未知的落进 `Other`（前向兼容）。
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BackendId {
    /// 本地文件系统。**也是后端**，走同一个 worker（`docs/25` §4.2）。
    Local,
    Sftp,
    Smb,
    Dav,
    Ftp,
    Http,
    Mtp,
    Gphoto2,
    Afc,
    Nfs,
    Afp,
    /// 没见过的后端（新版 `vfsd` 配老客户端，或第三方后端）。
    Other(String),
}

impl BackendId {
    /// 全部已知后端，顺序与 `docs/25` §6 的矩阵一致。
    pub const KNOWN: [&'static str; 11] = [
        "local", "sftp", "smb", "dav", "ftp", "http", "mtp", "gphoto2", "afc", "nfs", "afp",
    ];

    pub fn as_str(&self) -> &str {
        match self {
            Self::Local => "local",
            Self::Sftp => "sftp",
            Self::Smb => "smb",
            Self::Dav => "dav",
            Self::Ftp => "ftp",
            Self::Http => "http",
            Self::Mtp => "mtp",
            Self::Gphoto2 => "gphoto2",
            Self::Afc => "afc",
            Self::Nfs => "nfs",
            Self::Afp => "afp",
            Self::Other(s) => s,
        }
    }

    /// 是不是"能出现在地址栏里的"（`local` 不行：本地没有 URI）。
    pub fn has_uri(&self) -> bool {
        !matches!(self, Self::Local)
    }
}

/// scheme 只允许 `[a-z0-9+.-]`，且非空——这样 `MountSpec` 的 URI 一定能打印回来。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BadBackendId(pub String);

impl fmt::Display for BadBackendId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "不是合法的后端名：{:?}", self.0)
    }
}

impl std::error::Error for BadBackendId {}

impl std::str::FromStr for BackendId {
    type Err = BadBackendId;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.is_empty()
            || !s
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"+-.".contains(&b))
        {
            return Err(BadBackendId(s.to_string()));
        }
        Ok(match s {
            "local" => Self::Local,
            "sftp" => Self::Sftp,
            "smb" => Self::Smb,
            "dav" => Self::Dav,
            "ftp" => Self::Ftp,
            "http" => Self::Http,
            "mtp" => Self::Mtp,
            "gphoto2" => Self::Gphoto2,
            "afc" => Self::Afc,
            "nfs" => Self::Nfs,
            "afp" => Self::Afp,
            other => Self::Other(other.to_string()),
        })
    }
}

impl fmt::Display for BackendId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl fmt::Debug for BackendId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BackendId({})", self.as_str())
    }
}

impl Serialize for BackendId {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for BackendId {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

/// 条目身份：mount 内唯一、**改名不变**（DAV 除外，见模块文档）。
///
/// 三个变体覆盖全部后端，且都是 inline 的（`U64` 是 16 字节，不会为 7.7 万个条目
/// 各分配一次）：
///
/// - `U64`：inode（小 fs）、MTP object handle、云盘整数 id；
/// - `U128`：`(dev, ino)` 打包、SMB2 的 16 字节 `FileId`；
/// - `Text`：只能给字符串的后端（云盘 object id / DAV 路径合成）。
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum FileId {
    U64(u64),
    U128(u128),
    Text(Box<str>),
}

impl FileId {
    /// 本地后端的 `(dev, ino)`。`dev` 进高 64 位——同一个 inode 号在不同文件系统上
    /// 是不同文件，只用 `ino` 会让 bind mount 两侧撞 id。
    pub fn from_dev_ino(dev: u64, ino: u64) -> Self {
        Self::U128(((dev as u128) << 64) | ino as u128)
    }

    pub fn from_u64(v: u64) -> Self {
        Self::U64(v)
    }

    pub fn from_u128(v: u128) -> Self {
        Self::U128(v)
    }

    pub fn from_text(s: impl Into<Box<str>>) -> Self {
        Self::Text(s.into())
    }

    /// 日志/测试用的短表示。**不要**用它当 `HashMap` 键（`Text` 会分配）。
    pub fn to_hex(&self) -> String {
        match self {
            Self::U64(v) => format!("{v:016x}"),
            Self::U128(v) => format!("{v:032x}"),
            Self::Text(s) => format!("t:{s}"),
        }
    }
}

impl fmt::Debug for FileId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FileId({})", self.to_hex())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mount_id_display_is_stable() {
        assert_eq!(MountId::from_raw(0x2a).to_string(), "m2a");
        assert_eq!(MountId::from_raw(0x2a).raw(), 42);
    }

    #[test]
    fn backend_roundtrip_known_and_unknown() {
        for name in BackendId::KNOWN {
            let b: BackendId = name.parse().unwrap();
            assert_eq!(b.as_str(), name);
            assert_ne!(b, BackendId::Other(name.to_string()));
        }
        let odd: BackendId = "smb2".parse().unwrap();
        assert_eq!(odd, BackendId::Other("smb2".into()));
        assert_eq!(odd.as_str(), "smb2");
    }

    #[test]
    fn backend_rejects_bad_scheme() {
        for bad in ["", "SFTP", "sftp ", "sftp/x", "sftp:x", "sftp_1"] {
            assert!(bad.parse::<BackendId>().is_err(), "{bad:?} 不该被接受");
        }
        assert!("dav+sd".parse::<BackendId>().is_ok());
    }

    #[test]
    fn local_has_no_uri() {
        assert!(!BackendId::Local.has_uri());
        assert!(BackendId::Sftp.has_uri());
    }

    #[test]
    fn dev_ino_does_not_collide_across_filesystems() {
        // 两个 fs 上同一个 inode 号
        assert_ne!(FileId::from_dev_ino(1, 42), FileId::from_dev_ino(2, 42));
        // 反过来也不能和纯 ino 混
        assert_ne!(FileId::from_dev_ino(0, 42), FileId::from_u64(42));
    }
}
