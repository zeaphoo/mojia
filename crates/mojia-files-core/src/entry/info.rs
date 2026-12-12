//! `mojia_vfs::FileInfo` → [`Entry`]：全仓唯一的转换点。
//!
//! 与 `openxplorer` 的 `entry/info.rs` 同一条纪律：**这里不查询、不 stat、不挂载**，
//! 只读 VFS 已经报上来的属性；缺了就用扩展名兜底。

use super::classify::{guess_content_type, icon_names, kind_from_vfs, type_label};
use super::{Entry, EntryKind};

/// 用一条 VFS 属性构造 [`Entry`]。`uri` 是这个条目自己的地址。
pub fn entry_from_info(uri: String, info: &mojia_vfs::FileInfo) -> Entry {
    let kind = kind_from_vfs(info.kind);
    let is_symlink = info.kind == mojia_vfs::EntryKind::Symlink;
    // 后端给的 MIME 优先；本地后端不填，就按扩展名猜
    let content_type = info
        .content_type
        .clone()
        .or_else(|| guess_content_type(&info.name));
    let perms = info.perms;
    Entry {
        id: info.id.clone(),
        uri,
        sort_key: info.name.as_str().into(),
        name: info.name.clone(),
        kind,
        size: if kind == EntryKind::Directory {
            None
        } else {
            info.size
        },
        modified: info.mtime.map(|t| t.secs),
        content_type: content_type.clone(),
        type_label: type_label(kind, content_type.as_deref(), is_symlink),
        icon_names: info
            .icon
            .as_ref()
            .map(|icon| vec![icon.clone()])
            .unwrap_or_else(|| icon_names(kind, content_type.as_deref(), is_symlink)),
        is_hidden: info.name.starts_with('.'),
        is_symlink,
        // VFS 的 `Perms` 是条目级"我现在能不能"，直接对应到界面那四个开关
        can_rename: Some(perms.contains(mojia_vfs::Perms::RENAME)),
        can_trash: Some(perms.contains(mojia_vfs::Perms::TRASH)),
        can_delete: Some(perms.contains(mojia_vfs::Perms::DELETE)),
        can_write: Some(perms.contains(mojia_vfs::Perms::WRITE)),
        trash_orig_path: None,
        trash_deletion_date: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mojia_vfs::{EntryKind as VfsKind, FileId, FileInfo, Perms, Timestamp};

    fn info(name: &str, kind: VfsKind) -> FileInfo {
        FileInfo {
            id: FileId::from_u64(7),
            name: name.to_string(),
            kind,
            size: Some(1234),
            mtime: Some(Timestamp::new(1_700_000_000, 0)),
            content_type: None,
            icon: None,
            perms: Perms::READ | Perms::WRITE | Perms::RENAME | Perms::DELETE,
            target: None,
            mode: None,
            owner: None,
            group: None,
        }
    }

    #[test]
    fn file_entries_carry_identity_and_metadata() {
        let e = entry_from_info(
            "file:///tmp/report.pdf".into(),
            &info("report.pdf", VfsKind::File),
        );
        assert_eq!(e.name, "report.pdf");
        assert_eq!(e.kind, EntryKind::File);
        assert_eq!(e.size, Some(1234));
        assert_eq!(e.modified, Some(1_700_000_000));
        assert_eq!(e.id, FileId::from_u64(7));
        // 没有后端 MIME 时按扩展名兜底
        assert_eq!(e.content_type.as_deref(), Some("application/pdf"));
        assert_eq!(e.type_label, "PDF 文档");
        assert_eq!(e.icon_name(), Some("x-office-document"));
        assert_eq!(e.can_rename, Some(true));
        assert_eq!(e.can_trash, Some(false));
    }

    #[test]
    fn directories_have_no_size() {
        let e = entry_from_info("file:///tmp/src".into(), &info("src", VfsKind::Dir));
        assert!(e.is_dir());
        assert_eq!(e.size, None);
        assert_eq!(e.icon_name(), Some("folder"));
    }

    #[test]
    fn hidden_and_symlink_flags() {
        let hidden = entry_from_info(
            "file:///tmp/.bashrc".into(),
            &info(".bashrc", VfsKind::File),
        );
        assert!(hidden.is_hidden);
        let link = entry_from_info("file:///tmp/l".into(), &info("l", VfsKind::Symlink));
        assert!(link.is_symlink);
        assert_eq!(link.type_label, "链接");
    }

    #[test]
    fn backend_supplied_type_and_icon_win() {
        let mut i = info("weird", VfsKind::File);
        i.content_type = Some("application/x-mojia".into());
        i.icon = Some("mojia-app".into());
        let e = entry_from_info("file:///tmp/weird".into(), &i);
        assert_eq!(e.content_type.as_deref(), Some("application/x-mojia"));
        assert_eq!(e.icon_name(), Some("mojia-app"));
    }
}
