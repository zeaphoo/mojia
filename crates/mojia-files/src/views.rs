//! 两种视图：详情列表（`GtkColumnView`）与图标网格（`GtkGridView`）。
//!
//! 两者共用同一个 `GtkMultiSelection`（也就是同一个模型），所以切换视图**不重读目录、
//! 不丢选择**；排序也共享（`SortListModel` 在 `tab.rs` 里）。
//!
//! 名称/类型/时间这些文案全部来自 `mojia_files_core`，这里只摆控件。

use std::cell::Cell;
use std::rc::Rc;

use gtk::prelude::*;
use mojia_files_core::entry::Entry;

use crate::model::FileItem;

/// 图标视图的尺寸档（Nautilus 的观感；这几档是我们自己定的）。
pub const ICON_ZOOMS: [i32; 5] = [48, 64, 96, 128, 160];
/// 默认档（96）。
pub const DEFAULT_ZOOM: i32 = 96;

/// 详情列表控件。
///
/// 排序**不**走列 sorter：`GtkColumnViewSorter` 的排序列表会被
/// `sort_by_column()` 累加（表头出现两个箭头），而清空它之后表头又不会重画。
/// 与其在 GTK 的表头缓存上打补丁，F1 的做法是：**排序状态只存在于
/// 标签页的 `SortSpec`**，由"排序"菜单驱动，表头不显示箭头（菜单里有高亮）。
pub struct ListView {
    widget: gtk::ColumnView,
    /// 搜索结果显示的"位置"列（平时隐藏）。
    location: gtk::ColumnViewColumn,
    /// 搜索根（"位置"列显示相对路径用）。
    search_root: std::rc::Rc<std::cell::RefCell<String>>,
}

impl ListView {
    /// 控件本体。
    pub fn widget(&self) -> &gtk::ColumnView {
        &self.widget
    }

    /// 显示/隐藏"位置"列（搜索模式下显示，告诉用户结果在哪个子目录）。
    pub fn show_location_column(&self, visible: bool) {
        self.location.set_visible(visible);
    }

    /// 设搜索根：之后"位置"列显示相对于它的路径。
    pub fn set_search_root(&self, root: &str) {
        self.search_root.replace(root.to_string());
    }
}

/// 建详情列表（四列 + 搜索时才显示的"位置"列）。
pub fn list_view(selection: &gtk::MultiSelection) -> ListView {
    let view = gtk::ColumnView::new(Some(selection.clone()));
    view.add_css_class("folder-view");
    view.set_hexpand(true);

    let name = name_column();
    name.set_expand(true);
    view.append_column(&name);
    let size = text_column("大小", |entry| entry.size_text(), gtk::Align::End);
    view.append_column(&size);
    let kind = text_column("类型", |entry| entry.type_label.clone(), gtk::Align::Start);
    view.append_column(&kind);
    let modified = text_column(
        "修改时间",
        |entry| {
            let now = glib::DateTime::now_local()
                .map(|now| now.to_unix())
                .unwrap_or_default();
            entry.modified_text(now)
        },
        gtk::Align::Start,
    );
    view.append_column(&modified);

    let search_root = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
    let location = location_column(search_root.clone());
    location.set_visible(false);
    view.append_column(&location);

    ListView {
        widget: view,
        location,
        search_root,
    }
}

/// "位置"列：命中条目所在目录（搜索模式下才有意义）。
fn location_column(search_root: std::rc::Rc<std::cell::RefCell<String>>) -> gtk::ColumnViewColumn {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, object| {
        let Some(list_item) = object.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let label = gtk::Label::new(None);
        label.set_xalign(0.0);
        label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        label.add_css_class("dim-label");
        list_item.set_child(Some(&label));
    });
    factory.connect_bind(move |_, object| {
        let Some(list_item) = object.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let Some(item) = list_item.item().and_downcast::<FileItem>() else {
            return;
        };
        let entry = item.entry();
        let parent = entry.parent_uri().unwrap_or_default();
        let root = search_root.borrow().clone();
        let text = if root.is_empty() {
            parent
        } else {
            mojia_files_core::search::parent_display(&parent, &root)
        };
        if let Some(label) = list_item.child().and_downcast::<gtk::Label>() {
            label.set_text(&text);
        }
    });
    let column = gtk::ColumnViewColumn::new(Some("位置"), Some(factory));
    column.set_resizable(true);
    column.set_expand(true);
    column
}

