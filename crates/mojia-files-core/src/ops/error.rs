//! 操作失败的原因：给界面挑文案、给测试断言。

/// 失败的大类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpErrorKind {
    /// 守卫拒绝（根目录、家目录、系统目录、路径穿越）。
    Refused,
    /// 名字不合法（空、含 `/`、过长）。
    InvalidName,
    /// 目标已存在。
    AlreadyExists,
    /// 没权限。
    PermissionDenied,
    /// 原文件不在了。
    NotFound,
    /// 这个位置不支持回收站（FAT、部分网络挂载）。
    TrashUnsupported,
    /// 其余。
    Other,
}

/// 操作失败。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct OpError {
    /// 大类。
    pub kind: OpErrorKind,
    /// 可读的原因。
    pub message: String,
}

impl OpError {
    /// 造一个错误。
    pub fn new(kind: OpErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    /// VFS 的错误按类别归档。
    ///
    /// 注意 `TrashUnsupported`：有些文件系统（FAT、部分网络挂载）没有回收站，
    /// 后端报 `NotSupported`。界面必须据此提示"要不要永久删除"，**不能**静默降级。
    pub fn from_entry(error: crate::entry::EntryError) -> Self {
        use crate::entry::EntryErrorKind;
        let kind = match error.kind {
            EntryErrorKind::Missing => OpErrorKind::NotFound,
            EntryErrorKind::NotMounted => OpErrorKind::Other,
            EntryErrorKind::PermissionDenied => OpErrorKind::PermissionDenied,
            EntryErrorKind::Other => OpErrorKind::Other,
        };
        Self {
            kind,
            message: error.message,
        }
    }

    /// **过渡期**：写路径里还没切到 VFS 的模块仍会拿到 `glib::Error`。
    /// 切完之后删掉（`docs/25` R4 的双栈就是这么收尾的）。
    pub fn from_glib(error: &glib::Error) -> Self {
        let kind = if error.matches(gio::IOErrorEnum::NotFound) {
            OpErrorKind::NotFound
        } else if error.matches(gio::IOErrorEnum::Exists) {
            OpErrorKind::AlreadyExists
        } else if error.matches(gio::IOErrorEnum::PermissionDenied) {
            OpErrorKind::PermissionDenied
        } else if error.matches(gio::IOErrorEnum::NotSupported) {
            OpErrorKind::TrashUnsupported
        } else {
            OpErrorKind::Other
        };
        Self {
            kind,
            message: error.to_string(),
        }
    }

    /// 后端明确说"不支持"时（回收站在 FAT/网络挂载上就不支持）。
    pub fn not_supported(message: impl Into<String>) -> Self {
        Self::new(OpErrorKind::TrashUnsupported, message)
    }
}

/// 后台线程 panic 时把它折成一个错误（`gio::spawn_blocking` 的 `JoinHandle`
/// 解析成 `Result<T, Box<dyn Any + Send>>`）。
pub fn panic_error(payload: Box<dyn std::any::Any + Send>) -> OpError {
    let message = payload
        .downcast_ref::<&str>()
        .map(|text| (*text).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "后台线程异常退出".to_string());
    OpError {
        kind: OpErrorKind::Other,
        message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_are_carried_through() {
        let error = OpError::new(OpErrorKind::Refused, "/ 不能删");
        assert_eq!(error.kind, OpErrorKind::Refused);
        assert_eq!(error.to_string(), "/ 不能删");
    }
}
