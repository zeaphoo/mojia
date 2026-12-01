//! 主窗口：headerbar（后退/前进/上级 + 面包屑）、侧栏、四态视图栈、状态栏。
//!
//! 文件系统的一切都在 `mojia_files_core` 里：这里只做三件事——
//! ① 把 core 投递的 `Entry` 变成 `FileItem` 塞进 `ListStore`；
//! ② 用 `FilterListModel` + `SortListModel` 组合出视图；
//! ③ 导航历史与按钮状态。
//!
//! **generation 纪律**：每次导航都自增一个计数，异步枚举的 future 带着它出生，
//! 一旦对不上就立刻退出 —— 切目录后旧枚举的行绝不会写进新列表。

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use glib::prelude::*;
use gtk::prelude::*;
use mojia_files_core::entry::{Entry, EntryError, Listing, Read};
use mojia_files_core::format::items_text;
use mojia_files_core::history::History;
use mojia_files_core::integration;
use mojia_files_core::location::{resolve_argument, Location};
use mojia_files_core::sort::{SortKey, SortSpec};

use crate::filter::HiddenFilter;
use crate::model::{new_store, FileItem};
use crate::sidebar::Sidebar;
use crate::sorter::FolderSorter;

/// 历史栈容量。
const HISTORY_CAPACITY: usize = 64;

/// 主窗口。
pub struct Window {
    /// 真正的 GTK 窗口。
    ///
    /// 弱引用是刻意的：窗口控件里存着 `Rc<Window>`（见 `Window::new` 的
    /// `set_data`），这里若再持强引用就成了环，窗口永远释放不掉。
    window: glib::WeakRef<gtk::ApplicationWindow>,
    view: gtk::ColumnView,
    store: gtk::gio::ListStore,
    filter_model: gtk::FilterListModel,
    sort_model: gtk::SortListModel,
    selection: gtk::MultiSelection,
    hidden_filter: HiddenFilter,
    stack: gtk::Stack,
    pathbar: gtk::Box,
    status: gtk::Label,
    error_label: gtk::Label,
    empty_label: gtk::Label,
    back_button: gtk::Button,
    forward_button: gtk::Button,
    up_button: gtk::Button,
    hidden_button: gtk::ToggleButton,
    sidebar: Sidebar,
    history: RefCell<History>,
    location: RefCell<Option<Location>>,
    listing: RefCell<Option<Listing>>,
    generation: Cell<u64>,
    /// 本次导航开始的时刻与"首批已打点"标记（性能日志用）。
    load_started: Cell<Option<std::time::Instant>>,
    first_batch_logged: Cell<bool>,
}