/// 建图标网格；`zoom` 是共享的格子尺寸（改它要调 [`set_icon_zoom`] 重装工厂）。
pub fn icon_view(selection: &gtk::MultiSelection, zoom: Rc<Cell<i32>>) -> gtk::GridView {
    let view = gtk::GridView::new(Some(selection.clone()), None::<gtk::ListItemFactory>);
    view.add_css_class("folder-grid");
    view.set_hexpand(true);
    view.set_min_columns(1);
    view.set_max_columns(columns_for(zoom.get()));
    view.set_single_click_activate(false);
    view.set_factory(Some(&icon_factory(zoom.get())));
    view
}

/// 换格子尺寸：重装工厂（只重绑可见的几十个格子，代价可以忽略）。
pub fn set_icon_zoom(view: &gtk::GridView, zoom: i32) {
    view.set_max_columns(columns_for(zoom));
    view.set_factory(Some(&icon_factory(zoom)));
}

/// 一屏大约能放几列（1600 是给宽屏留的上限）。
///
/// 不用 `u32::MAX`：GTK 在测量时会算出"min 150 / natural 12"这种自相矛盾的尺寸
/// 并打警告。按格子宽度算一个合理的列数，两边都安生。
fn columns_for(icon_size: i32) -> u32 {
    u32::try_from((1600 / (icon_size + 32)).max(1)).unwrap_or(1)
}

fn icon_factory(icon_size: i32) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_bind(move |_, object| {
        let Some(list_item) = object.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let Some(item) = list_item.item().and_downcast::<FileItem>() else {
            return;
        };
        let entry = item.entry();

        let icon = icon_image(&entry);
        icon.set_pixel_size(icon_size);
        icon.set_halign(gtk::Align::Center);

        let label = gtk::Label::new(Some(&entry.name));
        label.set_wrap(true);
        label.set_lines(2);
        label.set_justify(gtk::Justification::Center);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        label.add_css_class("grid-label");
        label.set_max_width_chars(14);

        let cell = gtk::Box::new(gtk::Orientation::Vertical, 4);
        cell.add_css_class("grid-cell");
        cell.set_valign(gtk::Align::Center);
        // 宽度用 request 而不是 CSS 的 min-width：后者会让 GridView 报
        // "min width 150 / natural width 12"（测量自相矛盾）的警告。
        cell.set_size_request(icon_size + 32, -1);
        cell.append(&icon);
        cell.append(&label);
        list_item.set_child(Some(&cell));
    });
    factory
}

/// 名称列：图标 + 文字。
fn name_column() -> gtk::ColumnViewColumn {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_bind(|_, object| {
        let Some(list_item) = object.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let Some(item) = list_item.item().and_downcast::<FileItem>() else {
            return;
        };
        let entry = item.entry();
        let icon = icon_image(&entry);
        icon.set_pixel_size(16);
        let label = gtk::Label::new(Some(&entry.name));
        label.set_xalign(0.0);
        label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        let cell = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        cell.append(&icon);
        cell.append(&label);
        list_item.set_child(Some(&cell));
    });
    column("名称", factory)
}

/// 纯文字列。
fn text_column(
    title: &str,
    text: impl Fn(&Entry) -> String + 'static,
    align: gtk::Align,
) -> gtk::ColumnViewColumn {
    let factory = gtk::SignalListItemFactory::new();
    let xalign = if align == gtk::Align::End { 1.0 } else { 0.0 };
    factory.connect_setup(move |_, object| {
        let Some(list_item) = object.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let label = gtk::Label::new(None);
        label.set_xalign(xalign);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        list_item.set_child(Some(&label));
    });
    factory.connect_bind(move |_, object| {
        let Some(list_item) = object.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let Some(item) = list_item.item().and_downcast::<FileItem>() else {
            return;
        };
        let text = text(&item.entry());
        if let Some(label) = list_item.child().and_downcast::<gtk::Label>() {
            label.set_text(&text);
        }
    });
    column(title, factory)
}

fn column(title: &str, factory: gtk::SignalListItemFactory) -> gtk::ColumnViewColumn {
    let column = gtk::ColumnViewColumn::new(Some(title), Some(factory));
    column.set_resizable(true);
    column
}

/// 图标：后端给的图标名，兜底文本图标。
fn icon_image(entry: &Entry) -> gtk::Image {
    match entry.icon_name() {
        Some(name) => gtk::Image::from_icon_name(name),
        None => gtk::Image::from_icon_name("text-x-generic"),
    }
}
