//! 属性：一个条目的详情，以及目录大小的递归统计。
//!
//! 目录大小的统计**永远是可取消的**：`/usr` 那种目录能把 IO 拖住几分钟。
//! 统计到一半被取消/出错时返回 `incomplete = true`，界面要如实显示，不装作精确。

use gio::prelude::*;

use super::error::{OpError, OpErrorKind};
use super::transfer::TransferToken;

/// 一个条目的详情。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemDetails {
    /// URI。
    pub uri: String,
    /// 名字。
    pub name: String,
    /// 种类（文件夹 / 文件 / 链接 / 特殊文件）。
    pub kind: String,
    /// "类型"列的文案（MIME 描述）。
    pub type_label: String,
    /// MIME。
    pub content_type: Option<String>,
    /// 大小（目录为 `None`，要用 [`folder_size`] 单独算）。
    pub size: Option<u64>,
    /// 修改时间（Unix 秒）。
    pub modified: Option<i64>,
    /// 权限（`rwxr-xr-x` 这种）。
    pub permissions: Option<String>,
    /// 属主。
    pub owner: Option<String>,
    /// 属组。
    pub group: Option<String>,
    /// 符号链接指向哪里。
    pub symlink_target: Option<String>,
}

/// 目录大小的统计结果（`describe()` 给属性对话框用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FolderSize {
    /// 总字节数。
    pub bytes: u64,
    /// 条目数（文件 + 目录）。
    pub items: u64,
    /// 被取消或中途出错（数字不完整）。
    pub incomplete: bool,
}

impl FolderSize {
    /// "12.3 MB（4 项）"这种文案。
    pub fn describe(&self) -> String {
        format!(
            "{}（{} 项）",
            crate::format::size_text(Some(self.bytes)),
            self.items
        )
    }
}

/// 读一个条目的详情（不递归、不看目录内容）。
///
/// # Errors
///
/// 条目不存在 / 没权限。
pub fn details_now(uri: &str) -> Result<ItemDetails, OpError> {
    let file = gio::File::for_uri(uri);
    let info = file
        .query_info(
            "standard::*,time::*,owner::*,unix::*,standard::symlink-target",
            gio::FileQueryInfoFlags::NONE,
            gio::Cancellable::NONE,
        )
        .map_err(|error| OpError::from_glib(&error))?;
    let is_dir = info.file_type() == gio::FileType::Directory;
    let name = info.display_name().to_string();
    let kind = match info.file_type() {
        gio::FileType::Directory => "文件夹",
        gio::FileType::SymbolicLink => "符号链接",
        gio::FileType::Regular => "文件",
        _ => "特殊文件",
    };
    let content_type = info
        .content_type()
        .map(|value| value.to_string())
        .filter(|value| !value.is_empty());
    let type_label = if is_dir {
        "文件夹".to_string()
    } else {
        content_type
            .as_deref()
            .map(gio::content_type_get_description)
            .map(|text| text.to_string())
            .unwrap_or_else(|| kind.to_string())
    };
    // 强类型 getter 对"属性不存在"会打 critical（非符号链接就没有这个属性），
    // 所以先 `has_attribute` 再读。
    let target = info
        .has_attribute("standard::symlink-target")
        .then(|| info.symlink_target())
        .flatten()
        .map(|target| target.to_string_lossy().into_owned());
    Ok(ItemDetails {
        uri: uri.to_string(),
        name,
        kind: kind.to_string(),
        type_label,
        content_type,
        size: (!is_dir).then(|| u64::try_from(info.size()).unwrap_or(0)),
        modified: time(&info, "time::modified"),
        permissions: permission_string(info.attribute_uint32("unix::mode")),
        owner: non_empty(info.attribute_string("owner::user")),
        group: non_empty(info.attribute_string("owner::group")),
        symlink_target: target,
    })
}

/// 递归统计目录大小（阻塞版；`on_progress` 每扫完一个目录回调一次字节数）。
///
/// # Errors
///
/// 起点打不开。**子目录里的错误不算失败**：记进 `incomplete` 继续走。
pub fn folder_size_now(
    uri: &str,
    token: &TransferToken,
    on_progress: &mut dyn FnMut(u64),
) -> Result<FolderSize, OpError> {
    let root = gio::File::for_uri(uri);
    let info = root
        .query_info(
            "standard::type",
            gio::FileQueryInfoFlags::NONE,
            gio::Cancellable::NONE,
        )
        .map_err(|error| OpError::from_glib(&error))?;
    if info.file_type() != gio::FileType::Directory {
        return Err(OpError::new(OpErrorKind::Refused, "不是文件夹"));
    }
    let mut total = FolderSize::default();
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        if token.is_cancelled() {
            total.incomplete = true;
            return Ok(total);
        }
        let Ok(enumerator) = dir.enumerate_children(
            "standard::size,standard::type",
            gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
            gio::Cancellable::NONE,
        ) else {
            total.incomplete = true;
            continue;
        };
        loop {
            match enumerator.next_file(gio::Cancellable::NONE) {
                Ok(Some(child)) => {
                    total.items += 1;
                    match child.file_type() {
                        gio::FileType::Directory => stack.push(enumerator.child(&child)),
                        // 符号链接按链接本身的大小算，不跟进去（否则可能成环）。
                        _ => total.bytes += u64::try_from(child.size()).unwrap_or(0),
                    }
                }
                Ok(None) => break,
                Err(_) => {
                    total.incomplete = true;
                    break;
                }
            }
        }
        on_progress(total.bytes);
    }
    Ok(total)
}