impl Window {
    /// 建窗口并显示 `initial`。
    pub fn new(app: &gtk::Application, initial: Location) -> Rc<Self> {
        let store = new_store();
        let hidden_filter = HiddenFilter::new();
        let filter_model =
            gtk::FilterListModel::new(Some(store.clone()), Some(hidden_filter.filter().clone()));
        let sort_model = gtk::SortListModel::new(Some(filter_model.clone()), None::<gtk::Sorter>);
        let selection = gtk::MultiSelection::new(Some(sort_model.clone()));
        let view = gtk::ColumnView::new(Some(selection.clone()));
        view.add_css_class("folder-view");
        add_columns(&view);
        // 表头点击换排序：ColumnView 自己的 sorter 已经是各列 sorter 的组合，
        // 直接交给 SortListModel 即可（不重建模型）。
        sort_model.set_sorter(view.sorter().as_ref());

        let loading = gtk::Box::new(gtk::Orientation::Vertical, 8);
        loading.set_valign(gtk::Align::Center);
        loading.set_halign(gtk::Align::Center);
        let spinner = gtk::Spinner::new();
        spinner.start();
        let loading_label = gtk::Label::new(Some("正在读取…"));
        loading_label.add_css_class("dim-label");
        loading.append(&spinner);
        loading.append(&loading_label);

        let empty_label = gtk::Label::new(None);
        empty_label.set_wrap(true);
        empty_label.set_visible(false);
        let empty_page = centered("folder-symbolic", &empty_label, "此文件夹为空");

        let error_label = gtk::Label::new(None);
        error_label.set_wrap(true);
        let error_page = centered("dialog-error-symbolic", &error_label, "打不开这个位置");

        let view = view;
        view.set_hexpand(true);
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vexpand(true)
            .hexpand(true)
            .child(&view)
            .build();

        let stack = gtk::Stack::new();
        stack.add_named(&loading, Some("loading"));
        stack.add_named(&scroller, Some("content"));
        stack.add_named(&empty_page, Some("empty"));
        stack.add_named(&error_page, Some("error"));
        stack.set_visible_child_name("loading");
        stack.set_vexpand(true);

        let pathbar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        pathbar.add_css_class("path-bar");

        let back_button = gtk::Button::from_icon_name("go-previous-symbolic");
        back_button.set_tooltip_text(Some("后退 (Alt+←)"));
        let forward_button = gtk::Button::from_icon_name("go-next-symbolic");
        forward_button.set_tooltip_text(Some("前进 (Alt+→)"));
        let up_button = gtk::Button::from_icon_name("go-up-symbolic");
        up_button.set_tooltip_text(Some("上级目录 (Alt+↑)"));
        let reload_button = gtk::Button::from_icon_name("view-refresh-symbolic");
        reload_button.set_tooltip_text(Some("刷新 (F5)"));
        let hidden_button = gtk::ToggleButton::builder()
            .icon_name("view-reveal-symbolic")
            .tooltip_text("显示隐藏文件 (Ctrl+H)")
            .build();

        let header = gtk::HeaderBar::new();
        header.pack_start(&back_button);
        header.pack_start(&forward_button);
        header.pack_start(&up_button);
        header.set_title_widget(Some(&pathbar));
        header.pack_end(&hidden_button);
        header.pack_end(&reload_button);

        let status = gtk::Label::new(None);
        status.add_css_class("dim-label");
        status.add_css_class("status-bar");
        status.set_xalign(0.0);
        status.set_margin_top(4);
        status.set_margin_bottom(4);
        status.set_margin_start(12);
        status.set_margin_end(12);

        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&stack);
        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        content.append(&status);

        let sidebar = Sidebar::new();
        let body = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        body.append(sidebar.widget());
        body.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        body.append(&content);

        let window = gtk::ApplicationWindow::builder()
            .application(app)
            .title("文件")
            .default_width(1040)
            .default_height(680)
            .child(&body)
            .build();
        window.set_titlebar(Some(&header));

