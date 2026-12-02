//! 一行条目（`Entry`）与枚举入口。
//!
//! 分工照 `openxplorer` 的 `ox-core::entry`（只借鉴设计）：
//!
//! - [`enumerate`]：阻塞枚举 + 读取线程 + 分批投递（`GFileInfo` 的转换**不在主循环**）；
//! - [`info`]：`GFileInfo` → [`Entry`]，全仓唯一的转换点；
//! - [`attributes`]：可选属性的读取（gvfs 后端常常缺属性）；
//! - [`classify`]：类型判定与"类型"列的文案。
//!
//! `Entry` 里的 `icon` 是 `gio::Icon` —— 这是唯一的 gio 类型泄漏，因为它就是
//! 图标的表示，GTK 直接吃（`gtk::Image::from_gicon`）。

pub mod attributes;
pub mod classify;
pub mod enumerate;
pub mod info;

pub use enumerate::{block_on, read_all, EntryError, EntryErrorKind, Listing, ListingHandle, Read};
pub use info::entry_from_info;

/// 枚举一个文件夹时请求的属性。
///
/// **故意不含 `thumbnail::*`**：GIO 会为枚举到的每一行（包括用户永远滚不到的）
/// 计算 URI 哈希并查缩略图缓存，实测 2 万个本地文件慢约 3 倍。
/// 缩略图在行被绑定时单独查，见 [`THUMBNAIL_ATTRIBUTES`]。
pub const ATTRIBUTES: &str = concat!(
    "standard::name,standard::display-name,standard::type,standard::is-hidden,",
    "standard::is-symlink,standard::size,standard::content-type,standard::fast-content-type,",
    "standard::is-virtual,standard::icon,time::modified,owner::user,owner::group,unix::mode,",
    "access::can-rename,access::can-trash,access::can-delete,access::can-write,",
    "trash::orig-path,trash::deletion-date",
);

/// 行被视图绑定时才查的缩略图属性。
pub const THUMBNAIL_ATTRIBUTES: &str = "thumbnail::path,thumbnail::is-valid,thumbnail::failed";

/// 条目是什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// 文件夹。
    Directory,
    /// 普通文件。
    File,
    /// 未被跟随的符号链接。
    Symlink,
    /// 套接字、设备节点等。
    Other,
}

/// 文件夹里的一行。
///
/// 只放"显示和排序需要"的字段：不缓存 `GFileInfo`（一万行里每行多几百字节），
/// 需要时用 [`Entry::uri`] 现造 `gio::File`。
#[derive(Debug, Clone)]
pub struct Entry {
    /// 完整 URI（本地就是 `file:///…`）。
    pub uri: String,
    /// 显示名。
    pub name: String,
    /// 名称的排序键（locale 感知的文件名折叠，见 `sort`）。
    pub sort_key: glib::FilenameCollationKey,
    /// 种类。
    pub kind: EntryKind,
    /// 字节数；目录为 `None`（不递归统计）。
    pub size: Option<u64>,
    /// 修改时间（Unix 秒）。
    pub modified: Option<i64>,
    /// MIME 类型。
    pub content_type: Option<String>,
    /// "类型"列的文案。
    pub type_label: String,
    /// 图标名（freedesktop 主题名，后端给的优先，其次按类型猜）。
    ///
    /// 存名字而不是 `gio::Icon`：`Entry` 必须是 `Send`（要过读取线程的通道），
    /// 而 GObject 不是；名字也让 core 保持"纯数据"。
    pub icon_names: Vec<String>,
    /// 隐藏项（`.` 开头或 backend 说隐藏）。
    pub is_hidden: bool,
    /// 符号链接。
    pub is_symlink: bool,
    /// 后端说能否重命名；`None` = 没报（操作自己判定）。
    pub can_rename: Option<bool>,
    /// 后端说能否移到回收站。
    pub can_trash: Option<bool>,
    /// 后端说能否永久删除。
    pub can_delete: Option<bool>,
    /// 后端说能否写入。
    pub can_write: Option<bool>,
    /// 回收站条目的原始路径（用于还原）。
    pub trash_orig_path: Option<String>,
    /// 回收站条目的删除时间（Unix 秒）。
    pub trash_deletion_date: Option<i64>,
}

impl Entry {
    /// 是不是文件夹。
    pub fn is_dir(&self) -> bool {
        self.kind == EntryKind::Directory
    }

    /// 大小的显示文字。
    pub fn size_text(&self) -> String {
        crate::format::size_text(self.size)
    }

    /// 修改时间的显示文字。
    pub fn modified_text(&self, now: i64) -> String {
        crate::format::modified_text(self.modified, now)
    }

    /// 本地路径（远程/虚拟位置返回 `None`）。
    pub fn path(&self) -> Option<std::path::PathBuf> {
        glib::filename_from_uri(&self.uri)
            .ok()
            .map(|(path, _)| path)
    }

    /// 现造 `gio::File`。
    pub fn file(&self) -> gio::File {
        gio::File::for_uri(&self.uri)
    }

    /// 父目录的 URI（纯字符串操作：`file:///tmp/a/b` → `file:///tmp/a`）。
    pub fn parent_uri(&self) -> Option<String> {
        let trimmed = self.uri.trim_end_matches('/');
        let index = trimmed.rfind('/')?;
        // `file:///tmp` 的父是 `file:///`，`file:///` 自己没有父。
        if trimmed[..index].ends_with("://") {
            return Some(format!("{}/", &trimmed[..index]));
        }
        (index > trimmed.find("://")? + 2).then(|| trimmed[..index].to_string())
    }

    /// 首选图标名（视图里的兜底顺序就按这个来）。
    pub fn icon_name(&self) -> Option<&str> {
        self.icon_names.first().map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn entry(kind: EntryKind, name: &str, size: Option<u64>) -> Entry {
        Entry {
            uri: format!("file:///tmp/{name}"),
            name: name.to_string(),
            sort_key: name.into(),
            kind,
            size,
            modified: None,
            content_type: None,
            type_label: String::new(),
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

    #[test]
    fn directory_has_no_size() {
        let dir = entry(EntryKind::Directory, "src", None);
        assert!(dir.is_dir());
        assert_eq!(dir.size_text(), "—");
    }

    #[test]
    fn attributes_never_ask_for_thumbnails() {
        assert!(!ATTRIBUTES.contains("thumbnail::"));
        assert!(THUMBNAIL_ATTRIBUTES.contains("thumbnail::path"));
    }

    #[test]
    fn parent_uri_is_derived_from_the_uri() {
        let file = entry(EntryKind::File, "a.txt", Some(1));
        assert_eq!(file.parent_uri().as_deref(), Some("file:///tmp"));
        let mut deep = file.clone();
        deep.uri = "file:///usr/share/icons/x.svg".to_string();
        assert_eq!(
            deep.parent_uri().as_deref(),
            Some("file:///usr/share/icons")
        );
        let mut top = file.clone();
        top.uri = "file:///tmp".to_string();
        assert_eq!(top.parent_uri().as_deref(), Some("file:///"));
    }

    #[test]
    fn local_entries_have_a_path() {
        let file = entry(EntryKind::File, "a.txt", Some(1));
        assert_eq!(file.path(), Some(Path::new("/tmp/a.txt").to_path_buf()));
    }
}
