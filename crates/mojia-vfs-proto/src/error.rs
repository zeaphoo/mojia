//! 错误：**18 类的闭集**。
//!
//! 每个后端都必须把底层错误收敛到这 18 个之一（`docs/25` §3 C6 规则 3）。
//! 这不是洁癖：UI 要对"没找到 / 没权限 / 只读 / 要登录 / 网络不通"给出**不同的**下一步动作，
//! 而后端的错误码有几十种方言（SFTP 的 `SSH_FX_*`、SMB 的 `NTSTATUS`、DAV 的 4xx/5xx、
//! MTP 的 `PTP_RC`）。收敛在这里做一次，UI 就不用认识任何方言。
//!
//! 原始文本留在 `message` 里给详情面板——**收敛不是丢信息**。

use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    NotFound,
    AlreadyExists,
    NotADirectory,
    IsADirectory,
    NotEmpty,
    PermissionDenied,
    /// 挂载本身是只读的（与"这个条目没权限"区分：前者 UI 该整体禁写）。
    ReadOnly,
    /// 需要凭据才能继续（会触发 `CredentialsRequest`）。
    AuthRequired,
    /// 给了凭据但被拒。
    AuthFailed,
    HostUnreachable,
    Timeout,
    /// 后端明确不支持这个动作（`Caps` 里也应该是 false）。
    NotSupported,
    /// 挂载没了（或 worker 没了）。所有相关句柄/枚举必须立即以此结束。
    NotMounted,
    /// 被别的进程/句柄占用。
    Busy,
    Cancelled,
    Io,
    /// 可以原样重试（临时网络抖动）。**只由客户端消费**——后端不该自己闷头重试。
    Retry,
    Other,
}

impl ErrorKind {
    /// 稳定的英文标签：日志、指标、测试断言用它（不随翻译变）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::AlreadyExists => "already_exists",
            Self::NotADirectory => "not_a_directory",
            Self::IsADirectory => "is_a_directory",
            Self::NotEmpty => "not_empty",
            Self::PermissionDenied => "permission_denied",
            Self::ReadOnly => "read_only",
            Self::AuthRequired => "auth_required",
            Self::AuthFailed => "auth_failed",
            Self::HostUnreachable => "host_unreachable",
            Self::Timeout => "timeout",
            Self::NotSupported => "not_supported",
            Self::NotMounted => "not_mounted",
            Self::Busy => "busy",
            Self::Cancelled => "cancelled",
            Self::Io => "io",
            Self::Retry => "retry",
            Self::Other => "other",
        }
    }
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotFound => "找不到",
            Self::AlreadyExists => "已经存在",
            Self::NotADirectory => "不是目录",
            Self::IsADirectory => "是目录",
            Self::NotEmpty => "目录非空",
            Self::PermissionDenied => "没有权限",
            Self::ReadOnly => "只读",
            Self::AuthRequired => "需要登录",
            Self::AuthFailed => "登录失败",
            Self::HostUnreachable => "连不上主机",
            Self::Timeout => "超时",
            Self::NotSupported => "不支持这个操作",
            Self::NotMounted => "挂载已断开",
            Self::Busy => "正被占用",
            Self::Cancelled => "已取消",
            Self::Io => "读写失败",
            Self::Retry => "可以重试",
            Self::Other => "未知错误",
        })
    }
}

/// 一个错误：闭集的 `kind` + 给详情看的 `message`。
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Error {
    pub kind: ErrorKind,
    /// 后端原文（`SSH_FX_NO_SUCH_FILE`、`NTSTATUS 0xC0000022`、HTTP 403 之类）。
    pub message: String,
}

impl Error {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    /// 只有类别、没有额外信息。
    pub fn of(kind: ErrorKind) -> Self {
        Self {
            kind,
            message: String::new(),
        }
    }

    pub fn is(&self, kind: ErrorKind) -> bool {
        self.kind == kind
    }

    /// `std::io::Error` → 闭集。本地后端与 FUSE 桥都要用同一份映射，
    /// 否则同一次 `ENOTEMPTY` 在两个地方会变成两种错误。
    pub fn from_io(e: &std::io::Error) -> Self {
        use std::io::ErrorKind as K;
        let kind = match e.kind() {
            K::NotFound => ErrorKind::NotFound,
            K::PermissionDenied => ErrorKind::PermissionDenied,
            K::AlreadyExists => ErrorKind::AlreadyExists,
            K::TimedOut => ErrorKind::Timeout,
            K::Interrupted => ErrorKind::Cancelled,
            K::Unsupported => ErrorKind::NotSupported,
            K::IsADirectory => ErrorKind::IsADirectory,
            K::NotADirectory => ErrorKind::NotADirectory,
            K::DirectoryNotEmpty => ErrorKind::NotEmpty,
            K::ReadOnlyFilesystem => ErrorKind::ReadOnly,
            K::ResourceBusy => ErrorKind::Busy,
            K::WouldBlock => ErrorKind::Retry,
            _ => match e.raw_os_error() {
                // Linux errno：std 的 ErrorKind 还没覆盖到的几个
                Some(30) => ErrorKind::ReadOnly,         // EROFS
                Some(39) => ErrorKind::NotEmpty,         // ENOTEMPTY
                Some(16) => ErrorKind::Busy,             // EBUSY
                Some(111) => ErrorKind::HostUnreachable, // ECONNREFUSED
                Some(113) => ErrorKind::HostUnreachable, // EHOSTUNREACH
                Some(110) => ErrorKind::Timeout,         // ETIMEDOUT
                Some(116) => ErrorKind::HostUnreachable, // ESTALE → 远端没了
                _ => ErrorKind::Io,
            },
        };
        Self::new(kind, e.to_string())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.message.is_empty() {
            write!(f, "{}", self.kind)
        } else {
            write!(f, "{}（{}）", self.kind, self.message)
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::from_io(&e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn io_errors_collapse_to_the_closed_set() {
        let cases: [(std::io::Error, ErrorKind); 6] = [
            (std::io::Error::from_raw_os_error(2), ErrorKind::NotFound),
            (
                std::io::Error::from_raw_os_error(13),
                ErrorKind::PermissionDenied,
            ),
            (
                std::io::Error::from_raw_os_error(17),
                ErrorKind::AlreadyExists,
            ),
            (
                std::io::Error::from_raw_os_error(20),
                ErrorKind::NotADirectory,
            ),
            (std::io::Error::from_raw_os_error(39), ErrorKind::NotEmpty),
            (std::io::Error::from_raw_os_error(30), ErrorKind::ReadOnly),
        ];
        for (e, want) in cases {
            assert_eq!(Error::from_io(&e).kind, want, "{e}");
        }
    }

    #[test]
    fn message_survives_but_kind_leads() {
        let e = Error::new(ErrorKind::AuthFailed, "NTSTATUS 0xC000006D");
        assert_eq!(e.to_string(), "登录失败（NTSTATUS 0xC000006D）");
        assert_eq!(Error::of(ErrorKind::Busy).to_string(), "正被占用");
        assert_eq!(ErrorKind::AuthFailed.as_str(), "auth_failed");
    }

    #[test]
    fn io_conversion_goes_through_from_io() {
        let e: Error = std::io::Error::from_raw_os_error(13).into();
        assert_eq!(e.kind, ErrorKind::PermissionDenied);
        assert!(e.message.contains("13"));
    }
}
