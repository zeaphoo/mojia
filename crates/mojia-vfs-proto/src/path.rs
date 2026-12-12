//! mount 内的路径，以及"路径 + 挂载"组成的地址。
//!
//! ## 为什么不是一个 `String`
//!
//! 因为路径会被**每个后端**、**每一帧**用到，而它们的合法性规则是同一套：
//! 绝对、无 `//`、无 `.`/`..`、无尾斜杠（根除外）、无 NUL。把这套规则放在构造函数里，
//! 后面所有代码就都不必再校验——协议解码失败在边界上一次发生，而不是在
//! "后端拼接字符串时"随机发生。
//!
//! 两个构造函数，故意不合并：
//!
//! - [`VfsPath::new`]：**严格**。线上路径必须已经是规范形；后端拿到就直接用。
//! - [`VfsPath::parse`]：**宽松**。地址栏里用户会打 `/a/../b/`、`//x`、`/dir/`，
//!   这里按 POSIX 的语义解析（`..` 到根就停住），但**不跟随符号链接**
//!   （跟随是后端的事，`..` 在 sftp 上必须由服务端解释）。
//!
//! ## 地址
//!
//! [`Location`] 就是 `(mount, path)`——`docs/25` §4.1 铁律 A。URI 只是它的**表示**
//! （见 [`crate::MountSpec::to_uri`]），从不进内部。

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::id::MountId;

/// mount 内的绝对路径，已规范化。
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VfsPath(Box<str>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathError {
    /// 不是绝对路径（宽松解析也不会补 `/`——静默补斜杠等于猜用户意图）。
    NotAbsolute,
    Nul,
    /// 严格构造时出现 `.` / `..` 分量：调用方该先规范化。
    DotSegment,
    /// 严格构造时出现 `//` 或尾斜杠。
    NotNormalized,
    /// `join` 的实参不是单个分量。
    NotAComponent,
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAbsolute => f.write_str("路径必须以 / 开头"),
            Self::Nul => f.write_str("路径不能含 NUL"),
            Self::DotSegment => f.write_str("路径含 . 或 .. 分量，先规范化"),
            Self::NotNormalized => f.write_str("路径不是规范形（// 或尾斜杠）"),
            Self::NotAComponent => f.write_str("join 的参数必须是单个路径分量"),
        }
    }
}

impl std::error::Error for PathError {}

impl VfsPath {
    /// 严格构造：线上路径的唯一入口。
    pub fn new(s: &str) -> Result<Self, PathError> {
        if s.contains('\0') {
            return Err(PathError::Nul);
        }
        if !s.starts_with('/') {
            return Err(PathError::NotAbsolute);
        }
        if s == "/" {
            return Ok(Self("/".into()));
        }
        if s.ends_with('/') || s.contains("//") {
            return Err(PathError::NotNormalized);
        }
        for seg in s[1..].split('/') {
            if seg == "." || seg == ".." {
                return Err(PathError::DotSegment);
            }
        }
        Ok(Self(s.into()))
    }

    /// 宽松解析：用户输入（地址栏、命令行、书签里手改过的 URI）。
    ///
    /// `..` 只做**字面**消解（到根停住），不跟随符号链接；`.` 与空分量丢弃。
    pub fn parse(input: &str) -> Result<Self, PathError> {
        if input.contains('\0') {
            return Err(PathError::Nul);
        }
        if !input.starts_with('/') {
            return Err(PathError::NotAbsolute);
        }
        let mut parts: Vec<&str> = Vec::new();
        for seg in input.split('/') {
            match seg {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                other => parts.push(other),
            }
        }
        if parts.is_empty() {
            return Ok(Self("/".into()));
        }
        let mut s = String::with_capacity(input.len());
        for seg in parts {
            s.push('/');
            s.push_str(seg);
        }
        Ok(Self(s.into()))
    }

    pub fn root() -> Self {
        Self("/".into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_root(&self) -> bool {
        self.0.len() == 1
    }

    /// 最后一段。根没有名字（返回 `None`，而不是 `""`）。
    pub fn name(&self) -> Option<&str> {
        if self.is_root() {
            return None;
        }
        self.0.rsplit('/').next()
    }

    /// 父目录。根的父目录是 `None`（不是它自己——那样 `up` 会死循环）。
    pub fn parent(&self) -> Option<Self> {
        if self.is_root() {
            return None;
        }
        let idx = self.0.rfind('/')?;
        if idx == 0 {
            return Some(Self::root());
        }
        Some(Self(self.0[..idx].into()))
    }

    /// 拼一个**分量**（不是路径：含 `/` 就报错，避免 `join("../x")` 这种注入）。
    pub fn join(&self, name: &str) -> Result<Self, PathError> {
        if name.is_empty()
            || name == "."
            || name == ".."
            || name.contains('/')
            || name.contains('\0')
        {
            return Err(PathError::NotAComponent);
        }
        if self.is_root() {
            return Ok(Self(format!("/{name}").into()));
        }
        Ok(Self(format!("{}/{name}", self.0).into()))
    }

    /// 从根到自己的每一级（含自身，不含根）。面包屑直接用它。
    pub fn ancestors(&self) -> impl Iterator<Item = &str> {
        let mut end = 0;
        let s = self.as_str();
        let is_root = self.is_root();
        std::iter::from_fn(move || {
            if is_root || end >= s.len() {
                return None;
            }
            let rest = &s[end + 1..];
            let stop = rest.find('/').map(|i| end + 1 + i).unwrap_or(s.len());
            end = stop;
            Some(&s[..stop])
        })
    }
}

impl fmt::Display for VfsPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Debug for VfsPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "VfsPath({})", self.0)
    }
}

