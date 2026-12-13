//! hex 视图的虚拟化模型：`gio::ListModel` 按需给行文本（`docs/26` §6）。
//!
//! 关键点：`GtkListView` 只对**可见行**调 `item()`，所以这里可以老老实实地
//! "第 n 行 = 从偏移 n×16 读 16 字节格式化"，一行都不缓存——底下的
//! [`mojia_text_core::hex::Chunks`] 已经按 1 MiB 块缓存了字节。
//!
//! 这解决了 `GtkTextView` 方案的根本毛病：`n_items` 就是整个文件的行数，
//! 滚动条天然覆盖全文件，不存在"拖到底也只滚了一窗口"的问题。

use std::cell::{Cell, RefCell};

use gio::prelude::*;
use gio::subclass::prelude::*;

use mojia_text_core::hex;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct HexModel {
        pub(super) chunks: RefCell<Option<hex::Chunks>>,
        pub(super) rows: Cell<u64>,
        pub(super) width: Cell<usize>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for HexModel {
        const NAME: &'static str = "MojiaTextHexModel";
        type Type = super::HexModel;
        type Interfaces = (gio::ListModel,);
    }

    impl ObjectImpl for HexModel {}

    impl ListModelImpl for HexModel {
        fn item_type(&self) -> glib::Type {
            gtk::StringObject::static_type()
        }

        fn n_items(&self) -> u32 {
            // `GtkListView` 的索引是 u32：超过 4G 行（≈64 GiB）的文件会被截断。
            // 这个上限写在文档里（docs/26 §6.2），v1 不做分卷。
            u32::try_from(self.rows.get()).unwrap_or(u32::MAX)
        }

        fn item(&self, position: u32) -> Option<glib::Object> {
            let mut chunks = self.chunks.borrow_mut();
            let chunks = chunks.as_mut()?;
            let row = position as u64;
            let text = match chunks.row_text(row) {
                Ok(text) => text,
                Err(error) => {
                    tracing::warn!(row, %error, "hex 行读取失败，显示占位");
                    format!("{:08x}  <读取失败：{error}>", hex::row_offset(row))
                }
            };
            Some(gtk::StringObject::new(&text).upcast())
        }
    }
}

glib::wrapper! {
    /// 只读 hex 行模型。
    pub struct HexModel(ObjectSubclass<imp::HexModel>) @implements gio::ListModel;
}

impl HexModel {
    /// 用已经打开的分块读取器建模型。
    pub fn new(chunks: hex::Chunks, len: u64) -> Self {
        let model: Self = glib::Object::builder().build();
        let imp = model.imp();
        imp.rows.set(hex::total_rows(len));
        imp.width.set(hex::offset_width(len));
        *imp.chunks.borrow_mut() = Some(chunks);
        model
    }

    /// 总行数。
    pub fn rows(&self) -> u64 {
        self.imp().rows.get()
    }

    /// 第 `row` 行的文本（自检与复制用）。
    pub fn row_text(&self, row: u64) -> Option<String> {
        use gtk::prelude::*;
        let item = self.item(row.min(u32::MAX as u64) as u32)?;
        item.downcast::<gtk::StringObject>()
            .ok()
            .map(|object| object.string().to_string())
    }
}
