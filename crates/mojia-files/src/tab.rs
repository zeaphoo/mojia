//! 一个标签页：一份地址 + 模型 + 两种视图 + 历史。
//!
//! 选项卡之间互不影响：每个 `Tab` 有自己的 `Cancellable`/`generation`、自己的
//! `SortListModel`、自己的选择模型。窗口只负责"当前是哪个 tab"和外围控件。
//!
//! `Tab` 不持有 `Rc<Window>`（那样就成环了）：需要通知窗口刷新状态栏/标题时，
//! 调构造时传进来的 `on_change` 回调（窗口在里面放的是自己的弱引用）。

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use glib::prelude::*;
use gtk::prelude::*;
use mojia_files_core::entry::{Entry, EntryError, Listing, Read};
use mojia_files_core::history::History;
use mojia_files_core::location::Location;
use mojia_files_core::location::LocationKind;
use mojia_files_core::search::{SearchEvent, SearchQuery, SearchTask};
use mojia_files_core::sort::SortSpec;

use crate::filter::HiddenFilter;
use crate::model::{new_store, FileItem};
use crate::sorter::{self, FolderSorter};
use crate::views::{self, ListView};

/// 历史栈容量。
const HISTORY_CAPACITY: usize = 64;

/// 选中的一条（`Entry` 的裁剪版：只带操作需要的字段）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selected {
    /// URI。
    pub uri: String,
    /// 名字。
    pub name: String,
    /// 是不是目录。
    pub is_dir: bool,
    /// 在回收站里时，它的原始路径。
    pub trash_orig_path: Option<String>,
}

/// 视图种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    /// 详情列表。
    List,
    /// 图标网格。
    Icon,
}

impl ViewMode {
    /// 写入 `GtkStack` 的页名。
    fn stack_name(self) -> &'static str {
        match self {
            ViewMode::List => "list",
            ViewMode::Icon => "icon",
        }
    }
}

/// 一个标签页。
pub struct Tab {
    /// 加进 `GtkNotebook` 的控件。
    pub page: gtk::Box,
    /// 标签上的文字（当前目录名）。
    pub tab_label: gtk::Label,
    /// 状态区：loading / content / empty / error。
    stack: gtk::Stack,
    /// 内容区：list / icon。
    content: gtk::Stack,
    list: ListView,
    grid: gtk::GridView,
    store: gtk::gio::ListStore,
    filter_model: gtk::FilterListModel,
    sort_model: gtk::SortListModel,
    selection: gtk::MultiSelection,
    hidden: HiddenFilter,
    /// 唯一排序器：`core::sort::compare` 的包装（`SortListModel` 用它）。
    sorter: FolderSorter,
    location: RefCell<Option<Location>>,
    history: RefCell<History>,
    listing: RefCell<Option<Listing>>,
    generation: Cell<u64>,
    mode: Cell<ViewMode>,
    zoom: Rc<Cell<i32>>,
    error_label: gtk::Label,
    empty_label: gtk::Label,
    /// `FileManager1` / `--select` 要求打开后选中的 URI。
    pending_select: RefCell<Option<String>>,
    /// 正在跑的递归搜索。
    search_task: RefCell<Option<SearchTask>>,
    /// 搜索模式（列表里是搜索结果，不是目录内容）。
    searching: Cell<bool>,
    /// 上次搜索的结论（"找到 N 项 / 扫描 M 项"），状态栏用。
    search_summary: RefCell<Option<String>>,
    on_change: Box<dyn Fn()>,
    load_started: Cell<Option<Instant>>,
    first_batch_logged: Cell<bool>,
}

