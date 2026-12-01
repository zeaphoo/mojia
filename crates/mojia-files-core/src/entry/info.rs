//! `GFileInfo` → [`Entry`]：全仓唯一的转换点。
//!
//! 与 `openxplorer` 的 `entry/info.rs` 同一条纪律：**这里不查询、不 stat、不挂载**，
//! 只读后端已经报上来的属性；缺了就用 MIME 猜测兜底。

use gio::prelude::*;

use super::attributes::{boolean, string, time};
use super::classify::{kind_from_file_type, type_label};
use super::{Entry, EntryKind};

/// 用一条已查询的 `GFileInfo` 构造 [`Entry`]。
pub fn entry_from_info(file: &gio::File, info: &gio::FileInfo) -> Entry {
    let kind = kind_from_file_type(info.file_type());
    let name = display_name(file, info);
    let content_type = content_type(info, &name);
    let is_symlink = info.is_symlink();
    let type_label = type_label(kind, content_type.as_deref(), is_symlink);
    Entry {
        uri: file.uri().to_string(),
        sort_key: name.as_str().into(),
        name,
        kind,
        size: if kind == EntryKind::Directory {
            None
        } else {
            Some(u64::try_from(info.size()).unwrap_or(0))
        },
        modified: time(info, "time::modified"),
        content_type,
        type_label,
        icon_names: icon_names(info),
        is_hidden: info.is_hidden(),
        is_symlink,
        can_rename: boolean(info, "access::can-rename"),
        can_trash: boolean(info, "access::can-trash"),
        can_delete: boolean(info, "access::can-delete"),
        can_write: boolean(info, "access::can-write"),
        trash_orig_path: string(info, "trash::orig-path"),
        trash_deletion_date: time(info, "trash::deletion-date"),
    }
}

/// 显示名：优先后端给的 `display-name`，其次文件名，最后 URI 尾巴。
fn display_name(file: &gio::File, info: &gio::FileInfo) -> String {
    if let Some(name) = string(info, "standard::display-name") {
        return name;
    }
    let name = info.name();
    if !name.as_os_str().is_empty() {
        return name.to_string_lossy().into_owned();
    }
    if let Some(base) = file.basename() {
        return base.to_string_lossy().into_owned();
    }
    file.uri().to_string()
}

/// MIME：`content-type` → `fast-content-type`（gvfs 网络后端常常只给这个）→ 按名字猜。
fn content_type(info: &gio::FileInfo, name: &str) -> Option<String> {
    if let Some(content_type) = string(info, "standard::content-type") {
        return Some(content_type);
    }
    if let Some(content_type) = string(info, "standard::fast-content-type") {
        return Some(content_type);
    }
    let (guessed, _certain) = gio::content_type_guess(Some(name), None::<&[u8]>);
    let guessed = guessed.to_string();
    (!guessed.is_empty()).then_some(guessed)
}

/// 图标名：后端给的 `GThemedIcon` 名优先，其次按 MIME 取通用图标名。
fn icon_names(info: &gio::FileInfo) -> Vec<String> {
    if let Some(icon) = info.icon() {
        if let Ok(themed) = icon.downcast::<gio::ThemedIcon>() {
            let names: Vec<String> = themed.names().iter().map(|name| name.to_string()).collect();
            if !names.is_empty() {
                return names;
            }
        }
    }
    let content_type = string(info, "standard::content-type")
        .or_else(|| string(info, "standard::fast-content-type"));
    let Some(content_type) = content_type else {
        return Vec::new();
    };
    gio::content_type_get_generic_icon_name(&content_type)
        .map(|name| vec![name.to_string()])
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::EntryKind;

    fn info(name: &str, content_type: &str, size: u64) -> gio::FileInfo {
        let info = gio::FileInfo::new();
        info.set_name(name);
        info.set_display_name(name);
        info.set_content_type(content_type);
        info.set_size(i64::try_from(size).unwrap_or(i64::MAX));
        info.set_file_type(gio::FileType::Regular);
        info.set_is_hidden(false);
        info
    }

    #[test]
    fn regular_file_becomes_an_entry() {
        let file = gio::File::for_uri("file:///tmp/report.pdf");
        let entry = entry_from_info(&file, &info("report.pdf", "application/pdf", 42));
        assert_eq!(entry.name, "report.pdf");
        assert_eq!(entry.uri, "file:///tmp/report.pdf");
        assert_eq!(entry.kind, EntryKind::File);
        assert_eq!(entry.size, Some(42));
        assert!(!entry.size_text().is_empty());
        assert!(!entry.is_dir());
        assert!(entry.can_trash.is_none(), "后端没报就不猜");
        assert_eq!(entry.icon_names, vec!["x-office-document".to_string()]);
    }

    #[test]
    fn directories_have_no_size() {
        let file = gio::File::for_uri("file:///tmp/src");
        let info = info("src", "inode/directory", 4096);
        info.set_file_type(gio::FileType::Directory);
        let entry = entry_from_info(&file, &info);
        assert!(entry.is_dir());
        assert_eq!(entry.size, None);
        assert_eq!(entry.type_label, "文件夹");
    }

    #[test]
    fn missing_content_type_falls_back_to_the_name() {
        let file = gio::File::for_uri("file:///tmp/notes.txt");
        let info = info("notes.txt", "", 10);
        info.remove_attribute("standard::content-type");
        let entry = entry_from_info(&file, &info);
        assert_eq!(entry.content_type.as_deref(), Some("text/plain"));
    }

    #[test]
    fn reported_access_flags_are_kept() {
        let file = gio::File::for_uri("file:///tmp/x");
        let info = info("x", "text/plain", 1);
        info.set_attribute_boolean("access::can-trash", true);
        info.set_attribute_boolean("access::can-delete", false);
        let entry = entry_from_info(&file, &info);
        assert_eq!(entry.can_trash, Some(true));
        assert_eq!(entry.can_delete, Some(false));
    }

    #[test]
    fn trash_entries_keep_their_origin() {
        let file = gio::File::for_uri("trash:///report.pdf");
        let info = info("report.pdf", "application/pdf", 8);
        info.set_attribute_string("trash::orig-path", "/home/u/report.pdf");
        info.set_attribute_uint64("trash::deletion-date", 1_700_000_000);
        let entry = entry_from_info(&file, &info);
        assert_eq!(entry.trash_orig_path.as_deref(), Some("/home/u/report.pdf"));
        assert_eq!(entry.trash_deletion_date, Some(1_700_000_000));
    }
}
