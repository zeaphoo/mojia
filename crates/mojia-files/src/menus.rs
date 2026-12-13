//! "排序"弹出菜单：按哪一列、是否反向、目录是否优先。
//!
//! 不用 `GMenu`/`GAction`：那要 `gio::Menu`，而本 crate 刻意不直接调 gio 的
//! 非模型 API（见 docs/20 §4.6）。这里就是几个 `GtkToggleButton` + `GtkSwitch`，
//! 状态由窗口在切标签页/点表头时回灌（[`SortMenu::sync`]）。
//!
//! 为什么不用 `GtkMenuButton`：它会在子控件被点击后自己把 popover 关掉，
//! 于是"点一下排序方式，菜单消失、选项也没生效"的手感。这里用普通
//! `GtkToggleButton` + 自己控制的 `GtkPopover`。

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use mojia_files_core::sort::{SortKey, SortSpec};

/// 排序菜单。
/// 排序变化的回调（窗口在里面放自己的弱引用）。
type OnChange = Rc<RefCell<Option<Box<dyn Fn(SortSpec)>>>>;

pub struct SortMenu {
    /// 放在 headerbar 上的按钮。
    pub button: gtk::ToggleButton,
    popover: gtk::Popover,
    keys: Vec<(SortKey, gtk::ToggleButton)>,
    reverse: gtk::Switch,
    folders_first: gtk::Switch,
    /// 回灌状态时抑制回调。
    syncing: Cell<bool>,
    on_change: OnChange,
    /// 当前参数：`Rc` 是因为几个回调都要共享同一份（`Cell::clone` 只会复制值）。
    spec: Rc<Cell<SortSpec>>,
}

impl SortMenu {
    /// 建菜单（此时还没接回调，见 [`SortMenu::connect`]）。
    pub fn new() -> Self {
        let popover = gtk::Popover::new();
        popover.add_css_class("sort-popover");
        popover.set_offset(0, 4);

        let body = gtk::Box::new(gtk::Orientation::Vertical, 6);
        body.set_margin_top(8);
        body.set_margin_bottom(8);
        body.set_margin_start(10);
        body.set_margin_end(10);
        body.set_width_request(220);

        let heading = gtk::Label::new(Some("排序"));
        heading.set_xalign(0.0);
        heading.add_css_class("dim-label");
        body.append(&heading);

        let spec = SortSpec::default();
        let mut keys = Vec::new();
        let mut group_leader: Option<gtk::ToggleButton> = None;
        for key in SortKey::ALL {
            let button = gtk::ToggleButton::new();
            button.add_css_class("flat");
            button.set_halign(gtk::Align::Fill);
            let content = gtk::Label::new(Some(key.label()));
            content.set_xalign(0.0);
            button.set_child(Some(&content));
            button.set_active(spec.key == key);
            if let Some(leader) = &group_leader {
                button.set_group(Some(leader));
            } else {
                group_leader = Some(button.clone());
            }
            body.append(&button);
            keys.push((key, button));
        }

        body.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let reverse = switch_row(&body, "反向排序", spec.reverse);
        let folders_first = switch_row(&body, "文件夹优先", spec.folders_first);

        popover.set_child(Some(&body));
        let button = gtk::ToggleButton::builder()
            .icon_name("view-sort-descending-symbolic")
            .tooltip_text("排序方式")
            .build();
        popover.set_parent(&button);

        let this = Self {
            button,
            popover,
            keys,
            reverse,
            folders_first,
            syncing: Cell::new(false),
            on_change: OnChange::default(),
            spec: Rc::new(Cell::new(spec)),
        };
        this.connect_signals();
        this
    }

    /// 接上"排序变了"的回调。
    pub fn connect(&self, on_change: impl Fn(SortSpec) + 'static) {
        *self.on_change.borrow_mut() = Some(Box::new(on_change));
    }