impl Serialize for VfsPath {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for VfsPath {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        // 线上只接受规范形：解码时就把不合法的帧打死，别让它在后端里发酵
        Self::new(&s).map_err(serde::de::Error::custom)
    }
}

impl TryFrom<&str> for VfsPath {
    type Error = PathError;

    fn try_from(s: &str) -> Result<Self, Self::Error> {
        Self::new(s)
    }
}

impl TryFrom<String> for VfsPath {
    type Error = PathError;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        Self::new(&s)
    }
}

/// 地址：`(mount, path)`。**内部的唯一地址形式**。
///
/// 它故意**不实现** `Display`：打印成什么样子取决于挂载的 `MountSpec`
/// （`sftp://alice@nas/home` vs `smb://nas/share`），所以渲染在
/// [`crate::MountSpec::to_uri`]，这里只给日志用的 `Debug`。
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Location {
    pub mount: MountId,
    pub path: VfsPath,
}

impl Location {
    pub fn new(mount: MountId, path: VfsPath) -> Self {
        Self { mount, path }
    }

    pub fn root(mount: MountId) -> Self {
        Self {
            mount,
            path: VfsPath::root(),
        }
    }

    /// 同 mount 下换路径。跨 mount 必须显式给新 `MountId`——那是"另一个地址"。
    pub fn with_path(&self, path: VfsPath) -> Self {
        Self {
            mount: self.mount,
            path,
        }
    }
}

impl fmt::Debug for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.mount, self.path)
    }
}

/// 百分号解码。非法转义按字面保留（地址栏里 `100%` 这种输入不该报错）。
pub(crate) fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hi = (b[i + 1] as char).to_digit(16);
            let lo = (b[i + 2] as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                out.push((hi * 16 + lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 百分号编码：保留 unreserved 与 `/`（路径分隔符不该被编码，否则打印出来不可读）。
pub(crate) fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        let keep = b.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:@/".contains(&b);
        if keep {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(
                char::from_digit((b >> 4) as u32, 16)
                    .unwrap()
                    .to_ascii_uppercase(),
            );
            out.push(
                char::from_digit((b & 0xf) as u32, 16)
                    .unwrap()
                    .to_ascii_uppercase(),
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_rejects_non_canonical() {
        assert!(VfsPath::new("/a/b").is_ok());
        assert!(VfsPath::new("/").is_ok());
        for bad in ["", "a", "/a/", "//a", "/a//b", "/a/./b", "/a/../b", "/a\0b"] {
            assert!(VfsPath::new(bad).is_err(), "{bad:?} 该被拒");
        }
    }

    #[test]
    fn lenient_resolves_dots_and_slashes() {
        let p = |s| VfsPath::parse(s).unwrap().to_string();
        assert_eq!(p("/a/b/../c"), "/a/c");
        assert_eq!(p("/a/./b//"), "/a/b");
        assert_eq!(p("/../../x"), "/x");
        assert_eq!(p("/.."), "/");
        assert_eq!(p("//"), "/");
        assert_eq!(p("/a/b/"), "/a/b");
        assert!(VfsPath::parse("a/b").is_err());
    }

    #[test]
    fn parent_and_name() {
        let p = VfsPath::new("/a/b").unwrap();
        assert_eq!(p.name(), Some("b"));
        assert_eq!(p.parent().unwrap().as_str(), "/a");
        assert_eq!(p.parent().unwrap().parent().unwrap().as_str(), "/");
        assert_eq!(p.parent().unwrap().parent().unwrap().parent(), None);
        assert_eq!(VfsPath::root().name(), None);
        assert_eq!(VfsPath::root().parent(), None);
    }

    #[test]
    fn join_only_takes_a_component() {
        let p = VfsPath::new("/a").unwrap();
        assert_eq!(p.join("b").unwrap().as_str(), "/a/b");
        assert_eq!(VfsPath::root().join("b").unwrap().as_str(), "/b");
        for bad in ["", ".", "..", "x/y", "x\0y"] {
            assert!(p.join(bad).is_err(), "{bad:?} 不是分量");
        }
    }

    #[test]
    fn ancestors_gives_each_level_once() {
        let p = VfsPath::new("/a/b/c").unwrap();
        let v: Vec<_> = p.ancestors().collect();
        assert_eq!(v, ["/a", "/a/b", "/a/b/c"]);
        let root = VfsPath::root();
        let levels: Vec<_> = root.ancestors().collect();
        assert!(levels.is_empty());
    }

    #[test]
    fn percent_roundtrip_keeps_slashes_readable() {
        let raw = "/照片/100% 完成.txt";
        let enc = percent_encode(raw);
        assert_eq!(enc, "/%E7%85%A7%E7%89%87/100%25%20%E5%AE%8C%E6%88%90.txt");
        assert_eq!(percent_decode(&enc), raw);
        // 非法转义按字面保留，不 panic
        assert_eq!(percent_decode("/100%"), "/100%");
        assert_eq!(percent_decode("/%zz"), "/%zz");
    }

    #[test]
    fn location_debug_is_mount_colon_path() {
        let l = Location::new(MountId::from_raw(3), VfsPath::new("/a").unwrap());
        assert_eq!(format!("{l:?}"), "m3:/a");
    }
}
