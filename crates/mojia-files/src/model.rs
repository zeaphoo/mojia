//! 列表行：`FileItem` 是给 GTK 用的 GObject 包装，里面只装 core 的 [`Entry`]。
//!
//! 这一层存在的唯一理由是 `GtkListView`/`GtkColumnView` 要求 `GListModel` 里是
//! `GObject`。行是**不可变**的：重命名/监控带来的变化用 `splice` 换掉整行，
//! 而不是原地改字段（否则要维护一堆属性通知）。

use gtk::subclass::prelude::*;
use mojia_files_core::entry::Entry;

mod imp {
    use std::cell::RefCell;

    use glib::subclass::prelude::*;
    use mojia_files_core::entry::Entry;

    /// `FileItem` 的私有数据。
    #[derive(Default)]
    pub struct FileItem {
        /// 行数据；构造时填好，之后只读。
        pub entry: RefCell<Option<Entry>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for FileItem {
        const NAME: &'static str = "MojiaFilesItem";
        type Type = super::FileItem;
        type ParentType = glib::Object;
    }

    impl ObjectImpl for FileItem {}
}

glib::wrapper! {
    /// 列表里的一行。
    pub struct FileItem(ObjectSubclass<imp::FileItem>);
}

impl FileItem {
    /// 用一条 `Entry` 造一行。
    pub fn new(entry: Entry) -> Self {
        let item: Self = glib::Object::new();
        item.imp().entry.replace(Some(entry));
        item
    }

    /// 借出这一行的数据。
    ///
    /// # Panics
    ///
    /// 只在内部状态被破坏时（空行）发生；`new` 之后必定有值。
    pub fn entry(&self) -> std::cell::Ref<'_, Entry> {
        std::cell::Ref::map(self.imp().entry.borrow(), |entry| {
            entry.as_ref().expect("FileItem 总是在构造时填入 Entry")
        })
    }

    /// 内部数据的可变借用（监控回调更新行时用）。
    pub fn with_entry_mut<R>(&self, f: impl FnOnce(&mut Entry) -> R) -> Option<R> {
        self.imp().entry.borrow_mut().as_mut().map(f)
    }
}

/// 建一个装 `FileItem` 的空模型。
pub fn new_store() -> gtk::gio::ListStore {
    gtk::gio::ListStore::new::<FileItem>()
}

#[cfg(test)]
mod tests {
    use gtk::prelude::*;

    use super::*;
    use mojia_files_core::entry::EntryKind;

    fn entry(name: &str) -> Entry {
        Entry {
            id: mojia_vfs::FileId::from_u64(name.len() as u64),
            uri: format!("file:///tmp/{name}"),
            name: name.to_string(),
            sort_key: name.into(),
            kind: EntryKind::File,
            size: Some(1),
            modified: Some(0),
            content_type: Some("text/plain".into()),
            type_label: "文本".into(),
            icon_names: vec!["text-x-generic".into()],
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
    fn item_keeps_its_entry() {
        let item = FileItem::new(entry("a.txt"));
        assert_eq!(item.entry().name, "a.txt");
        assert_eq!(item.entry().icon_name(), Some("text-x-generic"));
    }

    #[test]
    fn store_appends_and_counts() {
        let store = new_store();
        assert_eq!(store.n_items(), 0);
        store.append(&FileItem::new(entry("a")));
        store.append(&FileItem::new(entry("b")));
        assert_eq!(store.n_items(), 2);
        let first = store
            .item(0)
            .and_downcast::<FileItem>()
            .expect("是 FileItem");
        assert_eq!(first.entry().name, "a");
    }
}
