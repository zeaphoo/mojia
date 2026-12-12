//! 排序：目录优先 + locale 感知的名称序 + 稳定的兜底。
//!
//! 名称序不自己写"自然排序"：`Entry::sort_key` 是 GLib 的
//! `g_utf8_collate_key_for_filename`，它已经处理了数字自然序（`file2` < `file10`）、
//! 变音符号与大小写，并且**在枚举线程上就算好了**（比较时不再分配）。

use std::cmp::Ordering;

use crate::entry::Entry;

/// 按什么排。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    /// 名称。
    Name,
    /// 大小。
    Size,
    /// 类型。
    Type,
    /// 修改时间。
    Modified,
}

/// 一套排序参数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SortSpec {
    /// 主键。
    pub key: SortKey,
    /// 反向（目录仍然在前，与 Nautilus 一致）。
    pub reverse: bool,
    /// 目录优先。
    pub folders_first: bool,
}

impl Default for SortSpec {
    fn default() -> Self {
        Self {
            key: SortKey::Name,
            reverse: false,
            folders_first: true,
        }
    }
}

impl SortSpec {
    /// 换主键，保留其余设置。
    pub fn with_key(self, key: SortKey) -> Self {
        Self { key, ..self }
    }
}

/// 比较两条目。**必须是全序**，否则 `SortListModel` 的行为会漂。
pub fn compare(a: &Entry, b: &Entry, spec: &SortSpec) -> Ordering {
    if spec.folders_first {
        match (a.is_dir(), b.is_dir()) {
            (true, false) => return Ordering::Less,
            (false, true) => return Ordering::Greater,
            _ => {}
        }
    }
    let primary = match spec.key {
        SortKey::Name => a.sort_key.cmp(&b.sort_key),
        SortKey::Size => a.size.unwrap_or(0).cmp(&b.size.unwrap_or(0)),
        SortKey::Type => a
            .type_label
            .cmp(&b.type_label)
            .then_with(|| a.sort_key.cmp(&b.sort_key)),
        SortKey::Modified => a.modified.unwrap_or(0).cmp(&b.modified.unwrap_or(0)),
    };
    let primary = if spec.reverse {
        primary.reverse()
    } else {
        primary
    };
    // 兜底保证全序：同大小/同时间的条目按名称、再按 uri 稳定排列。
    primary
        .then_with(|| a.sort_key.cmp(&b.sort_key))
        .then_with(|| a.uri.cmp(&b.uri))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::EntryKind;

    fn entry(kind: EntryKind, name: &str, size: u64, modified: i64, type_label: &str) -> Entry {
        Entry {
            id: mojia_vfs::FileId::from_u64(0),
            uri: format!("file:///tmp/{name}"),
            name: name.to_string(),
            sort_key: name.into(),
            kind,
            size: if kind == EntryKind::Directory {
                None
            } else {
                Some(size)
            },
            modified: Some(modified),
            content_type: None,
            type_label: type_label.to_string(),
            icon_names: Vec::new(),
            is_hidden: false,
            is_symlink: false,
            can_rename: None,
            can_trash: None,
            can_delete: None,
            can_write: None,
            trash_orig_path: None,
            trash_deletion_date: None,
        }
    }

    fn names(rows: &[&Entry], spec: &SortSpec) -> Vec<String> {
        let mut sorted = rows.to_vec();
        sorted.sort_by(|a, b| compare(a, b, spec));
        sorted.iter().map(|row| row.name.clone()).collect()
    }

    #[test]
    fn folders_come_first_even_when_reversed() {
        let dir = entry(EntryKind::Directory, "zzz", 0, 0, "文件夹");
        let file = entry(EntryKind::File, "aaa", 0, 0, "文本");
        let spec = SortSpec {
            reverse: true,
            ..SortSpec::default()
        };
        assert_eq!(names(&[&file, &dir], &spec), vec!["zzz", "aaa"]);
    }

    #[test]
    fn names_sort_naturally_by_collation_key() {
        let two = entry(EntryKind::File, "file2", 0, 0, "文本");
        let ten = entry(EntryKind::File, "file10", 0, 0, "文本");
        assert_eq!(
            names(&[&ten, &two], &SortSpec::default()),
            vec!["file2", "file10"]
        );
    }

    #[test]
    fn size_and_time_sort_with_reverse() {
        let small = entry(EntryKind::File, "small", 10, 100, "文本");
        let big = entry(EntryKind::File, "big", 99, 200, "文本");
        let by_size = SortSpec {
            key: SortKey::Size,
            ..SortSpec::default()
        };
        assert_eq!(names(&[&big, &small], &by_size), vec!["small", "big"]);
        let by_size_desc = SortSpec {
            reverse: true,
            ..by_size
        };
        assert_eq!(names(&[&small, &big], &by_size_desc), vec!["big", "small"]);
        let by_time = SortSpec {
            key: SortKey::Modified,
            ..SortSpec::default()
        };
        assert_eq!(names(&[&big, &small], &by_time), vec!["small", "big"]);
    }

    #[test]
    fn equal_keys_fall_back_to_name_so_the_order_is_total() {
        let a = entry(EntryKind::File, "a", 5, 1, "文本");
        let b = entry(EntryKind::File, "b", 5, 1, "文本");
        let spec = SortSpec {
            key: SortKey::Size,
            ..SortSpec::default()
        };
        assert_eq!(names(&[&b, &a], &spec), vec!["a", "b"]);
        assert_eq!(names(&[&a, &b], &spec), vec!["a", "b"]);
    }
}

impl SortKey {
    /// "排序"菜单里的文字。
    pub fn label(self) -> &'static str {
        match self {
            SortKey::Name => "名称",
            SortKey::Size => "大小",
            SortKey::Type => "类型",
            SortKey::Modified => "修改时间",
        }
    }

    /// 菜单顺序。
    pub const ALL: [SortKey; 4] = [
        SortKey::Name,
        SortKey::Size,
        SortKey::Type,
        SortKey::Modified,
    ];
}

#[cfg(test)]
mod label_tests {
    use super::*;

    #[test]
    fn every_key_has_a_label_and_all_is_complete() {
        for key in SortKey::ALL {
            assert!(!key.label().is_empty());
        }
        assert_eq!(SortKey::ALL.len(), 4);
    }
}
