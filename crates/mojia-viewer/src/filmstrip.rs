//! 底部胶片条：同目录图片的缩略图，点一下就切过去。
//!
//! 只做 V1 需要的部分：横向一排、当前项高亮、点选切换、滚到可见。
//! **不做虚拟化** —— 超过 [`MAX_ITEMS`] 张时只渲染当前项附近的窗口
//! （一个目录几千张图时，几千个 widget 会让"打开"变慢；V1 用滑动窗口绕开）。

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk::prelude::*;

/// 缩略图边长（逻辑像素）。
pub const THUMB: i32 = 64;
/// 相邻两项的间距（与 `style.css` 里的 margin 对应）。
const GAP: i32 = 6;
/// 同时渲染的上限（超出就只渲染当前附近的窗口）。
pub const MAX_ITEMS: usize = 400;

/// 点选回调（下标）。起个名字，免得 clippy 嫌类型太长。
type ActivateCallback = Rc<dyn Fn(usize)>;

struct Item {
    path: PathBuf,
    picture: gtk::Picture,
    button: gtk::Button,
}

pub struct Filmstrip {
    scroller: gtk::ScrolledWindow,
    row: gtk::Box,
    items: RefCell<Vec<Item>>,
    entries: RefCell<Vec<PathBuf>>,
    /// 渲染窗口的起点（`MAX_ITEMS` 截断时非 0）
    offset: Cell<usize>,
    current: Cell<usize>,
    requested: RefCell<HashSet<PathBuf>>,
    on_activate: RefCell<Option<ActivateCallback>>,
}

impl Filmstrip {
    pub fn new() -> Self {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, GAP);
        row.add_css_class("filmstrip-row");
        row.set_margin_start(6);
        row.set_margin_end(6);
        row.set_margin_top(4);
        row.set_margin_bottom(4);

        let scroller = gtk::ScrolledWindow::new();
        scroller.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Never);
        scroller.set_child(Some(&row));
        scroller.set_propagate_natural_height(true);
        scroller.set_vexpand(false);
        scroller.add_css_class("filmstrip");

        Self {
            scroller,
            row,
            items: RefCell::new(Vec::new()),
            entries: RefCell::new(Vec::new()),
            offset: Cell::new(0),
            current: Cell::new(0),
            requested: RefCell::new(HashSet::new()),
            on_activate: RefCell::new(None),
        }
    }

    pub fn widget(&self) -> &gtk::ScrolledWindow {
        &self.scroller
    }

    pub fn connect_activate(&self, callback: impl Fn(usize) + 'static) {
        *self.on_activate.borrow_mut() = Some(Rc::new(callback));
    }

    /// 同步列表与当前项：列表变了就重建（缩略图要重新请求），否则只动高亮。
    pub fn sync(&self, entries: &[PathBuf], current: usize) {
        let same = {
            let existing = self.entries.borrow();
            existing.len() == entries.len() && existing.iter().zip(entries).all(|(a, b)| a == b)
        };
        if !same {
            self.rebuild(entries);
        }
        self.set_current(current);
    }

    fn rebuild(&self, entries: &[PathBuf]) {
        while let Some(child) = self.row.first_child() {
            self.row.remove(&child);
        }
        self.items.borrow_mut().clear();
        self.requested.borrow_mut().clear();

        // 截断：只渲染当前项附近的窗口（见模块注释）
        let start = self.current.get().saturating_sub(MAX_ITEMS / 2);
        let start = start.min(entries.len().saturating_sub(MAX_ITEMS));
        let end = (start + MAX_ITEMS).min(entries.len());
        self.offset.set(start);

        {
            let mut items = self.items.borrow_mut();
            for (index, path) in entries.iter().enumerate().take(end).skip(start) {
                let picture = gtk::Picture::new();
                picture.set_content_fit(gtk::ContentFit::Contain);
                picture.set_size_request(THUMB, THUMB);
                picture.set_can_shrink(true);

                let button = gtk::Button::new();
                button.set_child(Some(&picture));
                button.add_css_class("flat");
                button.add_css_class("filmstrip-item");
                button.set_tooltip_text(Some(&file_name(path)));

                // 回调在 `connect_activate` 里已经装好（窗口先 connect 再 sync），
                // 这里直接克隆 Rc 给按钮；它捕获的是 `Weak<Window>`，不会形成环。
                let callback = self.on_activate.borrow().clone();
                button.connect_clicked(move |_| {
                    if let Some(callback) = &callback {
                        callback(index);
                    }
                });

                self.row.append(&button);
                items.push(Item {
                    path: path.clone(),
                    picture,
                    button,
                });
            }
        }
        self.entries.replace(entries.to_vec());
    }

    /// 高亮第 `index` 张并滚到可见。
    pub fn set_current(&self, index: usize) {
        self.current.set(index);
        let offset = self.offset.get();
        let items = self.items.borrow();
        for (item_index, item) in items.iter().enumerate() {
            let is_current = item_index + offset == index;
            if is_current {
                item.button.add_css_class("current");
            } else {
                item.button.remove_css_class("current");
            }
        }
        drop(items);
        self.scroll_to(index);
    }

    /// 需要请求缩略图的下标（当前 ± `radius`，且没请求过）。
    pub fn wanted(&self, current: usize, radius: usize) -> Vec<(usize, PathBuf)> {
        let entries = self.entries.borrow();
        if entries.is_empty() {
            return Vec::new();
        }
        let (start, end) = (
            self.offset.get(),
            self.offset.get() + self.items.borrow().len(),
        );
        let from = current.saturating_sub(radius).max(start);
        let to = (current + radius + 1).min(entries.len()).min(end);
        let mut requested = self.requested.borrow_mut();
        let mut wanted = Vec::new();
        for index in from..to {
            let path = &entries[index];
            if requested.insert(path.clone()) {
                wanted.push((index, path.clone()));
            }
        }
        wanted
    }

    /// 缩略图到了：按路径找项填进去（找不到就丢弃 —— 用户可能已经翻走了）。
    pub fn set_thumb(&self, path: &Path, texture: &gtk::gdk::Texture) {
        for item in self.items.borrow().iter() {
            if item.path == path {
                item.picture.set_paintable(Some(texture));
                return;
            }
        }
    }

    /// 当前高亮项（自检用）。
    pub fn current_index(&self) -> usize {
        self.current.get()
    }

    /// 渲染了多少项（自检用）。
    pub fn len(&self) -> usize {
        self.items.borrow().len()
    }

    /// 第 `index` 项已经收到缩略图了吗（自检用：验证"缩略图真的画上去了"）。
    pub fn has_thumb(&self, index: usize) -> bool {
        let item_index = index.wrapping_sub(self.offset.get());
        self.items
            .borrow()
            .get(item_index)
            .map(|item| item.picture.paintable().is_some())
            .unwrap_or(false)
    }

    fn scroll_to(&self, index: usize) {
        let offset = self.offset.get();
        let Some(item_index) = index.checked_sub(offset) else {
            return;
        };
        if item_index >= self.items.borrow().len() {
            return;
        }
        let adjustment = self.scroller.hadjustment();
        let step = f64::from(THUMB + GAP + 12); // 12 ≈ button 内边距
        let target = (item_index as f64 * step - (adjustment.page_size() - step) / 2.0).clamp(
            adjustment.lower(),
            (adjustment.upper() - adjustment.page_size()).max(adjustment.lower()),
        );
        adjustment.set_value(target);
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}
