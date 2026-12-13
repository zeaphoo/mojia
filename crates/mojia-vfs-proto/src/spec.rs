//! 挂载描述（`MountSpec`）与地址解析（`Address`）。
//!
//! ## `MountSpec` 是可持久化的那一个
//!
//! `MountId` 每次运行都变，所以书签/历史/最近用过的连接里存的是 `MountSpec`；
//! 启动后拿 spec 去 `vfsd` 换一个 `MountId`。
//!
//! 结构是 `backend + 一堆字符串字段`（`host` / `user` / `port` / `domain` / 后端自定义），
//! 而不是"每个后端一个结构体"——因为 `vfsd` 要能**不认识**某个后端也能把它转手给
//! 对应的 worker，也要能比较两个 spec 是否指同一个挂载。
//!
//! ## 匹配规则（`docs/25` §3 C1）
//!
//! 完全相等才复用，**唯一例外**：查询里缺 `user` 时，可以匹配上已有 `user` 的挂载。
//! 这是 gvfs 的坑：`sftp://nas/` 在用户还没输用户名时永远匹配不上 `sftp://alice@nas/`，
//! 于是每按一次回车就多一个连接。规则本身只有一行（[`MountSpec::matches`]），
//! 但"匹配到多个怎么办"必须由调用方决定（`vfsd` 报歧义），不能在这里悄悄选一个。

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::id::BackendId;
use crate::path::{percent_decode, percent_encode, PathError, VfsPath};

pub const FIELD_HOST: &str = "host";
pub const FIELD_USER: &str = "user";
pub const FIELD_PORT: &str = "port";
pub const FIELD_DOMAIN: &str = "domain";

/// 一个挂载的"是什么"（不含"这一次是几号"）。
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct MountSpec {
    pub backend: BackendId,
    /// 顺序稳定（`BTreeMap`），因为要参与比较、哈希与 socket 命名。
    pub fields: BTreeMap<String, String>,
}

impl MountSpec {
    pub fn new(backend: BackendId) -> Self {
        Self {
            backend,
            fields: BTreeMap::new(),
        }
    }

    /// 本地文件系统。没有 URI、没有字段——**但它仍是一个挂载**（`docs/25` §4.2）。
    pub fn local() -> Self {
        Self::new(BackendId::Local)
    }

    pub fn with(mut self, key: &str, value: impl Into<String>) -> Self {
        self.fields.insert(key.to_string(), value.into());
        self
    }

    pub fn field(&self, key: &str) -> Option<&str> {
        self.fields.get(key).map(String::as_str)
    }

    /// 查询用的 spec 能否落到这个已挂载的 spec 上。
    ///
    /// - 后端必须相同；
    /// - 查询里写了的字段必须一致；
    /// - 查询里没写 `user` → 放过（"先连上再问用户名"这条路径）；
    /// - 挂载侧多出来的字段不管（`domain`、后端自加的版本号等）。
    pub fn matches(&self, mounted: &MountSpec) -> bool {
        if self.backend != mounted.backend {
            return false;
        }
        self.fields.iter().all(|(k, v)| {
            if k == FIELD_USER && v.is_empty() {
                return true;
            }
            mounted.field(k) == Some(v.as_str())
        })
    }

    /// 稳定的字符串键：给 `HashMap`、socket 名、日志用。**不是给人看的**。
    ///
    /// 每个字段都带长度前缀，所以字段名/值里出现任何字节都不会撞键
    /// （`host=a` + `user=b` 与 `host=a␟user␞b` 是两个不同的挂载）。
    pub fn stable_key(&self) -> String {
        let mut s = self.backend.as_str().to_string();
        for (k, v) in &self.fields {
            s.push('\u{1f}');
            s.push_str(&k.len().to_string());
            s.push(':');
            s.push_str(k);
            s.push('=');
            s.push_str(&v.len().to_string());
            s.push(':');
            s.push_str(v);
        }
        s
    }

