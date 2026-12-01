//! 过滤：隐藏项。
//!
//! 隐藏项在枚举时**照常列出**（core 的 `Entry::is_hidden`），由这个过滤器决定是否显示 ——
//! 于是 Ctrl+H 只是换一个布尔，不用重读目录（docs/20 §3.4）。
//!
//! 和 `sorter` 一样用 `GtkCustomFilter`：`GtkFilter` 在 gtk4-rs 0.11 里同样没有
//! `IsImplementable`，自己实现接口走不通。单测也放在 core（`is_hidden` 的判定），
//! 这里只在窗口里被组装。

use std::cell::Cell;
use std::rc::Rc;

use gtk::prelude::*;

use crate::model::FileItem;

/// 隐藏项过滤器。
#[derive(Clone)]
pub struct HiddenFilter {
    filter: gtk::CustomFilter,
    show_hidden: Rc<Cell<bool>>,
}

impl HiddenFilter {
    /// 默认隐藏隐藏项。
    pub fn new() -> Self {
        let show_hidden = Rc::new(Cell::new(false));
        let shared = show_hidden.clone();
        let filter = gtk::CustomFilter::new(move |object| {
            if shared.get() {
                return true;
            }
            object
                .downcast_ref::<FileItem>()
                .map(|item| !item.entry().is_hidden)
                .unwrap_or(true)
        });
        Self {
            filter,
            show_hidden,
        }
    }

    /// 当前设置。
    pub fn show_hidden(&self) -> bool {
        self.show_hidden.get()
    }

    /// 给 `FilterListModel` 用的 `GtkFilter`。
    pub fn filter(&self) -> &gtk::CustomFilter {
        &self.filter
    }

    /// 切换并通知模型重新过滤。
    pub fn set_show_hidden(&self, show_hidden: bool) {
        if self.show_hidden.get() == show_hidden {
            return;
        }
        self.show_hidden.set(show_hidden);
        self.filter.changed(gtk::FilterChange::Different);
    }
}

impl Default for HiddenFilter {
    fn default() -> Self {
        Self::new()
    }
}