    /// 把某个标签页的排序参数回灌到控件上（不触发回调）。
    pub fn sync(&self, spec: SortSpec) {
        self.syncing.set(true);
        self.spec.set(spec);
        for (key, button) in &self.keys {
            button.set_active(*key == spec.key);
        }
        self.reverse.set_active(spec.reverse);
        self.folders_first.set_active(spec.folders_first);
        self.syncing.set(false);
    }

    fn connect_signals(&self) {
        // 开合按钮 ↔ popover。
        {
            let popover = self.popover.clone();
            self.button.connect_toggled(move |button| {
                if button.is_active() {
                    popover.popup();
                } else {
                    popover.popdown();
                }
            });
        }
        {
            let button = self.button.clone();
            self.popover.connect_closed(move |_| {
                if button.is_active() {
                    button.set_active(false);
                }
            });
        }

        for (key, button) in &self.keys {
            let key = *key;
            let spec = self.spec.clone();
            let on_change = self.on_change.clone();
            let syncing = self.syncing.clone();
            button.connect_toggled(move |button| {
                if syncing.get() || !button.is_active() {
                    return;
                }
                let next = SortSpec { key, ..spec.get() };
                spec.set(next);
                if let Some(callback) = on_change.borrow().as_ref() {
                    callback(next);
                }
            });
        }
        {
            let spec = self.spec.clone();
            let on_change = self.on_change.clone();
            let syncing = self.syncing.clone();
            self.reverse.connect_state_set(move |_, active| {
                if !syncing.get() {
                    let next = SortSpec {
                        reverse: active,
                        ..spec.get()
                    };
                    spec.set(next);
                    if let Some(callback) = on_change.borrow().as_ref() {
                        callback(next);
                    }
                }
                glib::Propagation::Proceed
            });
        }
        {
            let spec = self.spec.clone();
            let on_change = self.on_change.clone();
            let syncing = self.syncing.clone();
            self.folders_first.connect_state_set(move |_, active| {
                if !syncing.get() {
                    let next = SortSpec {
                        folders_first: active,
                        ..spec.get()
                    };
                    spec.set(next);
                    if let Some(callback) = on_change.borrow().as_ref() {
                        callback(next);
                    }
                }
                glib::Propagation::Proceed
            });
        }
    }
}

impl Default for SortMenu {
    fn default() -> Self {
        Self::new()
    }
}

/// 一行"文字 + 开关"，返回开关。
fn switch_row(body: &gtk::Box, label: &str, active: bool) -> gtk::Switch {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let text = gtk::Label::new(Some(label));
    text.set_xalign(0.0);
    text.set_hexpand(true);
    let switch = gtk::Switch::new();
    switch.set_active(active);
    switch.set_valign(gtk::Align::Center);
    row.append(&text);
    row.append(&switch);
    body.append(&row);
    switch
}

/// 右键菜单里的一项。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextAction {
    /// 打开。
    Open,
    /// 以十六进制查看（交给 mojia-text）。
    ViewHex,
    /// 重命名。
    Rename,
    /// 移到回收站。
    Trash,
    /// 永久删除。
    Delete,
    /// 从回收站还原。
    Restore,
    /// 清空回收站。
    EmptyTrash,
    /// 新建文件夹。
    NewFolder,
    /// 复制。
    Copy,
    /// 剪切。
    Cut,
    /// 粘贴。
    Paste,
    /// 属性。
    Properties,
    /// 批量重命名。
    BatchRename,
}

/// 右键菜单：一组按钮，按"选中了几个、在不在回收站"决定可用性。
pub struct ContextMenu {
    popover: gtk::Popover,
    buttons: Vec<(ContextAction, gtk::Button)>,
}