    /// 渲染成 URI（只用于显示/书签/地址栏）。`local` 直接给路径。
    pub fn to_uri(&self, path: &VfsPath) -> String {
        if self.backend == BackendId::Local {
            return path.to_string();
        }
        let mut s = String::new();
        s.push_str(self.backend.as_str());
        s.push_str("://");
        if let Some(user) = self.field(FIELD_USER) {
            if !user.is_empty() {
                s.push_str(&percent_encode(user));
                s.push('@');
            }
        }
        if let Some(host) = self.field(FIELD_HOST) {
            if host.contains(':') {
                s.push('[');
                s.push_str(host);
                s.push(']');
            } else {
                s.push_str(&percent_encode(host));
            }
        }
        if let Some(port) = self.field(FIELD_PORT) {
            s.push(':');
            s.push_str(port);
        }
        if self.backend == BackendId::Smb {
            if let Some(share) = self.field("share") {
                s.push('/');
                s.push_str(&percent_encode(share));
            }
        }
        s.push_str(&percent_encode(path.as_str()));

        let extras: Vec<_> = self
            .fields
            .iter()
            .filter(|(k, _)| {
                !matches!(k.as_str(), FIELD_HOST | FIELD_USER | FIELD_PORT)
                    // `share` 已经渲染在路径最前面了，不要再当查询参数打一遍
                    && !(self.backend == BackendId::Smb && k.as_str() == "share")
            })
            .collect();
        if !extras.is_empty() {
            s.push('?');
            for (i, (k, v)) in extras.iter().enumerate() {
                if i > 0 {
                    s.push('&');
                }
                s.push_str(&percent_encode(k));
                s.push('=');
                s.push_str(&percent_encode(v));
            }
        }
        s
    }
}