        let this = Rc::new(Self {
            window: glib::WeakRef::new(),
            view,
            store,
            filter_model,
            sort_model,
            selection,
            hidden_filter,
            stack,
            pathbar,
            status,
            error_label,
            empty_label,
            back_button,
            forward_button,
            up_button,
            hidden_button,
            sidebar,
            history: RefCell::new(History::new(HISTORY_CAPACITY)),
            location: RefCell::new(None),
            listing: RefCell::new(None),
            generation: Cell::new(0),
            load_started: Cell::new(None),
            first_batch_logged: Cell::new(false),
        });
        this.window.set(Some(&window));
        // 窗口控件持有 `Rc<Window>`：`Window` 里只放弱引用，生命周期就跟着窗口走。
        // SAFETY: 键是固定的，值类型固定是 `Rc<Window>`，只写不读。
        unsafe { window.set_data("mojia-files-state", this.clone()) };
        Self::connect(&this, &reload_button, &window);
        this.navigate(initial);
        this
    }

    /// 显示窗口。
    pub fn present(&self) {
        if let Some(window) = self.window.upgrade() {
            window.present();
        }
    }

    /// 接信号（此时 `Rc<Self>` 已存在，可以安全地降级弱引用）。
    fn connect(this: &Rc<Self>, reload_button: &gtk::Button, window: &gtk::ApplicationWindow) {
        let weak = Rc::downgrade(this);
        this.back_button.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.go_back();
            }
        });
        let weak = Rc::downgrade(this);
        this.forward_button.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.go_forward();
            }
        });
        let weak = Rc::downgrade(this);
        this.up_button.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.go_up();
            }
        });
        let weak = Rc::downgrade(this);
        reload_button.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.reload();
            }
        });
        let weak = Rc::downgrade(this);
        this.hidden_button.connect_toggled(move |button| {
            if let Some(this) = weak.upgrade() {
                this.hidden_filter.set_show_hidden(button.is_active());
                // 只可能在"内容"或"空目录"页上切隐藏项；加载中/出错时不动页面。
                match this.stack.visible_child_name().as_deref() {
                    Some("content" | "empty") => this.update_stack_page(),
                    _ => this.update_status(),
                }
            }
        });

        let weak = Rc::downgrade(this);
        this.sidebar.connect(move |location| {
            if let Some(this) = weak.upgrade() {
                this.navigate(location);
            }
        });

        // 双击 / Enter 打开。
        let weak = Rc::downgrade(this);
        this.view.connect_activate(move |_, position| {
            if let Some(this) = weak.upgrade() {
                this.open_at(position);
            }
        });

        // 选择变化 → 状态栏。
        let weak = Rc::downgrade(this);
        this.selection.connect_selection_changed(move |_, _, _| {
            if let Some(this) = weak.upgrade() {
                this.update_status();
            }
        });

        // 键盘。
        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(&this.clone());
        keys.connect_key_pressed(move |_, key, _, state| {
            use gtk::gdk::{Key, ModifierType};
            let Some(this) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let alt = state.contains(ModifierType::ALT_MASK);
            let ctrl = state.contains(ModifierType::CONTROL_MASK);
            match (key, alt, ctrl) {
                (Key::Left, true, false) => {
                    this.go_back();
                    glib::Propagation::Stop
                }
                (Key::Right, true, false) => {
                    this.go_forward();
                    glib::Propagation::Stop
                }
                (Key::Up, true, false) => {
                    this.go_up();
                    glib::Propagation::Stop
                }
                (Key::F5, false, false) => {
                    this.reload();
                    glib::Propagation::Stop
                }
                (Key::h | Key::H, false, true) => {
                    let active = !this.hidden_button.is_active();
                    this.hidden_button.set_active(active);
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        });
        window.add_controller(keys);
    }

    /// 导航到 `location`（入历史）。
    fn navigate(self: &Rc<Self>, location: Location) {
        self.history.borrow_mut().push(location.clone());
        self.show(location);
        self.sync_nav();
    }

    /// 只显示，不入历史。
    fn show(self: &Rc<Self>, location: Location) {
        self.generation.set(self.generation.get() + 1);
        let generation = self.generation.get();
        // 丢掉旧句柄：drop 会取消枚举并等读取线程退出。
        self.listing.replace(None);
        self.store.remove_all();
        self.load_started.set(Some(std::time::Instant::now()));
        self.first_batch_logged.set(false);
        self.stack.set_visible_child_name("loading");
        if let Some(window) = self.window.upgrade() {
            window.set_title(Some(location.name()));
        }
        self.location.replace(Some(location.clone()));
        self.rebuild_pathbar(&location);
        self.sidebar.sync(&location);
        self.update_status();

        let listing = match Listing::start(location.uri()) {
            Ok(listing) => listing,
            Err(error) => {
                self.show_error(&error);
                return;
            }
        };
        let handle = listing.handle();
        self.listing.replace(Some(listing));
        tracing::debug!(uri = location.uri(), "开始枚举");

        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Some(read) = handle.recv().await {
                let Some(this) = weak.upgrade() else { return };
                if this.generation.get() != generation {
                    tracing::debug!(
                        ?read,
                        expected = generation,
                        actual = this.generation.get(),
                        "代际不符，丢弃"
                    );
                    return;
                }
                match read {
                    Read::Rows(rows) => this.append(rows),
                    Read::End => {
                        if let Some(started) = this.load_started.get() {
                            tracing::debug!(
                                ms = started.elapsed().as_millis(),
                                items = this.store.n_items(),
                                "全部到达"
                            );
                        }
                        this.update_stack_page();
                        return;
                    }
                    Read::Failed(error) => {
                        this.show_error(&error);
                        return;
                    }
                }
            }
            // 通道关闭（被取消）而没收到 End：当作加载结束处理。
            if let Some(this) = weak.upgrade() {
                if this.generation.get() == generation {
                    this.update_stack_page();
                }
            }
        });
    }

    /// 把一批 core 的行塞进模型（主循环上调用；模型只在主线程写）。
    fn append(&self, rows: Vec<Entry>) {
        tracing::trace!(count = rows.len(), "收到一批行");
        if !self.first_batch_logged.get() {
            self.first_batch_logged.set(true);
            if let Some(started) = self.load_started.get() {
                tracing::debug!(
                    ms = started.elapsed().as_millis(),
                    rows = rows.len(),
                    "首批到达"
                );
            }
        }
        let items: Vec<FileItem> = rows.into_iter().map(FileItem::new).collect();
        let position = self.store.n_items();
        self.store.splice(position, 0, &items);
        self.stack.set_visible_child_name("content");
        self.update_status();
    }

    /// 根据条目数与过滤结果切换内容区的状态。
    fn update_stack_page(&self) {
        if self.filter_model.n_items() == 0 {
            let hidden = self.store.n_items();
            if hidden == 0 {
                self.empty_label.set_visible(false);
            } else {
                self.empty_label
                    .set_text(&format!("{hidden} 个隐藏项；按 Ctrl+H 显示"));
                self.empty_label.set_visible(true);
            }
            self.stack.set_visible_child_name("empty");
        } else {
            self.stack.set_visible_child_name("content");
        }
        self.update_status();
    }

    fn show_error(&self, error: &EntryError) {
        self.error_label.set_text(&error.message);
        self.stack.set_visible_child_name("error");
        self.status.set_text(&format!("打不开：{}", error.message));
    }

    fn update_status(&self) {
        let total = self.filter_model.n_items();
        let selected = u32::try_from(self.selection.selection().size()).unwrap_or(u32::MAX);
        self.status.set_text(&items_text(total, selected));
    }

    fn go_back(self: &Rc<Self>) {
        let location = self.history.borrow_mut().back();
        if let Some(location) = location {
            self.show(location);
            self.sync_nav();
        }
    }

    fn go_forward(self: &Rc<Self>) {
        let location = self.history.borrow_mut().forward();
        if let Some(location) = location {
            self.show(location);
            self.sync_nav();
        }
    }

    fn go_up(self: &Rc<Self>) {
        let parent = self.location.borrow().as_ref().and_then(Location::parent);
        if let Some(parent) = parent {
            self.navigate(parent);
        }
    }

    fn reload(self: &Rc<Self>) {
        if let Some(location) = self.location.borrow().clone() {
            self.show(location);
        }
    }

    /// 打开视图里第 `position` 行。
    fn open_at(self: &Rc<Self>, position: u32) {
        let Some(object) = self.sort_model.item(position) else {
            return;
        };
        let Ok(item) = object.downcast::<FileItem>() else {
            return;
        };
        let (is_dir, uri) = {
            let entry = item.entry();
            (entry.is_dir(), entry.uri.clone())
        };
        if is_dir {
            if let Ok(location) = Location::parse(&uri) {
                self.navigate(location);
            }
        } else if let Err(error) = integration::launch_default(&uri) {
            tracing::warn!("打开 {uri} 失败：{error}");
            self.status.set_text(&format!("无法打开：{error}"));
        }
    }

    fn sync_nav(&self) {
        let history = self.history.borrow();
        self.back_button.set_sensitive(history.can_back());
        self.forward_button.set_sensitive(history.can_forward());
        let can_up = self
            .location
            .borrow()
            .as_ref()
            .is_some_and(|location| location.parent().is_some());
        self.up_button.set_sensitive(can_up);
    }

    /// 重画面包屑（最多 4 节，中间折叠成 `…`）。
    fn rebuild_pathbar(self: &Rc<Self>, location: &Location) {
        while let Some(child) = self.pathbar.first_child() {
            self.pathbar.remove(&child);
        }
        for (index, crumb) in location.crumbs(4).into_iter().enumerate() {
            if index > 0 {
                let separator = gtk::Label::new(Some("›"));
                separator.add_css_class("dim-label");
                self.pathbar.append(&separator);
            }
            let button = gtk::Button::with_label(&crumb.label);
            button.add_css_class("flat");
            button.add_css_class("path-button");
            if crumb.is_ellipsis {
                button.set_tooltip_text(Some(&crumb.uri));
            }
            if crumb.uri == location.uri() {
                button.add_css_class("current");
            }
            let uri = crumb.uri;
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    if let Ok(location) = resolve_argument(&uri) {
                        this.navigate(location);
                    }
                }
            });
            self.pathbar.append(&button);
        }
    }
}