/// [`folder_size_now`] 的异步版（`gio` 线程池；`token` 可以取消）。
pub async fn folder_size(uri: String, token: TransferToken) -> Result<FolderSize, OpError> {
    gio::spawn_blocking(move || folder_size_now(&uri, &token, &mut |_| {}))
        .await
        .unwrap_or_else(|payload| Err(super::error::panic_error(payload)))
}

/// `unix::mode` → `rwxr-xr-x`。
fn permission_string(mode: u32) -> Option<String> {
    (mode != 0).then(|| {
        let bits = [
            (0o400, 'r'),
            (0o200, 'w'),
            (0o100, 'x'),
            (0o040, 'r'),
            (0o020, 'w'),
            (0o010, 'x'),
            (0o004, 'r'),
            (0o002, 'w'),
            (0o001, 'x'),
        ];
        let mut text = String::with_capacity(9);
        for (mask, ch) in bits {
            text.push(if mode & mask != 0 { ch } else { '-' });
        }
        text
    })
}

fn time(info: &gio::FileInfo, attribute: &str) -> Option<i64> {
    #[allow(clippy::cast_possible_wrap)]
    info.has_attribute(attribute)
        .then(|| info.attribute_uint64(attribute) as i64)
}

fn non_empty(value: Option<glib::GString>) -> Option<String> {
    value
        .map(|text| text.to_string())
        .filter(|text| !text.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "mojia-inspect-{}-{}-{tag}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or_default()
            ));
            std::fs::create_dir_all(&path).expect("建临时目录");
            Self(path)
        }

        fn uri_of(&self, name: &str) -> String {
            glib::filename_to_uri(self.0.join(name), None::<&str>)
                .unwrap()
                .to_string()
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn file_details_have_size_and_permissions() {
        let dir = TempDir::new("file");
        std::fs::write(dir.0.join("a.txt"), b"hello").expect("写");
        let details = details_now(&dir.uri_of("a.txt")).expect("读属性");
        assert_eq!(details.size, Some(5));
        assert_eq!(details.kind, "文件");
        assert!(details
            .permissions
            .as_deref()
            .is_some_and(|text| text.len() == 9));
        assert!(details.owner.is_some());
        assert!(!details.type_label.is_empty());
    }

    #[test]
    fn folder_details_have_no_size() {
        let dir = TempDir::new("folder");
        std::fs::create_dir(dir.0.join("sub")).expect("建目录");
        let details = details_now(&dir.uri_of("sub")).expect("读属性");
        assert_eq!(details.kind, "文件夹");
        assert_eq!(details.size, None);
    }

    #[test]
    fn symlinks_report_their_target() {
        let dir = TempDir::new("link");
        std::fs::write(dir.0.join("target.txt"), b"x").expect("写");
        std::os::unix::fs::symlink("target.txt", dir.0.join("link")).expect("建链接");
        let details = details_now(&dir.uri_of("link")).expect("读属性");
        assert_eq!(details.symlink_target.as_deref(), Some("target.txt"));
    }

    #[test]
    fn folder_size_is_recursive_and_counted() {
        let dir = TempDir::new("size");
        std::fs::create_dir_all(dir.0.join("a/b")).expect("建目录");
        std::fs::write(dir.0.join("a/x.txt"), vec![0u8; 100]).expect("写");
        std::fs::write(dir.0.join("a/b/y.txt"), vec![0u8; 50]).expect("写");
        let token = TransferToken::new();
        let size = folder_size_now(&dir.uri_of(""), &token, &mut |_| {}).expect("统计");
        assert_eq!(size.bytes, 150);
        assert_eq!(size.items, 4, "a、b 两个目录 + 两个文件");
        assert!(!size.incomplete);
    }

    #[test]
    fn cancelled_size_is_marked_incomplete() {
        let dir = TempDir::new("cancel");
        for index in 0..50 {
            std::fs::create_dir_all(dir.0.join(format!("d{index}"))).expect("建目录");
            std::fs::write(dir.0.join(format!("d{index}/f.txt")), vec![0u8; 10]).expect("写");
        }
        let token = TransferToken::new();
        let mut seen = 0;
        let size = folder_size_now(&dir.uri_of(""), &token, &mut |_| {
            seen += 1;
            if seen == 1 {
                token.cancel();
            }
        })
        .expect("统计");
        assert!(size.incomplete, "取消后要标成不完整");
    }

    #[test]
    fn permission_string_is_formatted() {
        assert_eq!(permission_string(0o755).as_deref(), Some("rwxr-xr-x"));
        assert_eq!(permission_string(0o644).as_deref(), Some("rw-r--r--"));
        assert_eq!(permission_string(0), None);
    }

    #[test]
    fn non_directories_are_refused() {
        let dir = TempDir::new("refuse");
        std::fs::write(dir.0.join("a.txt"), b"x").expect("写");
        let token = TransferToken::new();
        assert!(folder_size_now(&dir.uri_of("a.txt"), &token, &mut |_| {}).is_err());
    }
}