impl fmt::Debug for MountSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_uri(&VfsPath::root()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UriError {
    /// 既不是绝对路径，也没有 `scheme://`。
    NotAnAddress,
    BadBackend(crate::id::BadBackendId),
    MissingHost,
    BadPort(String),
    /// 查询串里写了 `host`/`user`/`port`（它们有专门的位置，混着写会让打印不可逆）。
    ReservedField(String),
    BadPath(PathError),
}

impl fmt::Display for UriError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAnAddress => f.write_str("既不是 / 开头的路径，也不是 scheme:// 形式的地址"),
            Self::BadBackend(e) => write!(f, "{e}"),
            Self::MissingHost => f.write_str("缺少主机名"),
            Self::BadPort(p) => write!(f, "端口不合法：{p:?}"),
            Self::ReservedField(k) => write!(f, "查询串里不能用保留字段 {k:?}"),
            Self::BadPath(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for UriError {}

/// 解析出来的地址：**还没**换成 `Location`（那需要 `vfsd` 的挂载表）。
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Address {
    pub spec: MountSpec,
    pub path: VfsPath,
}

impl Address {
    pub fn new(spec: MountSpec, path: VfsPath) -> Self {
        Self { spec, path }
    }

    /// 地址栏/命令行/书签的唯一解析入口。
    ///
    /// - `/开头的路径` → 本地挂载；
    /// - `scheme://…` → 对应后端；
    /// - 其它 → 报错（不猜：`nas/home` 到底是相对路径还是主机名，猜错就是连到别处）。
    pub fn parse(input: &str) -> Result<Self, UriError> {
        let input = input.trim();
        if input.starts_with('/') {
            let path = VfsPath::parse(input).map_err(UriError::BadPath)?;
            return Ok(Self::new(MountSpec::local(), path));
        }
        let (scheme, rest) = input.split_once("://").ok_or(UriError::NotAnAddress)?;
        let backend: BackendId = scheme.parse().map_err(UriError::BadBackend)?;

        let (authority, tail) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        let (path_part, query) = match tail.split_once('?') {
            Some((p, q)) => (p, Some(q)),
            None => (tail, None),
        };
        // 路径里的 `%20`/`%E7%85%A7` 必须在这里还原：`VfsPath` 存的是**名字本身**，
        // 编码只在渲染 URI 时发生（否则 `to_uri` 会把已经编码的再编一遍）。
        let path = VfsPath::parse(&percent_decode(path_part)).map_err(UriError::BadPath)?;

        let (user, host_port) = match authority.rfind('@') {
            Some(i) => (Some(&authority[..i]), &authority[i + 1..]),
            None => (None, authority),
        };
        let (host, port) = split_host_port(host_port)?;
        if host.is_empty() {
            return Err(UriError::MissingHost);
        }

        let mut spec = MountSpec::new(backend);
        spec.fields.insert(FIELD_HOST.into(), host);
        if let Some(user) = user {
            if !user.is_empty() {
                spec.fields.insert(FIELD_USER.into(), percent_decode(user));
            }
        }
        if let Some(port) = port {
            spec.fields.insert(FIELD_PORT.into(), port.to_string());
        }
        if let Some(query) = query {
            for pair in query.split('&').filter(|p| !p.is_empty()) {
                let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
                let k = percent_decode(k);
                if matches!(k.as_str(), FIELD_HOST | FIELD_USER | FIELD_PORT) {
                    return Err(UriError::ReservedField(k));
                }
                spec.fields.insert(k, percent_decode(v));
            }
        }
        // SMB 的"共享名"是地址的第一段（`smb://nas/share/x`），不是 mount 内的路径：
        // 一个 SMB 会话挂在**一个共享**上，所以把它提进字段，mount 的根 = 共享根。
        // 这条规则只影响地址语法，后端仍然只认 `spec.fields`（docs/25 D1）。
        let path = if spec.backend == BackendId::Smb {
            first_component_to_field(&mut spec, "share", path)
        } else {
            path
        };
        Ok(Self { spec, path })
    }

    pub fn to_uri(&self) -> String {
        self.spec.to_uri(&self.path)
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_uri())
    }
}

/// 把路径的第一段搬进 `spec.fields[key]`（SMB 的共享名）。
fn first_component_to_field(spec: &mut MountSpec, key: &str, path: VfsPath) -> VfsPath {
    let Some(first) = path.as_str().trim_start_matches('/').split('/').next() else {
        return path;
    };
    if first.is_empty() {
        return path;
    }
    spec.fields.insert(key.to_string(), first.to_string());
    let rest = path.as_str()[first.len() + 1..].to_string();
    let rest = if rest.is_empty() || rest == "/" {
        "/".to_string()
    } else {
        format!("/{rest}")
    };
    VfsPath::parse(&rest).unwrap_or_else(|_| VfsPath::root())
}

/// `host` / `host:port` / `[v6]` / `[v6]:port`。
fn split_host_port(s: &str) -> Result<(String, Option<u16>), UriError> {
    if let Some(rest) = s.strip_prefix('[') {
        let end = rest.find(']').ok_or(UriError::MissingHost)?;
        let host = &rest[..end];
        let tail = &rest[end + 1..];
        let port = match tail {
            "" => None,
            t => Some(parse_port(
                t.strip_prefix(':')
                    .ok_or_else(|| UriError::BadPort(t.to_string()))?,
            )?),
        };
        return Ok((host.to_string(), port));
    }
    // 裸 IPv6（多个冒号）不切端口：`::1` 的最后一个冒号不是端口分隔符
    if s.matches(':').count() > 1 {
        return Ok((s.to_string(), None));
    }
    match s.rsplit_once(':') {
        Some((h, p)) => Ok((h.to_string(), Some(parse_port(p)?))),
        None => Ok((s.to_string(), None)),
    }
}

fn parse_port(p: &str) -> Result<u16, UriError> {
    p.parse::<u16>()
        .map_err(|_| UriError::BadPort(p.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addr(s: &str) -> Address {
        Address::parse(s).unwrap()
    }

    #[test]
    fn plain_path_is_local() {
        let a = addr("/home/me/照片");
        assert_eq!(a.spec, MountSpec::local());
        assert_eq!(a.path.as_str(), "/home/me/照片");
        // 本地"URI"就是路径本身，能原样打印回来
        assert_eq!(a.to_uri(), "/home/me/照片");
    }

    #[test]
    fn sftp_with_user_and_port() {
        let a = addr("sftp://alice@nas:2222/home/alice");
        assert_eq!(a.spec.backend, BackendId::Sftp);
        assert_eq!(a.spec.field(FIELD_USER), Some("alice"));
        assert_eq!(a.spec.field(FIELD_HOST), Some("nas"));
        assert_eq!(a.spec.field(FIELD_PORT), Some("2222"));
        assert_eq!(a.path.as_str(), "/home/alice");
        assert_eq!(a.to_uri(), "sftp://alice@nas:2222/home/alice");
    }

    #[test]
    fn no_path_means_root() {
        let a = addr("sftp://nas");
        assert_eq!(a.path.as_str(), "/");
        assert_eq!(a.to_uri(), "sftp://nas/");
    }

    #[test]
    fn ipv6_hosts() {
        let a = addr("sftp://[fe80::1]:22/srv");
        assert_eq!(a.spec.field(FIELD_HOST), Some("fe80::1"));
        assert_eq!(a.spec.field(FIELD_PORT), Some("22"));
        assert_eq!(a.to_uri(), "sftp://[fe80::1]:22/srv");

        // 裸 IPv6 不切端口
        let b = addr("sftp://::1/srv");
        assert_eq!(b.spec.field(FIELD_HOST), Some("::1"));
        assert_eq!(b.spec.field(FIELD_PORT), None);
    }

    #[test]
    fn extra_fields_go_through_query() {
        let a = addr("smb://nas/share?domain=WORKGROUP");
        assert_eq!(a.spec.field(FIELD_DOMAIN), Some("WORKGROUP"));
        // SMB 的共享名进字段、不进路径：mount 的根就是共享的根
        assert_eq!(a.spec.field("share"), Some("share"));
        assert_eq!(a.path.as_str(), "/");
        assert_eq!(a.to_uri(), "smb://nas/share/?domain=WORKGROUP");
    }

    #[test]
    fn percent_encoded_names_roundtrip() {
        let a = addr("sftp://nas/%E7%85%A7%E7%89%87/a%20b.txt");
        assert_eq!(a.path.as_str(), "/照片/a b.txt");
        assert_eq!(a.to_uri(), "sftp://nas/%E7%85%A7%E7%89%87/a%20b.txt");
    }

    #[test]
    fn reserved_query_field_is_rejected() {
        assert_eq!(
            Address::parse("smb://nas/x?host=evil"),
            Err(UriError::ReservedField("host".into()))
        );
    }

    #[test]
    fn garbage_is_not_guessed() {
        for bad in ["", "nas/home", "sftp:/nas", "://nas"] {
            assert!(Address::parse(bad).is_err(), "{bad:?} 该被拒");
        }
    }

    #[test]
    fn missing_user_matches_any_user() {
        let query = MountSpec::new(BackendId::Sftp).with(FIELD_HOST, "nas");
        let alice = MountSpec::new(BackendId::Sftp)
            .with(FIELD_HOST, "nas")
            .with(FIELD_USER, "alice");
        let bob = MountSpec::new(BackendId::Sftp)
            .with(FIELD_HOST, "nas")
            .with(FIELD_USER, "bob");
        // 还没输用户名 → 两个都能接（歧义由 vfsd 处理，这里只答"能不能"）
        assert!(query.matches(&alice));
        assert!(query.matches(&bob));
        // 输错了用户名 → 不匹配
        assert!(!alice.matches(&bob));
        assert!(alice.matches(&alice));
        // 不同主机/不同后端 → 不匹配
        assert!(!query.matches(&MountSpec::new(BackendId::Sftp).with(FIELD_HOST, "other")));
        assert!(!query.matches(&MountSpec::new(BackendId::Smb).with(FIELD_HOST, "nas")));
    }

    #[test]
    fn stable_key_is_unambiguous() {
        let a = MountSpec::new(BackendId::Sftp)
            .with(FIELD_HOST, "a")
            .with(FIELD_USER, "b");
        let b = MountSpec::new(BackendId::Sftp).with(FIELD_HOST, "a\u{1f}user\u{1e}b");
        assert_ne!(a.stable_key(), b.stable_key());
        assert_eq!(a.stable_key(), a.clone().stable_key());
    }
}
