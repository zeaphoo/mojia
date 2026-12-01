//! 排序器：把 core 的比较器包成 `GtkCustomSorter`。
//!
//! 为什么不用 `GtkSortListModel` 的内建 sorter（`StringSorter` 之类）：它们只能
//! 绑 GObject 属性，而我们的排序键（locale 折叠密钥、目录优先、稳定兜底）在 core 里
//! 已经算好了，`CustomSorter` 才能直接把 `core::sort::compare` 接上。
//!
//! 为什么不自己实现 `GtkSorter` 子类：gtk4-rs 0.11 没有为 `GtkSorter` 提供
//! `IsImplementable`（`GtkFilter` 同理），Rust 侧实现不了这两个接口 —— 参考工程的
//! `folder_view/model/sorters.rs` 用的也是 `CustomSorter`，结论一致。
//!
//! 这里**没有单测**：`CustomSorter::new` 要求 GTK 已初始化（需要 display）。
//! 比较逻辑本身在 `mojia_files_core::sort`，那边有 5 个单测。

use std::cell::Cell;
use std::rc::Rc;

use gtk::prelude::*;
use mojia_files_core::sort::{compare, SortSpec};

use crate::model::FileItem;

/// 一个参数可换的排序器。
#[derive(Clone)]
pub struct FolderSorter {
    sorter: gtk::CustomSorter,
    spec: Rc<Cell<SortSpec>>,
}

impl FolderSorter {
    /// 按 `spec` 建排序器。
    pub fn new(spec: SortSpec) -> Self {
        let shared = Rc::new(Cell::new(spec));
        let current = shared.clone();
        let sorter = gtk::CustomSorter::new(move |first, second| {
            let (Some(first), Some(second)) = (
                first.downcast_ref::<FileItem>(),
                second.downcast_ref::<FileItem>(),
            ) else {
                return gtk::Ordering::Equal;
            };
            compare(&first.entry(), &second.entry(), &current.get()).into()
        });
        Self {
            sorter,
            spec: shared,
        }
    }

    /// 给 `SortListModel` 用的 `GtkSorter`。
    pub fn sorter(&self) -> &gtk::CustomSorter {
        &self.sorter
    }

    /// 当前参数。
    pub fn spec(&self) -> SortSpec {
        self.spec.get()
    }

    /// 换参数并让模型重排（不重建模型，滚动位置与焦点都保得住）。
    pub fn set_spec(&self, spec: SortSpec) {
        if self.spec.get() == spec {
            return;
        }
        self.spec.set(spec);
        self.sorter.changed(gtk::SorterChange::Different);
    }
}
