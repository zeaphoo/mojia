//! 类型判定与"类型"列的文案。
//!
//! 文件夹/符号链接用我们自己的词；普通文件用共享 MIME 数据库的本地化描述
//! （`g_content_type_get_description`），所以中文环境里是"PNG 图像""PDF 文档"这类
//! 与 Nautilus 一致的文案，而不必自己维护一张映射表。

use super::{Entry, EntryKind};

/// 从 `standard::type` 得到 [`EntryKind`]。
pub fn kind_from_file_type(file_type: gio::FileType) -> EntryKind {
    match file_type {
        gio::FileType::Directory => EntryKind::Directory,
        gio::FileType::Regular => EntryKind::File,
        gio::FileType::SymbolicLink => EntryKind::Symlink,
        _ => EntryKind::Other,
    }
}

/// "类型"列的文字。
pub fn type_label(kind: EntryKind, content_type: Option<&str>, is_symlink: bool) -> String {
    if is_symlink {
        return "链接".to_string();
    }
    match kind {
        EntryKind::Directory => "文件夹".to_string(),
        EntryKind::Symlink => "链接".to_string(),
        EntryKind::Other => "特殊文件".to_string(),
        EntryKind::File => {
            let Some(content_type) = content_type else {
                return "未知类型".to_string();
            };
            let description = gio::content_type_get_description(content_type);
            let description = description.trim();
            if description.is_empty() {
                content_type.to_string()
            } else {
                description.to_string()
            }
        }
    }
}

/// 判定一条已经拿到 MIME 的条目（测试与 `info.rs` 共用）。
pub fn classify(entry: &Entry) -> String {
    type_label(entry.kind, entry.content_type.as_deref(), entry.is_symlink)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_are_labelled() {
        assert_eq!(
            type_label(EntryKind::Directory, Some("inode/directory"), false),
            "文件夹"
        );
    }

    #[test]
    fn symlinks_win_over_content_type() {
        assert_eq!(
            type_label(EntryKind::File, Some("text/plain"), true),
            "链接"
        );
    }

    #[test]
    fn files_use_the_shared_mime_description() {
        let text = type_label(EntryKind::File, Some("text/plain"), false);
        assert!(!text.trim().is_empty());
        assert_ne!(text, "未知类型");
    }

    #[test]
    fn unknown_content_type_is_named() {
        assert_eq!(type_label(EntryKind::File, None, false), "未知类型");
    }

    #[test]
    fn file_types_map() {
        assert_eq!(
            kind_from_file_type(gio::FileType::Directory),
            EntryKind::Directory
        );
        assert_eq!(kind_from_file_type(gio::FileType::Regular), EntryKind::File);
        assert_eq!(
            kind_from_file_type(gio::FileType::SymbolicLink),
            EntryKind::Symlink
        );
        assert_eq!(
            kind_from_file_type(gio::FileType::Special),
            EntryKind::Other
        );
    }
}