impl Tab {
    /// 建一个空标签页（还没加载任何地址）。
    pub fn new(on_change: impl Fn() + 'static) -> Rc<Self> {
        let store = new_store();
        let hidden = HiddenFilter::new();
        let filter_model =
            gtk::FilterListModel::new(Some(store.clone()), Some(hidden.filter().clone()));
        let sort_model = gtk::SortListModel::new(Some(filter_model.clone()), None::<gtk::Sorter>);
        let selection = gtk::MultiSelection::new(Some(sort_model.clone()));
        let zoom = Rc::new(Cell::new(views::DEFAULT_ZOOM));

        let list = views::list_view(&selection);
        let grid = views::icon_view(&selection, zoom.clone());

        // 排序只走 core 的比较器（目录优先 + locale 折叠 + 稳定兜底）。
        let sorter = sorter::FolderSorter::new(SortSpec::default());
        sort_model.set_sorter(Some(sorter.sorter()));
        let list_scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vexpand(true)
            .hexpand(true)
            .child(list.widget())
            .build();
        let grid_scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .hexpand(true)
            .child(&grid)
            .build();
        let content = gtk::Stack::new();
        content.add_named(&list_scroller, Some("list"));
        content.add_named(&grid_scroller, Some("icon"));
        content.set_visible_child_name("list");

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

        let stack = gtk::Stack::new();
        stack.add_named(&loading, Some("loading"));
        stack.add_named(&content, Some("content"));
        stack.add_named(&empty_page, Some("empty"));
        stack.add_named(&error_page, Some("error"));
        stack.set_visible_child_name("loading");
        stack.set_vexpand(true);

        let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
        page.append(&stack);

        let tab_label = gtk::Label::new(None);
        tab_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        tab_label.set_width_chars(12);

        let this = Rc::new(Self {
            page,
            tab_label,
            stack,
            content,
            list,
            grid,
            store,
            filter_model,
            sort_model,
            selection,
            hidden,
            sorter,
            location: RefCell::new(None),
            history: RefCell::new(History::new(HISTORY_CAPACITY)),
            listing: RefCell::new(None),
            generation: Cell::new(0),
            mode: Cell::new(ViewMode::List),
            zoom,
            error_label,
            empty_label,
            pending_select: RefCell::new(None),
            search_task: RefCell::new(None),
            searching: Cell::new(false),
            search_summary: RefCell::new(None),
            on_change: Box::new(on_change),
            load_started: Cell::new(None),
            first_batch_logged: Cell::new(false),
        });

        // 选择变化 → 通知窗口刷状态栏。
        let weak = Rc::downgrade(&this);
        this.selection.connect_selection_changed(move |_, _, _| {
            if let Some(this) = weak.upgrade() {
                this.notify();
            }
        });
        this
    }

    /// 详情列表（窗口接"双击打开"用）。
    pub fn list(&self) -> &gtk::ColumnView {
        self.list.widget()
    }

    /// 图标网格（同上）。
    pub fn grid(&self) -> &gtk::GridView {
        &self.grid
    }

    /// 当前地址。
    pub fn location(&self) -> Option<Location> {
        self.location.borrow().clone()
    }

    /// 当前视图。
    pub fn mode(&self) -> ViewMode {
        self.mode.get()
    }

    /// 当前格子尺寸。
    pub fn zoom(&self) -> i32 {
        self.zoom.get()
    }

    /// 当前排序参数。
    pub fn sort_spec(&self) -> SortSpec {
        self.sorter.spec()
    }

    /// 可见条目数。
    pub fn visible_count(&self) -> u32 {
        self.filter_model.n_items()
    }

    /// 选中条目数（`GtkMultiSelection::n_items` 是底层行数，不是这个）。
    pub fn selected_count(&self) -> u32 {
        u32::try_from(self.selection.selection().size()).unwrap_or(u32::MAX)
    }