/// 居中提示页：图标 + 标题 + 说明标签。
fn centered(icon_name: &str, label: &gtk::Label, title: &str) -> gtk::Box {
    let icon = gtk::Image::from_icon_name(icon_name);
    icon.set_pixel_size(64);
    icon.add_css_class("dim-label");
    let heading = gtk::Label::new(Some(title));
    heading.add_css_class("title-2");
    label.add_css_class("dim-label");
    label.set_justify(gtk::Justification::Center);
    let page = gtk::Box::new(gtk::Orientation::Vertical, 8);
    page.set_valign(gtk::Align::Center);
    page.set_halign(gtk::Align::Center);
    page.append(&icon);
    page.append(&heading);
    page.append(label);
    page
}

/// 四列：名称（图标 + 文字）、大小、类型、修改时间。
fn add_columns(view: &gtk::ColumnView) {
    let name = name_column();
    name.set_expand(true);
    view.append_column(&name);
    // 没有这一行，`ColumnViewSorter` 没有"主排序键"，模型就是 readdir 顺序。
    view.sort_by_column(Some(&name), gtk::SortType::Ascending);
    view.append_column(&text_column(
        "大小",
        SortKey::Size,
        |entry| entry.size_text(),
        gtk::Align::End,
    ));
    view.append_column(&text_column(
        "类型",
        SortKey::Type,
        |entry| entry.type_label.clone(),
        gtk::Align::Start,
    ));
    view.append_column(&text_column(
        "修改时间",
        SortKey::Modified,
        |entry| {
            let now = glib::DateTime::now_local()
                .map(|now| now.to_unix())
                .unwrap_or_default();
            entry.modified_text(now)
        },
        gtk::Align::Start,
    ));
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
        let icon = match entry.icon_name() {
            Some(name) => gtk::Image::from_icon_name(name),
            None => gtk::Image::from_icon_name("text-x-generic"),
        };
        icon.set_pixel_size(16);
        let label = gtk::Label::new(Some(&entry.name));
        label.set_xalign(0.0);
        label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        let cell = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        cell.append(&icon);
        cell.append(&label);
        list_item.set_child(Some(&cell));
    });
    column("名称", factory, SortKey::Name)
}

/// 纯文字列。
fn text_column(
    title: &str,
    key: SortKey,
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
    column(title, factory, key)
}

fn column(title: &str, factory: gtk::SignalListItemFactory, key: SortKey) -> gtk::ColumnViewColumn {
    let column = gtk::ColumnViewColumn::new(Some(title), Some(factory));
    column.set_resizable(true);
    let sorter = FolderSorter::new(SortSpec {
        key,
        reverse: false,
        folders_first: true,
    });
    column.set_sorter(Some(sorter.sorter()));
    column
}