impl ContextMenu {
    /// 建菜单（还没挂到任何控件上，见 [`ContextMenu::attach`]）。
    pub fn new() -> Self {
        let body = gtk::Box::new(gtk::Orientation::Vertical, 2);
        body.set_margin_top(6);
        body.set_margin_bottom(6);
        body.set_margin_start(6);
        body.set_margin_end(6);
        body.set_width_request(200);

        let mut buttons = Vec::new();
        for (action, label) in [
            (ContextAction::Open, "打开"),
            (ContextAction::ViewHex, "以十六进制查看"),
            (ContextAction::Rename, "重命名…"),
            (ContextAction::Trash, "移到回收站"),
            (ContextAction::Restore, "还原"),
            (ContextAction::Delete, "永久删除…"),
            (ContextAction::EmptyTrash, "清空回收站…"),
            (ContextAction::NewFolder, "新建文件夹…"),
            (ContextAction::Copy, "复制"),
            (ContextAction::Cut, "剪切"),
            (ContextAction::Paste, "粘贴"),
            (ContextAction::Properties, "属性…"),
            (ContextAction::BatchRename, "批量重命名…"),
        ] {
            let button = gtk::Button::with_label(label);
            button.add_css_class("flat");
            button.set_halign(gtk::Align::Fill);
            if let Some(child) = button.child().and_downcast::<gtk::Label>() {
                child.set_xalign(0.0);
            }
            body.append(&button);
            buttons.push((action, button));
        }

        let popover = gtk::Popover::new();
        popover.set_has_arrow(false);
        popover.set_child(Some(&body));
        Self { popover, buttons }
    }

    /// 挂到窗口上（popover 需要一个同一 surface 的父控件）。
    pub fn attach(&self, parent: &impl IsA<gtk::Widget>) {
        self.popover.set_parent(parent);
    }

    /// 在窗口坐标 `(x, y)` 处弹出。
    pub fn popup_at(&self, x: f64, y: f64) {
        #[allow(clippy::cast_possible_truncation)]
        let rect = gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1);
        self.popover.set_pointing_to(Some(&rect));
        self.popover.popup();
    }

    /// 收起。
    pub fn popdown(&self) {
        self.popover.popdown();
    }

    /// 按当前状态摆好可用性。
    pub fn sync(&self, has_selection: bool, in_trash: bool, can_paste: bool, many: bool) {
        for (action, button) in &self.buttons {
            let sensitive = match action {
                ContextAction::EmptyTrash => in_trash,
                ContextAction::Restore => in_trash && has_selection,
                ContextAction::Delete => has_selection,
                ContextAction::Open
                | ContextAction::ViewHex
                | ContextAction::Rename
                | ContextAction::Trash
                | ContextAction::Copy
                | ContextAction::Cut => has_selection && !in_trash,
                ContextAction::NewFolder => !in_trash,
                ContextAction::Paste => can_paste && !in_trash,
                ContextAction::Properties => has_selection,
                ContextAction::BatchRename => many && !in_trash,
            };
            button.set_visible(match action {
                ContextAction::Restore | ContextAction::EmptyTrash => in_trash,
                ContextAction::Trash | ContextAction::NewFolder | ContextAction::Paste => !in_trash,
                ContextAction::Open
                | ContextAction::ViewHex
                | ContextAction::Rename
                | ContextAction::Delete
                | ContextAction::Copy
                | ContextAction::Cut
                | ContextAction::Properties => true,
                ContextAction::BatchRename => !in_trash,
            });
            button.set_sensitive(sensitive);
        }
    }

    /// 取某一项的按钮（窗口在上面接信号）。
    pub fn button(&self, action: ContextAction) -> &gtk::Button {
        &self
            .buttons
            .iter()
            .find(|(candidate, _)| *candidate == action)
            .expect("菜单里每一项都建过按钮")
            .1
    }

    /// 关窗口时摘掉 popover 的父关系，避免 GTK 警告。
    pub fn detach(&self) {
        self.popover.unparent();
    }
}

impl Default for ContextMenu {
    fn default() -> Self {
        Self::new()
    }
}