    /// 历史（前进后退）。
    pub fn history(&self) -> std::cell::RefMut<'_, History> {
        self.history.borrow_mut()
    }

    /// 导航到 `location` 并入历史。
    pub fn navigate(self: &Rc<Self>, location: Location) {
        self.pending_select.replace(None);
        self.history.borrow_mut().push(location.clone());
        self.show(location);
    }

    /// 导航过去并把 `uri` 选中（`FileManager1::ShowItems` / `--select`）。
    pub fn navigate_selecting(self: &Rc<Self>, location: Location, uri: String) {
        self.pending_select.replace(Some(uri));
        self.history.borrow_mut().push(location.clone());
        self.show(location);
    }

    /// 只显示，不入历史（前进/后退/刷新用）。
    pub fn show(self: &Rc<Self>, location: Location) {
        self.generation.set(self.generation.get() + 1);
        let generation = self.generation.get();
        self.listing.replace(None);
        self.store.remove_all();
        self.stack.set_visible_child_name("loading");
        self.tab_label.set_text(location.name());
        self.location.replace(Some(location.clone()));
        self.load_started.set(Some(Instant::now()));
        self.first_batch_logged.set(false);
        self.notify();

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
                    tracing::debug!("代际不符，丢弃旧枚举的行");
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
            if let Some(this) = weak.upgrade() {
                if this.generation.get() == generation {
                    this.update_stack_page();
                }
            }
        });
    }

    /// 切视图（列表 / 图标）。
    pub fn set_mode(&self, mode: ViewMode) {
        if self.mode.get() == mode {
            return;
        }
        self.mode.set(mode);
        self.content.set_visible_child_name(mode.stack_name());
        self.notify();
    }

    /// 换图标尺寸档并重绑可见格子。
    pub fn set_zoom(&self, zoom: i32) {
        if self.zoom.get() == zoom {
            return;
        }
        self.zoom.set(zoom);
        views::set_icon_zoom(&self.grid, zoom);
        self.notify();
    }

    /// 换排序参数（"排序"菜单驱动）。
    pub fn set_sort(&self, spec: SortSpec) {
        tracing::debug!(?spec, "标签页应用排序");
        self.sorter.set_spec(spec);
        self.notify();
    }

    /// 是否显示隐藏项。
    pub fn show_hidden(&self) -> bool {
        self.hidden.show_hidden()
    }

    /// 切换隐藏项；返回是否变了。
    pub fn set_show_hidden(&self, show_hidden: bool) -> bool {
        if self.hidden.show_hidden() == show_hidden {
            return false;
        }
        self.hidden.set_show_hidden(show_hidden);
        self.update_stack_page();
        true
    }

    /// 打开视图里第 `position` 行，返回它的 uri 与是否目录。
    pub fn uri_at(&self, position: u32) -> Option<(String, bool)> {
        let object = self.sort_model.item(position)?;
        let item = object.downcast::<FileItem>().ok()?;
        let entry = item.entry();
        Some((entry.uri.clone(), entry.is_dir()))
    }

    /// 让第 `position` 行可见并选中它（typeahead / 键盘用）。
    pub fn focus_row(&self, position: u32) {
        self.list
            .widget()
            .scroll_to(position, None, gtk::ListScrollFlags::NONE, None);
        self.grid
            .scroll_to(position, gtk::ListScrollFlags::NONE, None);
        self.selection.select_item(position, true);
    }

    /// 如果请求过"打开后选中某个 URI"，找到它就选中并滚过去。
    fn apply_pending_select(&self) {
        let Some(uri) = self.pending_select.borrow().clone() else {
            return;
        };
        for position in 0..self.sort_model.n_items() {
            let Some(object) = self.sort_model.item(position) else {
                continue;
            };
            let Ok(item) = object.downcast::<FileItem>() else {
                continue;
            };
            if item.entry().uri != uri {
                continue;
            }
            self.focus_row(position);
            self.pending_select.replace(None);
            return;
        }
    }

    /// 当前选中的条目（按列表顺序），给重命名/删除/还原用。
    pub fn selected(&self) -> Vec<Selected> {
        let bitset = self.selection.selection();
        let mut selected = Vec::new();
        for position in 0..self.sort_model.n_items() {
            if !bitset.contains(position) {
                continue;
            }
            let Some(object) = self.sort_model.item(position) else {
                continue;
            };
            let Ok(item) = object.downcast::<FileItem>() else {
                continue;
            };
            let entry = item.entry();
            selected.push(Selected {
                uri: entry.uri.clone(),
                name: entry.name.clone(),
                is_dir: entry.is_dir(),
                trash_orig_path: entry.trash_orig_path.clone(),
            });
        }
        selected
    }

    /// 当前是不是搜索模式。
    pub fn is_searching(&self) -> bool {
        self.searching.get()
    }

    /// 上次搜索的结论（状态栏用）。
    pub fn search_summary(&self) -> Option<String> {
        self.search_summary.borrow().clone()
    }

    /// 在当前目录里递归搜索（会取消上一次搜索）。
    pub fn start_search(self: &Rc<Self>, text: String) {
        self.search_task.replace(None);
        self.store.remove_all();
        self.search_summary.replace(None);
        self.searching.set(true);
        self.list.show_location_column(true);
        self.stack.set_visible_child_name("loading");
        self.generation.set(self.generation.get() + 1);
        let generation = self.generation.get();
        let Some(location) = self.location() else {
            return;
        };
        // "位置"列显示相对搜索根的路径（`proj/src` 比 `file:///tmp/...` 好读）。
        self.list.set_search_root(location.uri());
        let query = SearchQuery {
            root_uri: location.uri().to_string(),
            text,
            include_hidden: self.hidden.show_hidden(),
            limit: SearchQuery::DEFAULT_LIMIT,
        };
        let task = SearchTask::start(query);
        let handle = task.handle();
        self.search_task.replace(Some(task));

        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Some(event) = handle.recv().await {
                let Some(this) = weak.upgrade() else { return };
                if this.generation.get() != generation || !this.searching.get() {
                    return;
                }
                match event {
                    SearchEvent::Rows(rows) => {
                        let items: Vec<FileItem> = rows
                            .into_iter()
                            .map(|hit| FileItem::new(hit.entry))
                            .collect();
                        let position = this.store.n_items();
                        this.store.splice(position, 0, &items);
                        this.stack.set_visible_child_name("content");
                        this.notify();
                    }
                    SearchEvent::End { scanned, truncated } => {
                        let found = this.store.n_items();
                        let summary = if truncated {
                            format!("找到 {found} 项（已达上限，扫描 {scanned} 项）")
                        } else {
                            format!("找到 {found} 项（扫描 {scanned} 项）")
                        };
                        this.search_summary.replace(Some(summary));
                        this.update_stack_page();
                        return;
                    }
                    SearchEvent::Failed(error) => {
                        this.show_error(&error);
                        return;
                    }
                }
            }
        });
    }

    /// 退出搜索，回到目录内容。
    pub fn stop_search(self: &Rc<Self>) {
        if !self.searching.get() {
            return;
        }
        self.search_task.replace(None);
        self.searching.set(false);
        self.search_summary.replace(None);
        self.list.show_location_column(false);
        if let Some(location) = self.location() {
            self.show(location);
        }
    }

    /// 当前是不是在回收站视图里。
    pub fn in_trash(&self) -> bool {
        self.location
            .borrow()
            .as_ref()
            .is_some_and(|location| location.kind() == LocationKind::Trash)
    }

    /// 重新枚举当前地址（操作之后刷新列表；选择会丢，这是 F2 的已知取舍）。
    pub fn reload(self: &Rc<Self>) {
        if let Some(location) = self.location() {
            self.show(location);
        }
    }

    /// 全选当前列表里的所有行。
    pub fn select_all(&self) {
        let count = self.sort_model.n_items();
        tracing::debug!(count, "全选");
        if count == 0 {
            return;
        }
        self.selection.select_range(0, count, true);
        tracing::debug!(selected = self.selection.selection().size(), "全选后");
    }

    /// 按名称前缀找第一行（typeahead）；忽略大小写。
    pub fn find_by_prefix(&self, prefix: &str) -> Option<u32> {
        let prefix = prefix.to_lowercase();
        for position in 0..self.sort_model.n_items() {
            let Some(object) = self.sort_model.item(position) else {
                continue;
            };
            let Ok(item) = object.downcast::<FileItem>() else {
                continue;
            };
            if item.entry().name.to_lowercase().starts_with(&prefix) {
                return Some(position);
            }
        }
        None
    }

    fn append(&self, rows: Vec<Entry>) {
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
        self.apply_pending_select();
        self.notify();
    }

    fn update_stack_page(&self) {
        if self.filter_model.n_items() == 0 {
            let hidden = self.store.n_items();
            if self.searching.get() {
                self.empty_label.set_text("没有找到匹配项");
                self.empty_label.set_visible(true);
            } else if hidden == 0 {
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
        self.apply_pending_select();
        self.notify();
    }

    fn show_error(&self, error: &EntryError) {
        self.error_label.set_text(&error.message);
        self.stack.set_visible_child_name("error");
        self.notify();
    }

    fn notify(&self) {
        (self.on_change)();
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
