//! 窗口：多标签 + 标签组 + 侧栏 + 命令面板（第一排标签、第二排工具栏，Chrome/Firefox 那种）。
//!
//! ```text
//! ╔═══════════════════════════════════════════════════════════════════════════╗
//! ║ [▸组 1][标签1 ✕][标签2 ✕][+]                              [─][□][✕]      ║  ← headerbar
//! ╠═══════════════════════════════════════════════════════════════════════════╣
//! ║ [◀][▶][⟳] [ 地址栏 / 搜索 ···········●] [☆][▤]                            ║  ← 工具栏
//! ╠════════╦══════════════════════════════════════════════════════════════════╣
//! ║ 侧栏   ║ 页面区（gtk::Stack，每个标签一页）                               ║
//! ║ 书签…  ║                                                                  ║
//! ╠════════╩══════════════════════════════════════════════════════════════════╣
//! ║ webkit6 · https://…                                                       ║  ← 状态栏
//! ╚═══════════════════════════════════════════════════════════════════════════╝
//! ```

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use gtk::gio;
use gtk::prelude::*;
use mojia_web_core::bookmarks::Bookmarks;
use mojia_web_core::cli::EngineMode;
use mojia_web_core::history::{self as hcore, HistoryRow};
use mojia_web_core::omnibox::{self, Action, SearchEngines};
use mojia_web_core::permissions::{self, PermissionKind, Permissions};
use mojia_web_core::session::{
    GroupColor, GroupSnapshot, Panel, SplitSnapshot, TabSnapshot, WindowSnapshot,
};
use mojia_web_core::splitview::{Side, SplitView};
use mojia_web_core::suggest::{self, Candidate, Kind, Suggestion};
use mojia_web_core::tabgroups::{GroupId, Groups, StripEntry};
use mojia_web_core::tabsearch::{self, TabRef};
use mojia_web_engine::{Engine, EngineEvent, LoadState, Profile};

use crate::app::AppState;
use crate::downloads::Downloads;
use crate::history_db::HistoryDb;
use crate::palette::Palette;
use crate::prompt;
use crate::sidebar::{self, Sidebar};

/// 一个标签在外壳侧的全部状态（引擎侧的 `TabId` 是它的钥匙）
struct TabView {
    engine_tab: u64,
    chip: gtk::ToggleButton,
    label: gtk::Label,
    page: gtk::Widget,
    title: String,
    uri: String,
    loading: Cell<bool>,
    recency: Cell<u32>,
    /// 已休眠：`page` 是占位控件，真正的 WebView 已释放
    discarded: Cell<bool>,
}

pub struct WebWindow {
    pub window: gtk::ApplicationWindow,
    state: Rc<AppState>,

    // 工具栏
    entry: gtk::Entry,
    back: gtk::Button,
    forward: gtk::Button,
    reload: gtk::Button,
    star: gtk::Button,
    sidebar_button: gtk::Button,
    progress: gtk::ProgressBar,
    status: gtk::Label,

    // 标签条 / 页面区
    tabbar: gtk::Box,
    /// headerbar 里那个"标签条 + 加号"的容器：popover 挂它（稳定、不会被 rebuild_strip 清空）
    tab_strip: gtk::Box,
    plus: gtk::Button,
    pages: gtk::Stack,
    tabs: RefCell<Vec<TabView>>,
    chips: RefCell<HashMap<u64, gtk::ToggleButton>>,
    groups: RefCell<Groups>,
    group_chips: RefCell<HashMap<GroupId, gtk::Box>>,
    active: Cell<usize>,
    syncing: Cell<bool>,

    // 引擎
    engine: RefCell<Box<dyn Engine>>,
    engines: SearchEngines,
    profile: Profile,
    stub: bool,
    /// 隐私窗口：ephemeral 会话、不写历史/会话、权限不记忆
    private: bool,
    self_ref: RefCell<Weak<Self>>,

    // 数据
    bookmarks: RefCell<Bookmarks>,
    downloads: RefCell<Downloads>,
    permissions: RefCell<Permissions>,
    config: mojia_web_core::config::Config,
    /// 正在出声的标签（>0 就抑制空闲锁屏）
    playing_audio: RefCell<std::collections::HashSet<u64>>,
    /// `GtkApplication::inhibit` 返回的 cookie
    idle_cookie: Cell<Option<u32>>,
    history: RefCell<Option<HistoryDb>>,

    // 覆盖层与面板
    sidebar: RefCell<Option<Rc<Sidebar>>>,
    palette: RefCell<Option<Rc<Palette>>>,
    // 标签悬停缩略图
    hover_popover: gtk::Popover,
    hover_picture: gtk::Picture,
    hover_timeout: RefCell<Option<glib::SourceId>>,
    /// 缩略图缓存：tab → (版本号, 纹理)；版本号在导航/加载完成时 +1
    thumb_cache: RefCell<mojia_web_core::lru::LruCache<u64, (u64, gtk::gdk::Texture)>>,
    thumb_rev: RefCell<std::collections::HashMap<u64, u64>>,
    hover_hide: RefCell<Option<glib::SourceId>>,
    thumb_tab: Cell<Option<u64>>,
    // 页内查找（Ctrl+F）
    find_revealer: gtk::Revealer,
    find_entry: gtk::Entry,
    find_label: gtk::Label,
    find_text: RefCell<String>,
    search_popover: gtk::Popover,
    search_entry: gtk::Entry,
    search_list: gtk::ListBox,
    search_hits: RefCell<Vec<usize>>,
    suggest_popover: gtk::Popover,
    suggest_list: gtk::ListBox,
    suggest_hits: RefCell<Vec<Suggestion>>,
    /// 程序化改地址栏文本时（导航/切标签）不要弹补全
    suppress_suggest: Cell<bool>,
    /// 用户正在地址栏里打字：这时引擎发来的 URI 事件不能覆盖输入框
    editing_entry: Cell<bool>,
    /// 页面区宿主：正常模式显示 `pages`（Stack），分屏模式显示 `paned`（左右两栏）
    view_area: gtk::Box,
    /// 左侧栏 + 页面区
    content: gtk::Box,
    // 左右分屏（Firefox Split View）
    split: RefCell<Option<SplitView>>,
    paned: gtk::Paned,
    left_box: gtk::Box,
    right_box: gtk::Box,
    /// 程序化设置分隔位置时不要反过来改比例
    setting_split_position: Cell<bool>,
}

impl WebWindow {
    pub fn open(
        app: &gtk::Application,
        state: Rc<AppState>,
        restore: Option<&WindowSnapshot>,
        initial_target: Option<&str>,
        private: bool,
    ) -> Rc<Self> {
        if let Err(err) = state.paths.ensure_dirs() {
            tracing::warn!("建目录失败：{err}");
        }

        let mut note = None;
        let mut engine = match mojia_web_engine::create(state.engine_mode) {
            Ok(engine) => engine,
            Err(err) => {
                note = Some(err);
                match mojia_web_engine::create(EngineMode::Stub) {
                    Ok(engine) => engine,
                    Err(err) => panic!("连 stub 引擎都建不起来：{err}"),
                }
            }
        };
        let stub = engine.backend() == "stub";
        if stub {
            if let Some(title) = &state.stub_title {
                engine.set_stub_title(title);
            }
        }

        // 数据：书签/下载/历史（数据库坏了只警告，不挡启动）
        let bookmarks = Bookmarks::load(&state.paths.bookmarks_file()).unwrap_or_else(|err| {
            tracing::warn!("{err}（按空书签继续）");
            Bookmarks::new()
        });
        let downloads = Downloads::load(&state.paths.downloads_file());
        let permissions = Permissions::load(&state.paths.permissions_file());
        let config = mojia_web_core::config::Config::load_default(&state.paths);
        let history = match HistoryDb::open(&state.paths.history_db()) {
            Ok(db) => Some(db),
            Err(err) => {
                tracing::warn!("{err}（历史/补全不可用）");
                None
            }
        };

        let search_entry = gtk::Entry::builder()
            .placeholder_text("搜索标签页…（Enter 切换，Esc 关闭）")
            .build();
        let search_list = gtk::ListBox::new();
        search_list.add_css_class("tab-search-list");
        search_list.set_selection_mode(gtk::SelectionMode::Single);

        let suggest_list = gtk::ListBox::new();
        suggest_list.add_css_class("suggest-list");
        suggest_list.set_selection_mode(gtk::SelectionMode::Single);

        let this = Rc::new(Self {
            window: gtk::ApplicationWindow::builder()
                .application(app)
                .title("mojia-web")
                .default_width(1200)
                .default_height(800)
                .build(),
            state: state.clone(),
            entry: gtk::Entry::builder()
                .placeholder_text("输入网址、搜索词，或 :命令")
                .hexpand(true)
                .input_purpose(gtk::InputPurpose::Url)
                .build(),
            back: nav_button("go-previous-symbolic", "后退 (Alt+←)"),
            forward: nav_button("go-next-symbolic", "前进 (Alt+→)"),
            reload: nav_button("view-refresh-symbolic", "重新加载 (Ctrl+R)"),
            star: nav_button("non-starred-symbolic", "收藏当前页 (Ctrl+D)"),
            sidebar_button: nav_button("sidebar-show-symbolic", "侧栏 (F9)"),
            progress: gtk::ProgressBar::new(),
            status: gtk::Label::new(None),
            tabbar: gtk::Box::new(gtk::Orientation::Horizontal, 0),
            tab_strip: gtk::Box::new(gtk::Orientation::Horizontal, 4),
            plus: nav_button("list-add-symbolic", "新建标签 (Ctrl+T)"),
            pages: gtk::Stack::new(),
            tabs: RefCell::new(Vec::new()),
            chips: RefCell::new(HashMap::new()),
            groups: RefCell::new(Groups::new()),
            group_chips: RefCell::new(HashMap::new()),
            active: Cell::new(0),
            syncing: Cell::new(false),
            engine: RefCell::new(engine),
            engines: SearchEngines::default(),
            profile: if private {
                Profile::private(&state.paths)
            } else {
                Profile::default_profile(&state.paths)
            },
            stub,
            private,
            self_ref: RefCell::new(Weak::new()),
            bookmarks: RefCell::new(bookmarks),
            downloads: RefCell::new(downloads),
            permissions: RefCell::new(permissions),
            config: config.clone(),
            playing_audio: RefCell::new(std::collections::HashSet::new()),
            idle_cookie: Cell::new(None),
            history: RefCell::new(history),
            sidebar: RefCell::new(None),
            palette: RefCell::new(None),
            hover_popover: gtk::Popover::new(),
            hover_picture: gtk::Picture::new(),
            hover_timeout: RefCell::new(None),
            thumb_cache: RefCell::new(mojia_web_core::lru::LruCache::new(
                THUMB_CACHE_SIZE,
            )),
            thumb_rev: RefCell::new(std::collections::HashMap::new()),
            hover_hide: RefCell::new(None),
            thumb_tab: Cell::new(None),
            find_revealer: gtk::Revealer::builder()
                .transition_type(gtk::RevealerTransitionType::SlideDown)
                .reveal_child(false)
                .build(),
            find_entry: gtk::Entry::builder()
                .placeholder_text("页内查找…（Enter 下一个，Shift+Enter 上一个，Esc 关闭）")
                .build(),
            find_label: gtk::Label::new(None),
            find_text: RefCell::new(String::new()),
            search_popover: gtk::Popover::new(),
            search_entry,
            search_list,
            search_hits: RefCell::new(Vec::new()),
            suggest_popover: gtk::Popover::new(),
            suggest_list,
            suggest_hits: RefCell::new(Vec::new()),
            suppress_suggest: Cell::new(false),
            editing_entry: Cell::new(false),
            view_area: gtk::Box::new(gtk::Orientation::Vertical, 0),
            content: gtk::Box::new(gtk::Orientation::Horizontal, 0),
            split: RefCell::new(None),
            paned: gtk::Paned::new(gtk::Orientation::Horizontal),
            left_box: split_pane(),
            right_box: split_pane(),
            setting_split_position: Cell::new(false),
        });
        *this.self_ref.borrow_mut() = Rc::downgrade(&this);

        {
            let mut engine = this.engine.borrow_mut();
            engine.configure_downloads(
                this.config.downloads.ask,
                &this.config.download_dir().to_string_lossy(),
            );
        }

        this.build_ui();
        this.wire_actions();
        this.build_hover_popover();
        this.build_search_popover();
        this.build_suggest_popover();
        this.install_keymap();

        // 侧栏 / 面板（要拿 Rc<Self> 的回调）
        let sidebar = Sidebar::new(&this);
        *this.sidebar.borrow_mut() = Some(sidebar.clone());
        this.content.prepend(sidebar.widget());
        sidebar.set_visible(false);

        let palette = Palette::new(&this.entry, &this);
        *this.palette.borrow_mut() = Some(palette);

        // 恢复会话 or 起始页
        match restore {
            Some(window_state) if !window_state.tabs.is_empty() => {
                for tab in &window_state.tabs {
                    this.new_tab(Some(&tab.url));
                }
                this.restore_groups(window_state);
                this.restore_split(window_state);
                let last = this.tabs.borrow().len().saturating_sub(1);
                this.activate(window_state.active.min(last));
            }
            _ => {
                this.new_tab(initial_target);
                if let Ok(count) = std::env::var("MOJIA_WEB_TABS") {
                    if let Ok(count) = count.parse::<usize>() {
                        for _ in 1..count {
                            this.new_tab(Some("mojia://start"));
                        }
                        this.activate(0);
                    }
                }
            }
        }

        if let Some(note) = note {
            this.set_status(&note);
        }
        this.sync_chrome();
        this.refresh_sidebar();
        this.window.present();

        // 验收用：启动即弹标签搜索/侧栏面板/命令面板
        if let Ok(query) = std::env::var("MOJIA_WEB_TAB_SEARCH") {
            let this2 = this.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(400), move || {
                this2.show_tab_search_with(&query);
            });
        }
        if let Ok(panel) = std::env::var("MOJIA_WEB_PANEL") {
            let this2 = this.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(500), move || {
                let panel = match panel.as_str() {
                    "history" => Panel::History,
                    "downloads" => Panel::Downloads,
                    "notes" => Panel::Notes,
                    _ => Panel::Bookmarks,
                };
                this2.open_panel(panel);
            });
        }
        // 验收钩子：假装有页面在放音频，用来验证"抑制空闲锁屏"这条链路
        // （真实路径是 WebView 的 is-playing-audio 信号；无头环境点不到播放按钮）
        if std::env::var("MOJIA_WEB_AUDIO").is_ok() {
            let this2 = this.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(800), move || {
                this2.sync_idle_inhibit(true);
            });
        }
        if std::env::var("MOJIA_WEB_PALETTE").is_ok() {
            let this2 = this.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(500), move || {
                if let Some(palette) = this2.palette.borrow().clone() {
                    palette.show();
                }
            });
        }

        {
            let this2 = this.clone();
            this.window.connect_close_request(move |_| {
                this2.state.save_now();
                this2.save_bookmarks();
                glib::Propagation::Proceed
            });
        }

        this.spawn_event_pump();
        this
    }

    // ---------------------------------------------------------------- 构建

    fn build_ui(&self) {
        self.tabbar.add_css_class("tabbar");
        self.tabbar.set_valign(gtk::Align::Center);
        self.tabbar.set_hexpand(false);
        self.plus.add_css_class("tab-plus");

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::External)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .propagate_natural_width(true)
            .hexpand(false)
            .build();
        scroller.set_child(Some(&self.tabbar));
        scroller.add_css_class("tab-scroller");

        self.tab_strip.add_css_class("tabstrip");
        self.tab_strip.append(&scroller);
        self.tab_strip.append(&self.plus);

        let header = gtk::HeaderBar::new();
        header.set_show_title_buttons(true);
        header.pack_start(&self.tab_strip);
        header.set_title_widget(Some(&gtk::Box::new(gtk::Orientation::Horizontal, 0)));
        header.add_css_class("tab-header");
        self.window.set_titlebar(Some(&header));

        let toolbar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        toolbar.add_css_class("toolbar");
        toolbar.append(&self.back);
        toolbar.append(&self.forward);
        toolbar.append(&self.reload);
        toolbar.append(&self.entry);
        if self.private {
            let badge = gtk::Label::new(Some("隐私"));
            badge.add_css_class("private-badge");
            badge.set_tooltip_text(Some("隐私窗口：不写历史、会话、权限"));
            toolbar.append(&badge);
        }
        toolbar.append(&self.star);
        toolbar.append(&self.sidebar_button);

        self.progress.set_show_text(false);
        self.progress.set_size_request(-1, 3);
        self.progress.set_valign(gtk::Align::Center);
        self.progress.add_css_class("progress-line");
        self.progress.set_fraction(0.0);
        self.progress.set_visible(false);

        self.pages.set_vexpand(true);
        self.pages.set_hexpand(true);
        self.pages.set_transition_type(gtk::StackTransitionType::None);

        // 分屏用的左右两栏（Paned 自带可拖分隔条）；平时整块藏起来
        self.left_box.set_hexpand(true);
        self.right_box.set_hexpand(true);
        self.paned.set_start_child(Some(&self.left_box));
        self.paned.set_end_child(Some(&self.right_box));
        self.paned.set_resize_start_child(true);
        self.paned.set_shrink_start_child(false);
        self.paned.set_resize_end_child(true);
        self.paned.set_shrink_end_child(false);
        self.paned.set_visible(false);
        self.paned.set_vexpand(true);
        self.paned.set_hexpand(true);

        self.view_area.set_vexpand(true);
        self.view_area.set_hexpand(true);
        self.view_area.append(&self.pages);
        self.view_area.append(&self.paned);

        self.content.set_vexpand(true);
        self.content.append(&self.view_area);

        self.status.set_xalign(0.0);
        self.status.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        self.status.add_css_class("statusbar");
        self.status.set_text(&if self.private {
            format!("{} · 隐私窗口（不记录历史/会话/权限）", self.backend())
        } else {
            format!("{} · 就绪", self.backend())
        });

        // 页内查找条（默认隐藏）
        let find_bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        find_bar.add_css_class("find-bar");
        let prev = nav_button("go-up-symbolic", "上一个 (Shift+Enter)");
        let next = nav_button("go-down-symbolic", "下一个 (Enter)");
        let close = nav_button("window-close-symbolic", "关闭查找 (Esc)");
        find_bar.append(&self.find_entry);
        find_bar.append(&self.find_label);
        find_bar.append(&prev);
        find_bar.append(&next);
        find_bar.append(&close);
        self.find_revealer.set_child(Some(&find_bar));

        {
            let this = self.this();
            self.find_entry.connect_changed(move |entry| {
                let text = entry.text().to_string();
                *this.find_text.borrow_mut() = text.clone();
                let tab = this.engine_tab();
                this.engine.borrow_mut().find(tab, &text, true);
            });
        }
        {
            let this = self.this();
            self.find_entry.connect_activate(move |_| this.find_next(true));
        }
        {
            let this = self.this();
            prev.connect_clicked(move |_| this.find_next(false));
        }
        {
            let this = self.this();
            next.connect_clicked(move |_| this.find_next(true));
        }
        {
            let this = self.this();
            close.connect_clicked(move |_| this.hide_find());
        }
        // 查找框里的 Esc / Shift+Enter
        let keys = gtk::EventControllerKey::new();
        {
            let this = self.this();
            keys.connect_key_pressed(move |_, keyval, _, state| match keyval {
                gtk::gdk::Key::Escape => {
                    this.hide_find();
                    glib::Propagation::Stop
                }
                gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter
                    if state.contains(gtk::gdk::ModifierType::SHIFT_MASK) =>
                {
                    this.find_next(false);
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            });
        }
        self.find_entry.add_controller(keys);

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&toolbar);
        root.append(&self.find_revealer);
        root.append(&self.progress);
        root.append(&self.content);
        root.append(&self.status);

        // 悬停缩略图：等比缩放的小图，无边框
        self.hover_picture.set_size_request(320, 200);
        self.hover_picture.set_content_fit(gtk::ContentFit::Contain);
        self.hover_picture.add_css_class("thumb-picture");
        // 外面套一个定尺寸的盒子：Popover 自己不怎么吃 size_request，
        // 而 GtkPicture + Contain 在没有 paintable 时自然尺寸是 0（踩过）
        let thumb_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        thumb_box.set_size_request(320, 200);
        thumb_box.append(&self.hover_picture);
        self.hover_popover.set_child(Some(&thumb_box));
        self.hover_popover.set_has_arrow(true);
        // 不抢输入抓取（否则鼠标悬停时会把地址栏/页面输入抢走）
        self.hover_popover.set_autohide(false);
        self.hover_popover.set_can_focus(false);
        // 缩略图浮层给个固定尺寸：GtkPicture + Contain 单独放在 popover 里时
        // 量出来的自然尺寸是 0（踩过），直接给 popover 定死
        self.hover_popover.set_size_request(324, 220);

        self.window.set_child(Some(&root));
        self.window.set_title(Some(&self.title_with_suffix(None)));
        if self.private {
            // 隐私窗口的视觉标识：整窗加 class（CSS 里给工具栏/标题栏上色）+ 工具栏里的胶囊
            self.window.add_css_class("private-window");
        }

        // 拖动分隔条：位置 → 比例（夹在 20%~80%）
        {
            let this = self.this();
            self.paned.connect_position_notify(move |paned| {
                if this.setting_split_position.get() {
                    return;
                }
                let width = paned.width();
                if width <= 0 {
                    return;
                }
                let ratio = paned.position() as f64 / width as f64;
                if let Some(split) = this.split.borrow_mut().as_mut() {
                    split.set_ratio(ratio);
                }
                this.state.schedule_save();
            });
        }
        // 点左/右栏 = 把焦点给那一栏
        for (side, area) in [(Side::Left, self.left_box.clone()), (Side::Right, self.right_box.clone())] {
            let this = self.this();
            let click = gtk::GestureClick::new();
            click.set_propagation_phase(gtk::PropagationPhase::Capture);
            click.connect_pressed(move |_, _, _, _| this.focus_side(side));
            area.add_controller(click);
        }
    }

    fn build_search_popover(&self) {
        let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
        content.add_css_class("tab-search");
        content.append(&self.search_entry);

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(320)
            .build();
        scroller.set_child(Some(&self.search_list));
        content.append(&scroller);

        self.search_popover.set_child(Some(&content));
        self.search_popover.set_parent(&self.tab_strip);
        self.search_popover.set_has_arrow(true);
        self.search_popover.set_width_request(440);

        {
            let this = self.this();
            self.search_entry.connect_changed(move |_| this.refill_search());
        }
        {
            let this = self.this();
            self.search_entry.connect_activate(move |_| this.activate_search_selection());
        }
        {
            let this = self.this();
            self.search_list
                .connect_row_activated(move |_, row| this.activate_search_row(row.index() as usize));
        }
        let keys = gtk::EventControllerKey::new();
        {
            let this = self.this();
            keys.connect_key_pressed(move |_, keyval, _, _| {
                if keyval == gtk::gdk::Key::Escape {
                    this.search_popover.popdown();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
        }
        self.search_entry.add_controller(keys);
    }

    /// 悬停缩略图浮层：必须等 `tabbar` 已经挂在 toplevel 上之后再 `set_parent`，
    /// 否则 `popup()` 会走"widget 不在 toplevel 里"的断言路径把进程带崩（踩过）。
    fn build_hover_popover(&self) {
        // **不要**挂到 `tabbar` 上：`rebuild_strip()` 会清空它的子控件，
        // popover 也是子控件，会被顺手摘掉 → 之后 popup 走"不在 toplevel 里"的断言路径直接崩
        self.hover_popover.set_parent(&self.tab_strip);
    }

    /// 地址栏补全下拉
    fn build_suggest_popover(&self) {
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(320)
            .build();
        scroller.set_child(Some(&self.suggest_list));

        self.suggest_popover.set_child(Some(&scroller));
        self.suggest_popover.set_parent(&self.entry);
        self.suggest_popover.set_has_arrow(false);
        self.suggest_popover.set_width_request(520);
        // **关键**：autohide 的 popover 会抢输入抓取（grab），一弹出来后续按键就进不了
        // 地址栏了 —— 症状是"输入 start 只进去 st"。补全下拉必须不抢焦点、不自动隐藏。
        self.suggest_popover.set_autohide(false);
        self.suggest_popover.set_can_focus(false);

        {
            let this = self.this();
            self.suggest_list.connect_row_activated(move |_, row| {
                this.run_suggestion(row.index() as usize);
            });
        }
        {
            let this = self.this();
            self.entry.connect_changed(move |entry| {
                if !this.suppress_suggest.get() {
                    this.editing_entry.set(true);
                }
                this.refill_suggest(&entry.text());
            });
        }
        {
            let this = self.this();
            let focus = gtk::EventControllerFocus::new();
            focus.connect_leave(move |_| this.editing_entry.set(false));
            self.entry.add_controller(focus);
        }
        {
            let this = self.this();
            self.entry.connect_activate(move |entry| {
                let text = entry.text().to_string();
                this.editing_entry.set(false);
                if this.suggest_popover.is_visible() {
                    if let Some(index) = this.suggest_list.selected_row().map(|row| row.index()) {
                        this.run_suggestion(index as usize);
                        return;
                    }
                }
                this.go_input(&text);
                GtkWindowExt::set_focus(&this.window, None::<&gtk::Widget>);
            });
        }

        // ↑/↓/Esc 在下拉里移动
        let keys = gtk::EventControllerKey::new();
        {
            let this = self.this();
            keys.connect_key_pressed(move |_, keyval, _, _| match keyval {
                gtk::gdk::Key::Down => {
                    if this.suggest_popover.is_visible() {
                        this.move_suggest(1);
                        glib::Propagation::Stop
                    } else {
                        glib::Propagation::Proceed
                    }
                }
                gtk::gdk::Key::Up => {
                    if this.suggest_popover.is_visible() {
                        this.move_suggest(-1);
                        glib::Propagation::Stop
                    } else {
                        glib::Propagation::Proceed
                    }
                }
                gtk::gdk::Key::Escape => {
                    this.suggest_popover.popdown();
                    glib::Propagation::Proceed
                }
                _ => glib::Propagation::Proceed,
            });
        }
        self.entry.add_controller(keys);
    }

    fn wire_actions(&self) {
        self.connect_action("back", |this| this.go_back());
        self.connect_action("forward", |this| this.go_forward());
        self.connect_action("reload", |this| this.reload_or_stop());
        self.connect_action("focus-url", |this| this.focus_url());

        {
            let this = self.this();
            self.back.connect_clicked(move |_| this.go_back());
        }
        {
            let this = self.this();
            self.forward.connect_clicked(move |_| this.go_forward());
        }
        {
            let this = self.this();
            self.reload.connect_clicked(move |_| this.reload_or_stop());
        }
        {
            let this = self.this();
            self.plus.connect_clicked(move |_| {
                this.new_tab(None);
            });
        }
        {
            let this = self.this();
            self.star.connect_clicked(move |_| this.toggle_bookmark_current());
        }
        {
            let this = self.this();
            self.sidebar_button.connect_clicked(move |_| this.toggle_sidebar());
        }
    }

    fn connect_action(&self, name: &str, f: impl Fn(&Rc<Self>) + 'static) {
        let action = gio::SimpleAction::new(name, None);
        let this = self.this();
        let f = Rc::new(f);
        action.connect_activate(move |_, _| f(&this));
        self.window.add_action(&action);
    }

    fn install_keymap(self: &Rc<Self>) {
        let controller = gtk::EventControllerKey::new();
        controller.set_propagation_phase(gtk::PropagationPhase::Capture);
        let this = self.clone();
        controller.connect_key_pressed(move |_, keyval, _, state| {
            // 浮层打开时把 Esc 让给它
            let palette_visible = this
                .palette
                .borrow()
                .as_ref()
                .map(|palette| palette.is_visible())
                .unwrap_or(false);
            if keyval == gtk::gdk::Key::Escape && palette_visible {
                if let Some(palette) = this.palette.borrow().clone() {
                    palette.popdown();
                }
                return glib::Propagation::Stop;
            }
            if keyval == gtk::gdk::Key::Escape
                && (this.search_popover.is_visible() || this.suggest_popover.is_visible())
            {
                return glib::Propagation::Proceed;
            }
            // 查找条开着时 Esc 优先"关查找条"（窗口级 Capture 会先于查找框自己的控制器）
            if keyval == gtk::gdk::Key::Escape && this.find_revealer.reveals_child() {
                this.hide_find();
                return glib::Propagation::Stop;
            }
            let Some(name) = keyval.name() else {
                return glib::Propagation::Proceed;
            };
            let chord = mojia_web_core::command::chord(
                state.contains(gtk::gdk::ModifierType::CONTROL_MASK),
                state.contains(gtk::gdk::ModifierType::SHIFT_MASK),
                state.contains(gtk::gdk::ModifierType::ALT_MASK),
                state.contains(gtk::gdk::ModifierType::SUPER_MASK),
                &name,
            );
            match mojia_web_core::command::by_chord(&chord) {
                Some(command) => {
                    this.run_command(command.id);
                    glib::Propagation::Stop
                }
                None => glib::Propagation::Proceed,
            }
        });
        self.window.add_controller(controller);
    }

    fn this(&self) -> Rc<Self> {
        self.self_ref
            .borrow()
            .upgrade()
            .expect("构造期不该调用 self.this()")
    }

    /// 命令分发：键盘、命令面板、菜单、手势（W6）共用同一个入口
    pub(crate) fn run_command(self: &Rc<Self>, id: &str) {
        match id {
            "nav.back" => self.go_back(),
            "nav.forward" => self.go_forward(),
            "nav.reload" => self.reload_or_stop(),
            "nav.hard_reload" => self.reload_hard(),
            "nav.stop" => self.stop(),
            "focus.url" => self.focus_url(),
            "tab.new" => {
                self.new_tab(None);
            }
            "tab.close" => self.close_active_tab(),
            "tab.next" => self.cycle_tab(1),
            "tab.prev" => self.cycle_tab(-1),
            "tab.search" => self.show_tab_search(),
            "tab.discard" => {
                // 当前标签不能休眠（会看不见）；休眠"最久没看的另一个"
                let me = self.active.get();
                let other = {
                    let tabs = self.tabs.borrow();
                    tabs.iter()
                        .enumerate()
                        .filter(|(index, tab)| *index != me && !tab.discarded.get())
                        .max_by_key(|(_, tab)| tab.recency.get())
                        .map(|(index, _)| index)
                };
                match other {
                    Some(index) => {
                        self.discard_tab(index);
                        self.set_status("已休眠一个标签（点它恢复）");
                    }
                    None => self.set_status("没有可以休眠的标签"),
                }
            }
            "bookmark.toggle" => self.toggle_bookmark_current(),
            "bookmarks.export" => self.export_bookmarks(),
            "bookmarks.import" => self.import_bookmarks(),
            "history.clear" => self.history_clear(),
            "split.toggle" => self.toggle_split(),
            "split.focus_left" => self.focus_side(Side::Left),
            "split.focus_right" => self.focus_side(Side::Right),
            "sidebar.toggle" => self.toggle_sidebar(),
            "panel.bookmarks" => self.open_panel(Panel::Bookmarks),
            "panel.history" => self.open_panel(Panel::History),
            "panel.downloads" => self.open_panel(Panel::Downloads),
            "panel.notes" => self.open_panel(Panel::Notes),
            "group.new" => self.group_new(),
            "group.collapse" => self.group_toggle_collapse(),
            "group.close" => self.group_close(),
            "palette.show" => {
                if let Some(palette) = self.palette.borrow().clone() {
                    palette.show();
                }
            }
            "devtools.toggle" => {
                let tab = self.engine_tab();
                self.engine.borrow_mut().toggle_devtools(tab);
                // WebKit 的 inspector 是发行版构建决定的：Ubuntu 的 libwebkitgtk-6.0
                // 没带 inspector 前端资源，这里就是空操作（docs/21 §21.3 有记录）
                self.set_status("DevTools：调用 WebKit inspector（发行版构建可能未带前端）");
            }
            "page.print" => {
                let tab = self.engine_tab();
                let parent = self.window.clone().upcast_ref::<gtk::Window>().clone();
                self.engine.borrow_mut().print(tab, Some(&parent));
                self.set_status("打印：已打开打印对话框");
            }
            "find.show" => self.show_find(),
            "find.next" => self.find_next(true),
            "find.prev" => self.find_next(false),
            "zoom.in" => self.zoom(1.1),
            "zoom.out" => self.zoom(1.0 / 1.1),
            "zoom.reset" => self.set_zoom(1.0),
            "fullscreen.toggle" => {
                if self.window.is_fullscreen() {
                    self.window.unfullscreen();
                } else {
                    self.window.fullscreen();
                }
            }
            "win.new" => {
                if let Some(app) = self.window.application() {
                    self.state.open_window(&app, None, None, false);
                }
            }
            "win.new_private" => {
                if let Some(app) = self.window.application() {
                    self.state.open_window(&app, None, None, true);
                }
            }
            "quit" => {
                self.state.save_now();
                self.save_bookmarks();
                if let Some(app) = self.window.application() {
                    app.quit();
                }
            }
            other => tracing::debug!("未处理的命令 {other}"),
        }
    }

    // ---------------------------------------------------------------- 标签

    fn new_tab(self: &Rc<Self>, target: Option<&str>) -> usize {
        let engine_tab = {
            let mut engine = self.engine.borrow_mut();
            engine.new_tab(&self.profile)
        };
        let Some(page) = self.engine.borrow().widget(engine_tab) else {
            tracing::error!("引擎没给标签 {engine_tab} 的控件");
            return self.active.get();
        };

        let label = gtk::Label::new(Some("新标签"));
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        label.set_width_chars(12);
        label.set_max_width_chars(20);
        label.set_xalign(0.0);
        label.add_css_class("tab-label");

        let close = gtk::Button::from_icon_name("window-close-symbolic");
        close.add_css_class("tab-close");
        close.set_tooltip_text(Some("关闭标签 (Ctrl+W)"));

        let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        content.append(&label);
        content.append(&close);

        let chip = gtk::ToggleButton::builder().child(&content).build();
        chip.add_css_class("tab-chip");
        chip.set_hexpand(false);
        chip.set_size_request(176, -1);

        let engine_id = engine_tab;
        {
            let this = self.clone();
            chip.connect_toggled(move |chip| {
                if this.syncing.get() || !chip.is_active() {
                    return;
                }
                if let Some(index) = this.index_of_engine_tab(engine_id) {
                    if this.active.get() != index {
                        this.activate(index);
                    }
                }
            });
        }
        {
            let this = self.clone();
            close.connect_clicked(move |_| {
                if let Some(index) = this.index_of_engine_tab(engine_id) {
                    this.close_tab(index);
                }
            });
        }

        // 悬停 400ms → 抓缩略图
        {
            let this = self.clone();
            let motion = gtk::EventControllerMotion::new();
            motion.connect_enter(move |_, _, _| this.schedule_thumbnail(engine_tab));
            motion.connect_leave({
                let this = self.clone();
                move |_| this.cancel_thumbnail()
            });
            chip.add_controller(motion);
        }

        // 右键菜单（分屏的发现入口，和 Firefox 的标签右键一致）
        {
            let this = self.clone();
            let chip_for_menu = chip.clone();
            let click = gtk::GestureClick::new();
            click.set_button(3);
            click.connect_pressed(move |gesture, _, x, y| {
                let popover = this.tab_menu(engine_tab);
                popover.set_parent(&chip_for_menu);
                if let Some(widget) = gesture.widget() {
                    let rect = gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1);
                    let _ = widget;
                    popover.set_pointing_to(Some(&rect));
                }
                popover.connect_closed(|popover| {
                    popover.unparent();
                });
                popover.popup();
            });
            chip.add_controller(click);
        }

        let page_name = format!("tab{engine_tab}");
        self.pages.add_named(&page, Some(&page_name));
        self.chips.borrow_mut().insert(engine_tab, chip.clone());
        self.tabs.borrow_mut().push(TabView {
            engine_tab,
            chip,
            label,
            page,
            title: String::new(),
            uri: String::new(),
            loading: Cell::new(false),
            recency: Cell::new(0),
            discarded: Cell::new(false),
        });

        self.rebuild_strip();
        let index = self.tabs.borrow().len() - 1;
        self.activate(index);
        self.go_input(target.unwrap_or("mojia://start"));
        self.state.schedule_save();
        index
    }

    pub(crate) fn open_tab(self: &Rc<Self>, target: Option<&str>) {
        self.new_tab(target);
        self.window.present();
    }

    pub(crate) fn open_url_new_tab(self: &Rc<Self>, url: &str) {
        self.new_tab(Some(url));
    }

    fn index_of_engine_tab(&self, engine_tab: u64) -> Option<usize> {
        self.tabs
            .borrow()
            .iter()
            .position(|tab| tab.engine_tab == engine_tab)
    }

    fn activate(&self, index: usize) {
        if index >= self.tabs.borrow().len() {
            return;
        }
        // 休眠的标签：先重建页面
        if !self.ensure_live(index) {
            self.set_status("这个标签恢复失败（可以重新加载或关掉）");
        }

        // ── 分屏模式 ──────────────────────────────────────────────
        // 点已在分屏里的标签 → 把焦点切到那一栏；
        // 点第三个标签 → 换掉"当前焦点那一栏"（Firefox Split View 就是这样）
        // 先 clone 再 if let：`if let Some(x) = cell.borrow().clone()` 的借用会活到整个块，
        // 块里再 borrow_mut() 必 panic（这是本项目第三次踩同一个坑，见 docs/21 §18.3）
        let split_state = self.split.borrow().clone();
        if let Some(split) = split_state {
            let engine_tab = self.tabs.borrow()[index].engine_tab;
            match split.side_of(engine_tab) {
                Some(side) => {
                    if let Some(state) = self.split.borrow_mut().as_mut() {
                        state.focus_side(side);
                    }
                }
                None => self.replace_pane(split.focus, engine_tab),
            }
            self.set_active_tab(index);
            self.sync_split_css();
            return;
        }

        // 组折叠时看不见的标签：先展开它所在的组（否则用户"切过去了但看不见"）
        let engine_tab = self.tabs.borrow()[index].engine_tab;
        let hidden_group = if self.groups.borrow().is_hidden(engine_tab) {
            self.groups.borrow().group_of(engine_tab)
        } else {
            None
        };
        if let Some(group) = hidden_group {
            self.groups.borrow_mut().toggle_collapsed(group);
            self.rebuild_strip();
        }

        self.set_active_tab(index);
        self.pages
            .set_visible_child_name(&format!("tab{engine_tab}"));
    }

    /// 只改"当前标签"与工具栏，不动页面可见性（分屏/非分屏共用）
    fn set_active_tab(&self, index: usize) {
        if index >= self.tabs.borrow().len() {
            return;
        }
        self.active.set(index);
        self.syncing.set(true);
        {
            let mut tabs = self.tabs.borrow_mut();
            for (i, tab) in tabs.iter_mut().enumerate() {
                if i != index {
                    tab.recency.set(tab.recency.get().saturating_add(1));
                }
            }
            let tab = &mut tabs[index];
            tab.recency.set(0);
            tab.chip.set_active(true);
            self.set_entry_text(&tab.uri);
        }
        self.syncing.set(false);
        self.sync_chrome();
        GtkWindowExt::set_focus(&self.window, None::<&gtk::Widget>);
        self.state.schedule_save();

        let this = self.this();
        this.maybe_discard();
    }

    /// 折叠组之后，让焦点落到第一个可见标签上（否则"看不见但还在前台"）
    fn activate_first_visible(&self) {
        let tabs = self.tabs.borrow();
        let groups = self.groups.borrow();
        let visible = tabs
            .iter()
            .position(|tab| !groups.is_hidden(tab.engine_tab));
        drop(tabs);
        drop(groups);
        if let Some(index) = visible {
            self.activate(index);
        }
    }

    fn cycle_tab(&self, delta: i32) {
        let tabs = self.tabs.borrow();
        if tabs.len() < 2 {
            return;
        }
        let groups = self.groups.borrow();
        let visible: Vec<usize> = tabs
            .iter()
            .enumerate()
            .filter(|(_, tab)| !groups.is_hidden(tab.engine_tab))
            .map(|(index, _)| index)
            .collect();
        if visible.is_empty() {
            return;
        }
        let current = self.active.get();
        let position = visible.iter().position(|i| *i == current).unwrap_or(0) as i32;
        let next = (position + delta).rem_euclid(visible.len() as i32) as usize;
        let target = visible[next];
        drop(tabs);
        drop(groups);
        self.activate(target);
    }

    fn close_active_tab(self: &Rc<Self>) {
        self.close_tab(self.active.get());
    }

    fn close_tab(self: &Rc<Self>, index: usize) {
        if index >= self.tabs.borrow().len() {
            return;
        }
        if self.tabs.borrow().len() == 1 {
            self.state.save_now();
            self.save_bookmarks();
            self.window.close();
            return;
        }

        // 关掉正在分屏的标签 → 先退出分屏（另一栏回到整页）
        let engine_tab = self.tabs.borrow()[index].engine_tab;
        if self
            .split
            .borrow()
            .as_ref()
            .map(|split| split.side_of(engine_tab).is_some())
            .unwrap_or(false)
        {
            self.exit_split();
        }

        let removed = self.tabs.borrow_mut().remove(index);
        self.chips.borrow_mut().remove(&removed.engine_tab);
        self.thumb_cache.borrow_mut().remove(&removed.engine_tab);
        self.thumb_rev.borrow_mut().remove(&removed.engine_tab);
        self.pages.remove(&removed.page);
        self.engine.borrow_mut().close_tab(removed.engine_tab);

        let alive: Vec<u64> = self.tabs.borrow().iter().map(|tab| tab.engine_tab).collect();
        self.groups.borrow_mut().retain(&alive);
        self.rebuild_strip();

        let next = index.min(self.tabs.borrow().len() - 1);
        self.activate(next);
        self.state.schedule_save();
    }

    pub(crate) fn tabs_snapshot(&self) -> WindowSnapshot {
        let tabs = self.tabs.borrow();
        let groups = self.groups.borrow();
        let index_of = |engine_tab: u64| tabs.iter().position(|tab| tab.engine_tab == engine_tab);

        let groups_snapshot: Vec<GroupSnapshot> = groups
            .groups
            .iter()
            .map(|group| GroupSnapshot {
                name: group.name.clone(),
                color: group.color,
                collapsed: group.collapsed,
                tabs: group.tabs.iter().filter_map(|tab| index_of(*tab)).collect(),
            })
            .filter(|group| !group.tabs.is_empty())
            .collect();

        let split = self.split.borrow().as_ref().and_then(|split| {
            let left = index_of(split.left)?;
            let right = index_of(split.right)?;
            Some(SplitSnapshot {
                left,
                right,
                ratio: split.ratio,
                focus_right: split.focus == Side::Right,
            })
        });

        WindowSnapshot {
            tabs: tabs
                .iter()
                .map(|tab| TabSnapshot {
                    url: if tab.uri.is_empty() {
                        "mojia://start".to_string()
                    } else {
                        tab.uri.clone()
                    },
                    title: tab.title.clone(),
                })
                .collect(),
            active: self.active.get().min(tabs.len().saturating_sub(1)),
            groups: groups_snapshot,
            split,
        }
    }

    fn restore_groups(&self, window_state: &WindowSnapshot) {
        let engine_tabs: Vec<u64> = self.tabs.borrow().iter().map(|tab| tab.engine_tab).collect();
        for group in &window_state.groups {
            let members: Vec<u64> = group
                .tabs
                .iter()
                .filter_map(|index| engine_tabs.get(*index).copied())
                .collect();
            if members.is_empty() {
                continue;
            }
            let mut groups = self.groups.borrow_mut();
            let Some(id) = groups.create(&members, Some(group.color)) else {
                continue;
            };
            groups.set_name(id, group.name.as_deref());
            if group.collapsed != groups.get(id).map(|g| g.collapsed).unwrap_or(false) {
                groups.toggle_collapsed(id);
            }
        }
        self.rebuild_strip();
    }

    // ---------------------------------------------------------------- 缩略图 / 休眠

    /// 悬停 400ms 才抓图：鼠标扫过一排标签时不至于每格都发一次请求
    fn schedule_thumbnail(self: &Rc<Self>, engine_tab: u64) {
        // 已经在显示这个标签的缩略图了：别重复抓（enter 事件会重复来）
        if self.thumb_tab.get() == Some(engine_tab) && self.hover_popover.is_visible() {
            self.cancel_hover_hide();
            return;
        }
        self.cancel_thumbnail();

        // 缓存命中且没换过页：直接弹，不用再等 400ms / 再抓一次
        let cached = {
            let rev = self.thumb_rev_for(engine_tab);
            match self.thumb_cache.borrow_mut().get(&engine_tab) {
                Some((cached_rev, texture)) if *cached_rev == rev => Some(texture.clone()),
                _ => None,
            }
        };
        if let Some(texture) = cached {
            tracing::debug!("thumbnail: 命中缓存 tab={engine_tab}");
            self.show_thumbnail(engine_tab, &texture);
            return;
        }

        let this = self.clone();
        let id = glib::timeout_add_local_once(std::time::Duration::from_millis(400), move || {
            *this.hover_timeout.borrow_mut() = None;
            let this2 = this.clone();
            this.engine.borrow_mut().snapshot(
                engine_tab,
                Box::new(move |texture| {
                    tracing::debug!(
                        "thumbnail: 抓图 tab={engine_tab} ok={}",
                        texture.is_some()
                    );
                    if let Some(texture) = texture {
                        this2.show_thumbnail(engine_tab, &texture);
                    }
                }),
            );
        });
        *self.hover_timeout.borrow_mut() = Some(id);
    }

    /// 鼠标离开标签：稍等一下再收（否则"弹出来后指针在浮层上"会把浮层关掉）
    fn cancel_thumbnail(&self) {
        if let Some(id) = self.hover_timeout.borrow_mut().take() {
            id.remove();
        }
        if !self.hover_popover.is_visible() {
            return;
        }
        self.cancel_hover_hide();
        let this = self.this();
        let id = glib::timeout_add_local_once(std::time::Duration::from_millis(250), move || {
            *this.hover_hide.borrow_mut() = None;
            this.hover_popover.popdown();
            this.thumb_tab.set(None);
        });
        *self.hover_hide.borrow_mut() = Some(id);
    }

    fn thumb_rev_for(&self, engine_tab: u64) -> u64 {
        self.thumb_rev
            .borrow()
            .get(&engine_tab)
            .copied()
            .unwrap_or(0)
    }

    /// 页面内容可能变了：把缩略图标记为过期（下次悬停重抓）
    fn bump_thumb_rev(&self, engine_tab: u64) {
        let mut map = self.thumb_rev.borrow_mut();
        let entry = map.entry(engine_tab).or_insert(0);
        *entry = entry.wrapping_add(1);
    }

    fn cancel_hover_hide(&self) {
        if let Some(id) = self.hover_hide.borrow_mut().take() {
            id.remove();
        }
    }

    /// 某个子控件在窗口坐标系里的位置（`popover.set_pointing_to` 用的是 parent 的坐标系）
    fn rect_below(&self, widget: &impl IsA<gtk::Widget>, width: i32) -> gtk::gdk::Rectangle {
        let widget = widget.as_ref();
        // GTK 4.12+：用 bounds + compute_point 代替已废弃的 allocation/translate_coordinates
        let bounds = widget.compute_bounds(&self.tab_strip).unwrap_or_default();
        let (x, y, height) = (
            bounds.x() as i32,
            bounds.y() as i32,
            bounds.height() as i32,
        );
        gtk::gdk::Rectangle::new(x + width.max(1) / 2, y + height, 1, 1)
    }

    fn show_thumbnail(&self, engine_tab: u64, texture: &gtk::gdk::Texture) {
        let Some(index) = self.index_of_engine_tab(engine_tab) else {
            return;
        };
        let (chip, discarded) = {
            let tabs = self.tabs.borrow();
            (tabs[index].chip.clone(), tabs[index].discarded.get())
        };
        if discarded || !chip.is_visible() {
            return;
        }
        {
            let rev = self.thumb_rev_for(engine_tab);
            self.thumb_cache
                .borrow_mut()
                .insert(engine_tab, (rev, texture.clone()));
        }
        self.hover_picture.set_paintable(Some(texture));
        self.thumb_tab.set(Some(engine_tab));
        self.cancel_hover_hide();

        let rect = self.rect_below(&chip, chip.width());
        self.hover_popover.set_pointing_to(Some(&rect));
        if !self.hover_popover.is_visible() {
            self.hover_popover.popup();
        }
    }

    /// 把某个标签休眠：释放 WebView，占位页顶上（点标签会自动恢复）
    fn discard_tab(&self, index: usize) {
        if index >= self.tabs.borrow().len() || self.tabs.borrow()[index].discarded.get() {
            return;
        }
        let (engine_tab, placeholder) = {
            let tabs = self.tabs.borrow();
            let tab = &tabs[index];
            (tab.engine_tab, placeholder_page())
        };
        self.engine.borrow_mut().discard(engine_tab);
        self.thumb_cache.borrow_mut().remove(&engine_tab);
        self.thumb_rev.borrow_mut().remove(&engine_tab);

        let old = self.tabs.borrow()[index].page.clone();
        self.pages.remove(&old);
        drop(old); // 真正释放 WebView
        self.pages
            .add_named(&placeholder, Some(&format!("tab{engine_tab}")));

        {
            let mut tabs = self.tabs.borrow_mut();
            let tab = &mut tabs[index];
            tab.page = placeholder;
            tab.discarded.set(true);
            tab.chip.add_css_class("discarded");
            tab.chip.set_tooltip_text(Some("已休眠（点一下恢复）"));
        }
        self.state.schedule_save();
    }

    /// 恢复休眠的标签：重建 WebView 并放回 Stack
    fn ensure_live(&self, index: usize) -> bool {
        if index >= self.tabs.borrow().len() || !self.tabs.borrow()[index].discarded.get() {
            return true;
        }
        let (engine_tab, uri) = {
            let tabs = self.tabs.borrow();
            let tab = &tabs[index];
            (tab.engine_tab, tab.uri.clone())
        };
        if !self.engine.borrow_mut().restore(engine_tab, &uri) {
            return false;
        }
        let Some(page) = self.engine.borrow().widget(engine_tab) else {
            return false;
        };
        let placeholder = self.tabs.borrow()[index].page.clone();
        self.pages.remove(&placeholder);
        self.pages
            .add_named(&page, Some(&format!("tab{engine_tab}")));
        {
            let mut tabs = self.tabs.borrow_mut();
            let tab = &mut tabs[index];
            tab.page = page;
            tab.discarded.set(false);
            tab.chip.remove_css_class("discarded");
        }
        true
    }

    /// 超过 `[memory] max_live_tabs` 就把最久没看、且不受保护的标签休眠
    fn maybe_discard(self: &Rc<Self>) {
        let limit = self.config.memory.max_live_tabs;
        if limit == 0 {
            return;
        }
        let keep = self.engine_tab();
        let split = self.split.borrow().clone();
        let playing = self.playing_audio.borrow().clone();
        let live: Vec<mojia_web_core::memory::LiveTab> = {
            let tabs = self.tabs.borrow();
            tabs.iter()
                .filter(|tab| !tab.discarded.get())
                .map(|tab| mojia_web_core::memory::LiveTab {
                    id: tab.engine_tab,
                    recency: tab.recency.get(),
                    pinned: false,
                    playing_audio: playing.contains(&tab.engine_tab),
                    in_split: split
                        .as_ref()
                        .map(|split| split.side_of(tab.engine_tab).is_some())
                        .unwrap_or(false),
                })
                .collect()
        };
        let victims = mojia_web_core::memory::plan(&live, limit, keep);
        if victims.is_empty() {
            return;
        }
        tracing::debug!("休眠：live={} limit={limit} 丢 {victims:?}", live.len());
        for id in victims {
            if let Some(index) = self.index_of_engine_tab(id) {
                self.discard_tab(index);
            }
        }
    }

    // ---------------------------------------------------------------- 左右分屏

    pub(crate) fn is_private(&self) -> bool {
        self.private
    }

    pub(crate) fn split_active(&self) -> bool {
        self.split.borrow().is_some()
    }

    fn page_of(&self, engine_tab: u64) -> Option<gtk::Widget> {
        self.tabs
            .borrow()
            .iter()
            .find(|tab| tab.engine_tab == engine_tab)
            .map(|tab| tab.page.clone())
    }

    /// 进左右分屏：左栏 `left`、右栏 `right`（两个不同的标签）
    fn enter_split(self: &Rc<Self>, left_tab: u64, right_tab: u64) {
        if self.split.borrow().is_some() {
            self.exit_split();
        }
        let Some(split) = SplitView::new(left_tab, right_tab) else {
            self.set_status("同一个标签不能分屏");
            return;
        };

        // 把这两页从 Stack 里摘出来，放进左右两栏
        for tab in [left_tab, right_tab] {
            if let Some(page) = self.page_of(tab) {
                self.pages.remove(&page);
            }
        }
        if let Some(page) = self.page_of(left_tab) {
            self.left_box.append(&page);
        }
        if let Some(page) = self.page_of(right_tab) {
            self.right_box.append(&page);
        }

        let focus_tab = split.tab(split.focus);
        *self.split.borrow_mut() = Some(split);
        self.pages.set_visible(false);
        self.paned.set_visible(true);
        self.sync_split_css();
        if let Some(index) = self.index_of_engine_tab(focus_tab) {
            self.set_active_tab(index);
        }

        let this = self.clone();
        glib::idle_add_local_once(move || this.apply_split_ratio());
        self.state.schedule_save();
        self.set_status("左右分屏：拖分隔条调比例 · Ctrl+Shift+←/→ 切栏 · Ctrl+Shift+S 退出");
    }

    fn exit_split(self: &Rc<Self>) {
        let Some(split) = self.split.borrow_mut().take() else {
            return;
        };
        // 两页放回 Stack（名字不变，还能按 tab id 找到）
        for tab in [split.left, split.right] {
            if let Some(page) = self.page_of(tab) {
                if let Some(parent) = page.parent() {
                    if let Some(box_) = parent.downcast_ref::<gtk::Box>() {
                        box_.remove(&page);
                    }
                }
                self.pages.add_named(&page, Some(&format!("tab{tab}")));
            }
        }
        self.paned.set_visible(false);
        self.pages.set_visible(true);
        self.sync_split_css();

        let focus_tab = split.tab(split.focus);
        if let Some(index) = self.index_of_engine_tab(focus_tab) {
            self.set_active_tab(index);
            self.pages.set_visible_child_name(&format!("tab{focus_tab}"));
        }
        self.state.schedule_save();
        self.set_status("已退出分屏");
    }

    /// 把模型里的比例落到 `GtkPaned` 上（需要控件已经分配了宽度）
    fn apply_split_ratio(&self) {
        let Some(split) = self.split.borrow().clone() else {
            return;
        };
        let width = self.paned.width();
        if width <= 0 {
            return;
        }
        self.setting_split_position.set(true);
        self.paned
            .set_position((width as f64 * split.ratio).round() as i32);
        self.setting_split_position.set(false);
    }

    fn toggle_split(self: &Rc<Self>) {
        if self.split_active() {
            self.exit_split();
            return;
        }
        let current = self.engine_tab();
        // 另一栏挑"最近没用过的可见标签"，都没有就新开一个起始页
        let other = {
            let tabs = self.tabs.borrow();
            let groups = self.groups.borrow();
            tabs.iter()
                .filter(|tab| tab.engine_tab != current && !groups.is_hidden(tab.engine_tab))
                .max_by_key(|tab| tab.recency.get())
                .map(|tab| tab.engine_tab)
        };
        match other {
            Some(other) => self.enter_split(current, other),
            None => {
                let index = self.new_tab(Some("mojia://start"));
                let new_tab = self.tabs.borrow()[index].engine_tab;
                self.enter_split(current, new_tab);
            }
        }
    }

    fn focus_side(&self, side: Side) {
        let Some(split) = self.split.borrow().clone() else {
            return;
        };
        let tab = split.tab(side);
        let Some(index) = self.index_of_engine_tab(tab) else {
            return;
        };
        if let Some(state) = self.split.borrow_mut().as_mut() {
            state.focus_side(side);
        }
        self.set_active_tab(index);
        self.sync_split_css();
    }

    /// 焦点栏的高亮（CSS 里的 `split-focused`）
    fn sync_split_css(&self) {
        let focus = self.split.borrow().as_ref().map(|split| split.focus);
        for (side, area) in [
            (Side::Left, &self.left_box),
            (Side::Right, &self.right_box),
        ] {
            if focus == Some(side) {
                area.add_css_class("split-focused");
            } else {
                area.remove_css_class("split-focused");
            }
        }
    }

    /// 把某一栏换成另一个标签（原来那页放回 Stack）
    fn replace_pane(&self, side: Side, engine_tab: u64) {
        let Some(old) = self.split.borrow().as_ref().map(|split| split.tab(side)) else {
            return;
        };
        if old == engine_tab {
            return;
        }
        let area = match side {
            Side::Left => self.left_box.clone(),
            Side::Right => self.right_box.clone(),
        };
        if let Some(old_page) = self.page_of(old) {
            area.remove(&old_page);
            self.pages
                .add_named(&old_page, Some(&format!("tab{old}")));
        }
        if let Some(page) = self.page_of(engine_tab) {
            self.pages.remove(&page);
            area.append(&page);
        }
        if let Some(state) = self.split.borrow_mut().as_mut() {
            state.replace(side, engine_tab);
        }
        self.state.schedule_save();
    }

    fn restore_split(self: &Rc<Self>, window_state: &WindowSnapshot) {
        let Some(snapshot) = &window_state.split else {
            return;
        };
        let engine_tabs: Vec<u64> = self.tabs.borrow().iter().map(|tab| tab.engine_tab).collect();
        let (Some(&left), Some(&right)) = (
            engine_tabs.get(snapshot.left),
            engine_tabs.get(snapshot.right),
        ) else {
            return;
        };
        self.enter_split(left, right);
        if let Some(state) = self.split.borrow_mut().as_mut() {
            state.set_ratio(snapshot.ratio);
            state.focus_side(if snapshot.focus_right {
                Side::Right
            } else {
                Side::Left
            });
        }
        let focus_tab = self.split.borrow().as_ref().map(|split| split.focused_tab());
        if let Some(index) = focus_tab.and_then(|tab| self.index_of_engine_tab(tab)) {
            self.set_active_tab(index);
        }
        self.sync_split_css();
        let this = self.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(250), move || {
            this.apply_split_ratio();
        });
    }

    /// 标签右键菜单：分屏、关闭、复制链接
    fn tab_menu(self: &Rc<Self>, engine_tab: u64) -> gtk::Popover {
        type MenuAction = Box<dyn Fn(&Rc<WebWindow>)>;
        let content = gtk::Box::new(gtk::Orientation::Vertical, 2);
        content.add_css_class("tab-menu");

        let popover = gtk::Popover::new();
        popover.set_child(Some(&content));
        popover.set_has_arrow(false);

        let item = |label: &str, action: MenuAction| {
            let button = gtk::Button::with_label(label);
            button.add_css_class("flat");
            button.set_halign(gtk::Align::Fill);
            {
                let this = self.clone();
                let popover = popover.clone();
                button.connect_clicked(move |_| {
                    action(&this);
                    popover.popdown();
                });
            }
            content.append(&button);
        };

        if self
            .split
            .borrow()
            .as_ref()
            .map(|split| split.side_of(engine_tab).is_some())
            .unwrap_or(false)
        {
            item("退出分屏", Box::new(|this: &Rc<Self>| this.exit_split()));
        } else {
            // 左/右分屏：这一栏放"被右键的标签"，另一栏放当前焦点标签
            item(
                "在左侧分屏",
                Box::new(move |this: &Rc<Self>| {
                    let current = this.engine_tab();
                    if current == engine_tab {
                        this.set_status("这个标签已经是当前标签，右键另一个标签来分屏");
                        return;
                    }
                    this.enter_split(engine_tab, current);
                }),
            );
            item(
                "在右侧分屏",
                Box::new(move |this: &Rc<Self>| {
                    let current = this.engine_tab();
                    if current == engine_tab {
                        this.set_status("这个标签已经是当前标签，右键另一个标签来分屏");
                        return;
                    }
                    this.enter_split(current, engine_tab);
                }),
            );
        }

        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        item(
            "关闭标签",
            Box::new(move |this: &Rc<Self>| {
                if let Some(index) = this.index_of_engine_tab(engine_tab) {
                    this.close_tab(index);
                }
            }),
        );
        item(
            "复制链接",
            Box::new(move |this: &Rc<Self>| {
                let url = this
                    .tabs
                    .borrow()
                    .iter()
                    .find(|tab| tab.engine_tab == engine_tab)
                    .map(|tab| tab.uri.clone())
                    .unwrap_or_default();
                this.window.clipboard().set_text(&url);
                this.set_status("链接已复制");
            }),
        );

        popover
    }

    // ---------------------------------------------------------------- 标签组

    /// 按 `Groups::strip()` 重建标签条（只重排父容器，不重建控件/页面）
    fn rebuild_strip(&self) {
        while let Some(child) = self.tabbar.first_child() {
            self.tabbar.remove(&child);
        }

        let order: Vec<u64> = self.tabs.borrow().iter().map(|tab| tab.engine_tab).collect();
        let strip = self.groups.borrow().strip(&order);

        // 清掉已经不存在的组的缓存
        let live_groups: Vec<GroupId> = self
            .groups
            .borrow()
            .groups
            .iter()
            .map(|group| group.id)
            .collect();
        self.group_chips
            .borrow_mut()
            .retain(|id, _| live_groups.contains(id));

        for entry in strip {
            match entry {
                StripEntry::Tab(engine_tab) => {
                    if let Some(chip) = self.chips.borrow().get(&engine_tab) {
                        self.tabbar.append(chip);
                    }
                }
                StripEntry::Group {
                    id,
                    color,
                    name,
                    collapsed,
                    tabs,
                } => {
                    let widget = self.group_chip(id, color, &name, collapsed, &tabs);
                    self.tabbar.append(&widget);
                }
            }
        }

        self.regroup_chips();
    }

    fn group_chip(
        &self,
        id: GroupId,
        color: GroupColor,
        name: &str,
        collapsed: bool,
        tabs: &[u64],
    ) -> gtk::Box {
        if let Some(widget) = self.group_chips.borrow().get(&id) {
            if let Some(label) = widget.first_child().and_downcast::<gtk::Button>() {
                label.set_child(Some(&group_label(color, name, collapsed, tabs.len())));
            }
            return widget.clone();
        }

        let widget = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        widget.add_css_class("group-chip");

        let main = gtk::Button::new();
        main.add_css_class("flat");
        main.set_child(Some(&group_label(color, name, collapsed, tabs.len())));
        main.set_tooltip_text(Some(if collapsed {
            "展开标签组"
        } else {
            "折叠标签组"
        }));

        let menu_button = gtk::MenuButton::new();
        menu_button.set_icon_name("pan-down-symbolic");
        menu_button.add_css_class("flat");
        menu_button.add_css_class("group-menu-button");
        menu_button.set_popover(Some(&self.group_menu(id, tabs)));

        widget.append(&main);
        widget.append(&menu_button);
        self.group_chips
            .borrow_mut()
            .insert(id, widget.clone());

        {
            let this = self.this();
            main.connect_clicked(move |_| {
                this.groups.borrow_mut().toggle_collapsed(id);
                this.rebuild_strip();
                // 折叠后当前标签被藏起来的话，切到最近的一个可见标签
                let active_tab = this.engine_tab();
                if this.groups.borrow().is_hidden(active_tab) {
                    this.activate_first_visible();
                }
                this.state.schedule_save();
            });
        }

        widget
    }

    fn group_menu(&self, id: GroupId, tabs: &[u64]) -> gtk::Popover {
        let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
        content.add_css_class("group-menu");

        // 成员列表
        for engine_tab in tabs {
            let title = self
                .tabs
                .borrow()
                .iter()
                .find(|tab| tab.engine_tab == *engine_tab)
                .map(|tab| {
                    if tab.title.is_empty() {
                        tab.uri.clone()
                    } else {
                        tab.title.clone()
                    }
                })
                .unwrap_or_default();
            let button = gtk::Button::with_label(&title);
            button.add_css_class("flat");
            button.add_css_class("group-menu-tab");
            button.set_halign(gtk::Align::Fill);
            {
                let this = self.this();
                let engine_tab = *engine_tab;
                button.connect_clicked(move |_| {
                    if let Some(index) = this.index_of_engine_tab(engine_tab) {
                        this.activate(index);
                    }
                });
            }
            content.append(&button);
        }

        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        // 颜色
        let colors = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        for color in GroupColor::all() {
            let button = gtk::Button::new();
            button.add_css_class("flat");
            button.add_css_class("group-color");
            button.set_tooltip_text(Some(color.name()));
            button.set_child(Some(&color_dot(color)));
            {
                let this = self.this();
                button.connect_clicked(move |_| {
                    this.groups.borrow_mut().set_color(id, color);
                    if let Some(widget) = this.group_chips.borrow().get(&id) {
                        if let Some(label) = widget.first_child().and_downcast::<gtk::Button>() {
                            let group = this.groups.borrow();
                            if let Some(group) = group.get(id) {
                                label.set_child(Some(&group_label(
                                    group.color,
                                    &group.display_name(),
                                    group.collapsed,
                                    group.tabs.len(),
                                )));
                            }
                        }
                    }
                    this.state.schedule_save();
                });
            }
            colors.append(&button);
        }
        content.append(&colors);

        // 改名
        let rename = gtk::Entry::builder()
            .placeholder_text("组名（回车生效，空=恢复默认）")
            .build();
        {
            let this = self.this();
            rename.connect_activate(move |entry| {
                let text = entry.text().to_string();
                this.groups
                    .borrow_mut()
                    .set_name(id, Some(text.as_str()).filter(|t| !t.trim().is_empty()));
                this.rebuild_strip();
                this.state.schedule_save();
            });
        }
        content.append(&rename);

        let close = gtk::Button::with_label("关闭组");
        close.add_css_class("flat");
        {
            let this = self.this();
            close.connect_clicked(move |_| this.close_group(id));
        }
        content.append(&close);

        let dissolve = gtk::Button::with_label("解散组（保留标签）");
        dissolve.add_css_class("flat");
        {
            let this = self.this();
            dissolve.connect_clicked(move |_| {
                this.groups.borrow_mut().dissolve(id);
                this.rebuild_strip();
                this.state.schedule_save();
            });
        }
        content.append(&dissolve);

        let popover = gtk::Popover::new();
        popover.set_child(Some(&content));
        popover
    }

    fn group_new(self: &Rc<Self>) {
        let Some(index) = self.tabs.borrow().get(self.active.get()).map(|t| t.engine_tab) else {
            return;
        };
        if self.groups.borrow().group_of(index).is_some() {
            self.set_status("这个标签已经在组里了");
            return;
        }
        let created = self.groups.borrow_mut().create(&[index], None);
        match created {
            Some(id) => {
                self.rebuild_strip();
                self.state.schedule_save();
                let name = self
                    .groups
                    .borrow()
                    .get(id)
                    .map(|group| group.display_name())
                    .unwrap_or_default();
                self.set_status(&format!("已新建「{name}」：点组头折叠，▾ 改颜色/名字"));
            }
            None => self.set_status("建组失败"),
        }
    }

    fn group_toggle_collapse(self: &Rc<Self>) {
        let Some(engine_tab) = self.tabs.borrow().get(self.active.get()).map(|t| t.engine_tab)
        else {
            return;
        };
        let Some(group) = self.groups.borrow().group_of(engine_tab) else {
            self.set_status("当前标签不在任何组里（Ctrl+Shift+G 建组）");
            return;
        };
        self.groups.borrow_mut().toggle_collapsed(group);
        self.rebuild_strip();
        self.state.schedule_save();
    }

    fn group_close(self: &Rc<Self>) {
        let Some(engine_tab) = self.tabs.borrow().get(self.active.get()).map(|t| t.engine_tab)
        else {
            return;
        };
        let Some(group) = self.groups.borrow().group_of(engine_tab) else {
            self.set_status("当前标签不在任何组里");
            return;
        };
        self.close_group(group);
    }

    fn close_group(self: &Rc<Self>, id: GroupId) {
        let members = self.groups.borrow_mut().close(id);
        for engine_tab in members {
            if let Some(index) = self.index_of_engine_tab(engine_tab) {
                if self.tabs.borrow().len() > 1 {
                    self.close_tab(index);
                }
            }
        }
        self.rebuild_strip();
        self.state.schedule_save();
    }

    fn regroup_chips(&self) {
        let chips: Vec<gtk::ToggleButton> = self
            .tabs
            .borrow()
            .iter()
            .map(|tab| tab.chip.clone())
            .collect();
        let Some(first) = chips.first() else { return };
        first.set_group(None::<&gtk::ToggleButton>);
        for chip in chips.iter().skip(1) {
            chip.set_group(Some(first));
        }
    }

    // ---------------------------------------------------------------- 工具栏同步

    fn sync_chrome(&self) {
        let (uri, title, loading) = {
            let tabs = self.tabs.borrow();
            match tabs.get(self.active.get()) {
                Some(tab) => (tab.uri.clone(), tab.title.clone(), tab.loading.get()),
                None => (String::new(), String::new(), false),
            }
        };

        if !self.entry.has_focus() {
            self.set_entry_text(&uri);
        }
        self.window
            .set_title(Some(&self.title_with_suffix(Some(&title))));

        let (can_back, can_forward) = {
            let engine = self.engine.borrow();
            let tab = self.engine_tab();
            (engine.can_go_back(tab), engine.can_go_forward(tab))
        };
        self.back.set_sensitive(can_back);
        self.forward.set_sensitive(can_forward);
        self.reload.set_icon_name(if loading {
            "process-stop-symbolic"
        } else {
            "view-refresh-symbolic"
        });
        self.progress.set_visible(loading);
        if !loading {
            self.progress.set_fraction(1.0);
        }

        let starred = self.bookmarks.borrow().contains(&uri);
        self.star.set_icon_name(if starred {
            "starred-symbolic"
        } else {
            "non-starred-symbolic"
        });
        self.star
            .set_tooltip_text(Some(if starred { "取消收藏 (Ctrl+D)" } else { "收藏当前页 (Ctrl+D)" }));

        if let Some(sidebar) = self.sidebar.borrow().clone() {
            self.sidebar_button.set_icon_name(if sidebar.is_visible() {
                "sidebar-show-symbolic"
            } else {
                "sidebar-show-right-symbolic"
            });
        }

        if !uri.is_empty() {
            self.status.set_text(&self.status_with_uri(&uri));
        }
    }

    fn engine_tab(&self) -> u64 {
        self.tabs
            .borrow()
            .get(self.active.get())
            .map(|tab| tab.engine_tab)
            .unwrap_or(0)
    }

    fn title_with_suffix(&self, title: Option<&str>) -> String {
        let suffix = match (self.private, self.stub) {
            (true, true) => " [隐私][stub]",
            (true, false) => " [隐私]",
            (false, true) => " [stub]",
            (false, false) => "",
        };
        match title.filter(|t| !t.trim().is_empty()) {
            Some(title) => format!("{title}{suffix}"),
            None => format!("mojia-web{suffix}"),
        }
    }

    /// 状态栏的"backend · URL"，隐私窗口再加个标记（导航会不停覆盖状态栏文字，
    /// 所以标记必须跟着每一行走，不能只在启动时写一次）
    fn status_with_uri(&self, uri: &str) -> String {
        if self.private {
            format!("{} · {uri} · 隐私窗口", self.backend())
        } else {
            format!("{} · {uri}", self.backend())
        }
    }

    fn backend(&self) -> &'static str {
        self.engine.borrow().backend()
    }

    fn set_status(&self, text: &str) {
        self.status.set_text(text);
    }

    // ---------------------------------------------------------------- 导航

    fn go_input(&self, input: &str) {
        tracing::debug!("go_input({input:?}) → {:?}", omnibox::classify(input, &self.engines));
        match omnibox::classify(input, &self.engines) {
            Action::Empty => {}
            Action::Navigate(url) | Action::Local(url) => self.navigate(&url),
            Action::Search { engine, query } => {
                let url = self.engines.url_for(&engine, &query);
                self.navigate(&url);
            }
            Action::External(url) => {
                // 交系统：mailto: 之类
                let _ = gio::AppInfo::launch_default_for_uri(&url, None::<&gio::AppLaunchContext>);
                self.set_status(&format!("交给系统打开：{url}"));
            }
            Action::Command(cmd) => {
                if let Some(command) = mojia_web_core::command::by_id(cmd.trim()) {
                    let this = self.this();
                    this.run_command(command.id);
                } else {
                    self.set_status(&format!("未知命令：{cmd}（F2 看全部）"));
                }
            }
        }
    }

    fn navigate(&self, url: &str) {
        let tab = self.engine_tab();
        self.engine.borrow_mut().navigate(tab, url);
        if let Some(index) = self.index_of_engine_tab(tab) {
            let mut tabs = self.tabs.borrow_mut();
            let entry = &mut tabs[index];
            entry.uri = url.to_string();
            if entry.title.is_empty() {
                entry.label.set_text(url);
            }
        }
        self.set_entry_text(url);
        self.set_status(&format!("{} · {url}", self.backend()));
        self.state.schedule_save();
    }

    fn go_back(&self) {
        let tab = self.engine_tab();
        self.engine.borrow_mut().back(tab);
    }

    fn go_forward(&self) {
        let tab = self.engine_tab();
        self.engine.borrow_mut().forward(tab);
    }

    fn reload_or_stop(&self) {
        let loading = self
            .tabs
            .borrow()
            .get(self.active.get())
            .map(|t| t.loading.get())
            .unwrap_or(false);
        if loading {
            self.stop();
        } else {
            let tab = self.engine_tab();
            self.engine.borrow_mut().reload(tab, false);
        }
    }

    fn reload_hard(&self) {
        let tab = self.engine_tab();
        self.engine.borrow_mut().reload(tab, true);
    }

    fn stop(&self) {
        let tab = self.engine_tab();
        self.engine.borrow_mut().stop(tab);
    }

    /// 程序化改地址栏文本（会抑制补全弹窗）
    fn set_entry_text(&self, text: &str) {
        self.suppress_suggest.set(true);
        self.entry.set_text(text);
        self.suppress_suggest.set(false);
        self.suggest_popover.popdown();
    }

    fn focus_url(&self) {
        self.entry.grab_focus();
        self.entry.select_region(0, -1);
    }

    fn zoom(&self, factor: f64) {
        let tab = self.engine_tab();
        let current = self.engine.borrow().zoom(tab).unwrap_or(1.0);
        let next = (current * factor).clamp(0.25, 5.0);
        self.engine.borrow_mut().set_zoom(tab, next);
        self.set_status(&format!("缩放 {:.0}%", next * 100.0));
    }

    fn set_zoom(&self, factor: f64) {
        let tab = self.engine_tab();
        self.engine.borrow_mut().set_zoom(tab, factor);
        self.set_status(&format!("缩放 {:.0}%", factor * 100.0));
    }

    // ---------------------------------------------------------------- 数据（书签/历史/下载/笔记）

    // ---------------------------------------------------------------- 下载另存为 / 空闲抑制

    /// `downloads.ask = true` 时：弹出「另存为…」，选完再让 WebKit 落盘
    fn ask_download_destination(self: &Rc<Self>, url: &str, suggested: &str, default_dir: &str) {
        let suggested = suggested.to_string();
        let default_dir = default_dir.to_string();
        let dialog = gtk::FileDialog::builder()
            .title("另存为")
            .modal(true)
            .initial_name(&suggested)
            .initial_folder(&gio::File::for_path(&default_dir))
            .build();

        let this = self.clone();
        let url = url.to_string();
        dialog.save(
            Some(&self.window),
            None::<&gio::Cancellable>,
            move |result| match result {
                Ok(file) => {
                    if let Some(path) = file.path() {
                        // 目标可能是个目录或已存在的文件：规整到"目录 + 去重名"
                        let (dir, name) = match (path.parent(), path.file_name()) {
                            (Some(dir), Some(name)) => (dir.to_path_buf(), name.to_string_lossy().to_string()),
                            _ => (
                                std::path::PathBuf::from(&default_dir),
                                suggested.clone(),
                            ),
                        };
                        let target = unique_download_path(&dir, &name);
                        this.engine
                            .borrow_mut()
                            .set_download_destination(&url, &target.to_string_lossy());
                        this.set_status(&format!("下载到 {}", target.display()));
                    }
                }
                Err(_) => {
                    this.engine.borrow_mut().cancel_download(&url);
                    this.set_status("已取消下载");
                }
            },
        );
    }

    /// 有页面在出声 → 抑制空闲（避免看视频被锁屏）；没声音了立刻恢复
    fn sync_idle_inhibit(&self, playing: bool) {
        let Some(app) = self.window.application() else {
            return;
        };
        match (playing, self.idle_cookie.get()) {
            (true, None) => {
                let cookie = app.inhibit(
                    Some(&self.window),
                    gtk::ApplicationInhibitFlags::IDLE,
                    Some("正在播放音频"),
                );
                if cookie != 0 {
                    self.idle_cookie.set(Some(cookie));
                    self.set_status("正在播放音频：已抑制空闲锁屏");
                }
            }
            (false, Some(cookie)) => {
                app.uninhibit(cookie);
                self.idle_cookie.set(None);
                self.set_status("音频已停止：恢复空闲检测");
            }
            _ => {}
        }
    }

    // ---------------------------------------------------------------- 权限 / 证书

    /// 站点要权限：记过的直接放行，没记过的弹窗问（默认拒绝）
    fn on_permission_requested(
        self: &Rc<Self>,
        request_id: u64,
        tab: u64,
        origin: &str,
        kind: PermissionKind,
    ) {
        if origin.is_empty() {
            self.engine.borrow_mut().respond_permission(request_id, false);
            self.set_status(&format!("拒绝权限请求（拿不到站点地址）：{}", kind.label()));
            return;
        }
        tracing::debug!("权限请求：{origin} {} ", kind.label());
        if self.permissions.borrow().is_allowed(origin, kind) {
            self.engine.borrow_mut().respond_permission(request_id, true);
            return;
        }

        let site = permissions::site_label(origin);
        let body = format!("{site}\n\n这个站点想{}。", kind.label());
        self.set_status(&format!("{site} 请求权限：{}", kind.label()));

        let this = self.clone();
        let origin = origin.to_string();
        prompt::ask(
            &self.window,
            "允许这个站点使用权限？",
            &body,
            "允许",
            Some("拒绝"),
            if self.private {
                None // 隐私窗口不提供"记住"
            } else {
                Some("记住这个站点的选择")
            },
            move |choice| {
                this.engine
                    .borrow_mut()
                    .respond_permission(request_id, choice.accepted);
                if choice.remember {
                    let mut permissions = this.permissions.borrow_mut();
                    if choice.accepted {
                        permissions.allow(&origin, kind);
                    } else {
                        permissions.deny(&origin, kind);
                    }
                    drop(permissions);
                    this.save_permissions();
                }
                this.set_status(if choice.accepted {
                    "已允许该权限（本次）"
                } else {
                    "已拒绝该权限"
                });
            },
        );
        let _ = tab;
    }

    /// 证书有问题：让用户选"仍然继续 / 返回"
    fn on_tls_error(self: &Rc<Self>, tab: u64, uri: &str, host: &str) {
        self.set_status(&format!("安全警告：{host} 的证书有问题"));
        let this = self.clone();
        let uri = uri.to_string();
        let host = host.to_string();
        prompt::ask(
            &self.window,
            "证书有问题",
            &format!(
                "{host}\n\n无法确认这个站点的身份（证书无效/过期/域名不匹配）。\n继续访问可能会把你的数据暴露给其他人。"
            ),
            "仍然继续",
            Some("返回"),
            None,
            move |choice| {
                if choice.accepted {
                    this.engine.borrow_mut().allow_tls_host(tab, &host);
                    this.set_status("已临时信任该证书并重新加载");
                } else {
                    this.navigate("mojia://start");
                    let _ = &uri;
                }
            },
        );
    }

    fn save_permissions(&self) {
        if let Err(err) = self
            .permissions
            .borrow()
            .save(&self.state.paths.permissions_file())
        {
            tracing::warn!("权限记忆保存失败：{err}");
        }
    }

    // ---------------------------------------------------------------- 数据

    pub(crate) fn current_uri(&self) -> String {
        self.tabs
            .borrow()
            .get(self.active.get())
            .map(|tab| tab.uri.clone())
            .unwrap_or_default()
    }

    pub(crate) fn current_title(&self) -> String {
        self.tabs
            .borrow()
            .get(self.active.get())
            .map(|tab| {
                if tab.title.is_empty() {
                    tab.uri.clone()
                } else {
                    tab.title.clone()
                }
            })
            .unwrap_or_default()
    }

    pub(crate) fn bookmarks_clone(&self) -> Bookmarks {
        self.bookmarks.borrow().clone()
    }

    pub(crate) fn bookmark_url(&self, id: u64) -> Option<String> {
        self.bookmarks
            .borrow()
            .get(id)
            .map(|bookmark| bookmark.url.clone())
    }

    fn save_bookmarks(&self) {
        let bookmarks = self.bookmarks.borrow();
        if let Err(err) = bookmarks.save(&self.state.paths.bookmarks_file()) {
            tracing::warn!("书签保存失败：{err}");
        }
    }

    fn toggle_bookmark_current(self: &Rc<Self>) {
        let url = self.current_uri();
        if url.is_empty() || url.starts_with("mojia://") {
            self.set_status("内部页不需要收藏");
            return;
        }
        let title = self.current_title();
        let removed = self.bookmarks.borrow_mut().toggle(&url, &title, hcore::now() as u64);
        self.save_bookmarks();
        self.set_status(if removed {
            "已取消收藏"
        } else {
            "已收藏"
        });
        self.sync_chrome();
        self.refresh_sidebar();
    }

    pub(crate) fn remove_bookmark(&self, id: u64) {
        self.bookmarks.borrow_mut().remove(id);
        self.save_bookmarks();
        self.sync_chrome();
    }

    pub(crate) fn history_recent(&self, limit: usize) -> Vec<HistoryRow> {
        self.history
            .borrow()
            .as_ref()
            .map(|db| db.recent(limit))
            .unwrap_or_default()
    }

    pub(crate) fn history_search(&self, query: &str, limit: usize) -> Vec<HistoryRow> {
        self.history
            .borrow()
            .as_ref()
            .map(|db| db.search(query, limit))
            .unwrap_or_default()
    }

    pub(crate) fn history_delete(&self, url: &str) {
        if let Some(db) = self.history.borrow().as_ref() {
            if let Err(err) = db.delete(url) {
                tracing::warn!("{err}");
            }
        }
    }

    pub(crate) fn cancel_download(&self, url: &str) {
        self.engine.borrow_mut().cancel_download(url);
        self.set_status("已取消下载");
    }

    pub(crate) fn remove_download(&self, url: &str) {
        if self.downloads.borrow_mut().remove(url) {
            self.save_downloads();
            self.refresh_sidebar();
        }
    }

    pub(crate) fn retry_download(self: &Rc<Self>, url: &str) {
        // WebKit 没有"重试下载"的 API：重新打开该地址，让下载重新走一遍
        self.new_tab(Some(url));
    }

    pub(crate) fn export_bookmarks(self: &Rc<Self>) {
        let dialog = gtk::FileDialog::builder()
            .title("导出书签")
            .initial_name("bookmarks.html")
            .modal(true)
            .build();
        let this = self.clone();
        dialog.save(
            Some(&self.window),
            None::<&gio::Cancellable>,
            move |result| {
                let Ok(file) = result else { return };
                let Some(path) = file.path() else { return };
                let html = mojia_web_core::bookmarks_io::export_html(&this.bookmarks.borrow());
                match std::fs::write(&path, html) {
                    Ok(()) => this.set_status(&format!("已导出书签：{}", path.display())),
                    Err(err) => this.set_status(&format!("导出失败：{err}")),
                }
            },
        );
    }

    pub(crate) fn import_bookmarks(self: &Rc<Self>) {
        let dialog = gtk::FileDialog::builder()
            .title("导入书签（HTML）")
            .modal(true)
            .build();
        let this = self.clone();
        dialog.open(
            Some(&self.window),
            None::<&gio::Cancellable>,
            move |result| {
                let Ok(file) = result else { return };
                let Some(path) = file.path() else { return };
                let Ok(html) = std::fs::read_to_string(&path) else {
                    this.set_status("读不了这个文件");
                    return;
                };
                let stats = {
                    let mut bookmarks = this.bookmarks.borrow_mut();
                    mojia_web_core::bookmarks_io::import_html(
                        &html,
                        &mut bookmarks,
                        hcore::now() as u64,
                    )
                };
                this.save_bookmarks();
                this.refresh_sidebar();
                this.sync_chrome();
                this.set_status(&format!(
                    "导入完成：新增 {} 条，跳过 {} 条",
                    stats.added, stats.skipped
                ));
                prompt::info(
                    &this.window,
                    "导入书签",
                    &format!("新增 {} 条，跳过 {} 条（重复或非 http 链接）。", stats.added, stats.skipped),
                );
            },
        );
    }

    pub(crate) fn history_count(&self) -> i64 {
        self.history
            .borrow()
            .as_ref()
            .map(|db| db.len())
            .unwrap_or(0)
    }

    pub(crate) fn history_clear(&self) {
        if let Some(db) = self.history.borrow().as_ref() {
            if let Err(err) = db.clear() {
                tracing::warn!("{err}");
            }
        }
        self.refresh_sidebar();
    }

    fn record_visit(&self, index: usize) {
        if self.private {
            return; // 隐私窗口不写历史
        }
        let (url, title) = {
            let tabs = self.tabs.borrow();
            let Some(tab) = tabs.get(index) else { return };
            (
                tab.uri.clone(),
                if tab.title.is_empty() {
                    tab.uri.clone()
                } else {
                    tab.title.clone()
                },
            )
        };
        if url.is_empty() {
            return;
        }
        if let Some(db) = self.history.borrow().as_ref() {
            if let Err(err) = db.record(&url, &title, hcore::now()) {
                tracing::warn!("{err}");
            }
        }
    }

    pub(crate) fn downloads_clone(&self) -> Downloads {
        self.downloads.borrow().clone()
    }

    fn save_downloads(&self) {
        if let Err(err) = self.downloads.borrow().save(&self.state.paths.downloads_file()) {
            tracing::warn!("下载记录保存失败：{err}");
        }
    }

    pub(crate) fn notes(&self) -> Vec<std::path::PathBuf> {
        let dir = self.state.paths.notes_dir();
        let mut notes: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
            .map(|entries| {
                entries
                    .filter_map(Result::ok)
                    .map(|entry| entry.path())
                    .filter(|path| {
                        path.extension()
                            .map(|ext| ext.eq_ignore_ascii_case("md"))
                            .unwrap_or(false)
                    })
                    .collect()
            })
            .unwrap_or_default();
        notes.sort();
        notes.reverse();
        notes
    }

    pub(crate) fn create_note(&self) -> Option<std::path::PathBuf> {
        let dir = self.state.paths.notes_dir();
        if let Err(err) = std::fs::create_dir_all(&dir) {
            tracing::warn!("建笔记目录失败：{err}");
            return None;
        }
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
        let path = dir.join(format!("note-{stamp}.md"));
        let body = format!(
            "# 笔记 {}\n\n来源：{}\n\n",
            chrono::Local::now().format("%Y-%m-%d %H:%M"),
            self.current_uri()
        );
        match std::fs::write(&path, body) {
            Ok(()) => Some(path),
            Err(err) => {
                tracing::warn!("新建笔记失败：{err}");
                None
            }
        }
    }

    pub(crate) fn open_file(&self, path: &str) {
        sidebar::open_with_default_app(path);
    }

    pub(crate) fn refresh_sidebar(&self) {
        if let Some(sidebar) = self.sidebar.borrow().clone() {
            sidebar.refresh_all();
        }
    }

    fn toggle_sidebar(self: &Rc<Self>) {
        let Some(sidebar) = self.sidebar.borrow().clone() else {
            return;
        };
        let visible = !sidebar.is_visible();
        sidebar.set_visible(visible);
        if visible {
            sidebar.refresh_all();
        }
        self.sync_chrome();
    }

    fn open_panel(self: &Rc<Self>, panel: Panel) {
        if let Some(sidebar) = self.sidebar.borrow().clone() {
            sidebar.open_panel(panel);
        }
        self.sync_chrome();
    }

    // ---------------------------------------------------------------- 标签搜索

    fn show_tab_search(&self) {
        self.show_tab_search_with("");
    }

    fn show_tab_search_with(&self, query: &str) {
        self.search_entry.set_text(query);
        self.refill_search();
        let rect = self.rect_below(&self.tabbar, 40);
        self.search_popover.set_pointing_to(Some(&rect));
        self.search_popover.popup();
        let entry = self.search_entry.clone();
        glib::idle_add_local_once(move || {
            entry.grab_focus();
            entry.select_region(0, -1);
        });
    }

    fn refill_search(&self) {
        while let Some(row) = self.search_list.row_at_index(0) {
            self.search_list.remove(&row);
        }
        self.search_hits.borrow_mut().clear();

        let refs: Vec<TabRef> = {
            let tabs = self.tabs.borrow();
            tabs.iter()
                .enumerate()
                .map(|(index, tab)| TabRef {
                    index,
                    title: if tab.title.is_empty() {
                        tab.uri.clone()
                    } else {
                        tab.title.clone()
                    },
                    url: tab.uri.clone(),
                    recency: tab.recency.get(),
                })
                .collect()
        };

        for hit in tabsearch::rank(&self.search_entry.text(), &refs) {
            let Some(tab) = refs.iter().find(|t| t.index == hit.index) else {
                continue;
            };
            let row = two_line_row(&tab.title, &tab.url, "tab-search-url");
            self.search_list.append(&row);
            self.search_hits.borrow_mut().push(hit.index);
        }
        if let Some(first) = self.search_list.row_at_index(0) {
            self.search_list.select_row(Some(&first));
        }
    }

    fn activate_search_selection(&self) {
        let index = self
            .search_list
            .selected_row()
            .map(|row| row.index() as usize)
            .unwrap_or(0);
        self.activate_search_row(index);
    }

    fn activate_search_row(&self, row: usize) {
        let Some(&tab_index) = self.search_hits.borrow().get(row) else {
            return;
        };
        self.activate(tab_index);
        self.search_popover.popdown();
    }

    // ---------------------------------------------------------------- 页内查找

    fn show_find(self: &Rc<Self>) {
        self.find_revealer.set_reveal_child(true);
        let selection = self
            .tabs
            .borrow()
            .get(self.active.get())
            .map(|_| String::new())
            .unwrap_or_default();
        let _ = selection;
        self.find_entry.grab_focus();
        self.find_entry.select_region(0, -1);
        let text = self.find_text.borrow().clone();
        if !text.is_empty() {
            let tab = self.engine_tab();
            self.engine.borrow_mut().find(tab, &text, true);
        }
    }

    fn hide_find(&self) {
        self.find_revealer.set_reveal_child(false);
        self.find_label.set_text("");
        let tab = self.engine_tab();
        self.engine.borrow_mut().stop_find(tab);
        GtkWindowExt::set_focus(&self.window, None::<&gtk::Widget>);
    }

    fn find_next(&self, forward: bool) {
        let text = self.find_text.borrow().clone();
        if text.is_empty() {
            return;
        }
        let tab = self.engine_tab();
        self.engine.borrow_mut().find(tab, &text, forward);
    }

    // ---------------------------------------------------------------- 地址栏补全

    fn refill_suggest(&self, text: &str) {
        while let Some(row) = self.suggest_list.row_at_index(0) {
            self.suggest_list.remove(&row);
        }
        self.suggest_hits.borrow_mut().clear();

        let query = text.trim();
        if query.len() < 2 || self.suppress_suggest.get() {
            self.suggest_popover.popdown();
            return;
        }

        let mut candidates: Vec<Candidate> = Vec::new();
        {
            let tabs = self.tabs.borrow();
            for tab in tabs.iter() {
                if tab.uri.is_empty() || tab.uri == query {
                    continue;
                }
                candidates.push(Candidate::new(
                    Kind::Tab,
                    if tab.title.is_empty() {
                        tab.uri.clone()
                    } else {
                        tab.title.clone()
                    },
                    tab.uri.clone(),
                ));
            }
        }
        {
            let bookmarks = self.bookmarks.borrow();
            for bookmark in &bookmarks.items {
                candidates.push(Candidate::new(
                    Kind::Bookmark,
                    bookmark.display_title(),
                    bookmark.url.clone(),
                ));
            }
        }
        for row in self.history_search(query, 8) {
            candidates.push(Candidate::new(
                Kind::History,
                row.display_title(),
                row.url.clone(),
            ));
        }

        let mut suggestions = suggest::rank(query, &candidates, 8);

        // 用户敲的这串本身就是地址 → 放最前面，Enter 直接导航（否则会被"搜索"抢走）
        match omnibox::classify(query, &self.engines) {
            omnibox::Action::Navigate(url) | omnibox::Action::Local(url) => {
                suggestions.insert(
                    0,
                    Suggestion {
                        kind: Kind::Url,
                        title: url.clone(),
                        url,
                        score: i32::MAX,
                    },
                );
                suggestions.truncate(8);
            }
            _ => {}
        }

        // 末尾总给一条"搜索"出口（URL 里带空格时几乎一定是想搜索）
        let search_url = self.engines.default.url_for(query);
        suggestions.push(Suggestion {
            kind: Kind::Search,
            title: format!("搜索「{query}」"),
            url: search_url,
            score: i32::MIN,
        });

        for suggestion in &suggestions {
            let row = suggestion_row(suggestion);
            self.suggest_list.append(&row);
            self.suggest_hits.borrow_mut().push(suggestion.clone());
        }
        self.suggest_hits.borrow_mut().truncate(suggestions.len());
        if let Some(first) = self.suggest_list.row_at_index(0) {
            self.suggest_list.select_row(Some(&first));
        }
        self.suggest_popover.popup();
    }

    fn move_suggest(&self, delta: i32) {
        let count = self.suggest_hits.borrow().len() as i32;
        if count == 0 {
            return;
        }
        let current = self
            .suggest_list
            .selected_row()
            .map(|row| row.index())
            .unwrap_or(0);
        let next = (current + delta).rem_euclid(count);
        if let Some(row) = self.suggest_list.row_at_index(next) {
            self.suggest_list.select_row(Some(&row));
        }
    }

    fn run_suggestion(&self, index: usize) {
        let Some(suggestion) = self.suggest_hits.borrow().get(index).cloned() else {
            return;
        };
        tracing::debug!("run_suggestion({index}) → {:?}", suggestion);
        self.suggest_popover.popdown();
        self.navigate(&suggestion.url);
        GtkWindowExt::set_focus(&self.window, None::<&gtk::Widget>);
    }

    // ---------------------------------------------------------------- 事件

    fn spawn_event_pump(self: &Rc<Self>) {
        let rx = self.engine.borrow().events();
        let this = self.clone();
        glib::spawn_future_local(async move {
            while let Ok(event) = rx.recv().await {
                this.handle_event(event);
            }
        });
    }

    fn handle_event(&self, event: EngineEvent) {
        // 下载 / 权限 / 证书事件都先处理（不按"当前标签"过滤）
        match &event {
            EngineEvent::PermissionRequested {
                request_id,
                tab,
                origin,
                kind,
            } => {
                let this = self.this();
                this.on_permission_requested(*request_id, *tab, origin, *kind);
                return;
            }
            EngineEvent::TlsError { tab, uri, host } => {
                let this = self.this();
                this.on_tls_error(*tab, uri, host);
                return;
            }
            EngineEvent::FindResult { tab, matches } => {
                tracing::debug!("find result: tab={tab} matches={matches} active={}", self.active.get());
                if self.index_of_engine_tab(*tab) == Some(self.active.get()) {
                    tracing::debug!("find: 共 {matches} 处");
                    let text = match *matches {
                        u32::MAX => "超过 1000 处".to_string(),
                        0 => "无匹配".to_string(),
                        count => format!("共 {count} 处"),
                    };
                    self.find_label.set_text(&text);
                }
                return;
            }
            EngineEvent::ExternalNavigation { uri, .. } => {
                let _ =
                    gio::AppInfo::launch_default_for_uri(uri, None::<&gio::AppLaunchContext>);
                self.set_status(&format!("交给系统打开：{uri}"));
                return;
            }
            EngineEvent::DownloadNeedsDestination {
                url,
                suggested,
                default_dir,
            } => {
                let this = self.this();
                this.ask_download_destination(url, suggested, default_dir);
                return;
            }
            EngineEvent::AudioPlaying { tab, playing } => {
                let mut playing_set = self.playing_audio.borrow_mut();
                if *playing {
                    playing_set.insert(*tab);
                } else {
                    playing_set.remove(tab);
                }
                let any = !playing_set.is_empty();
                drop(playing_set);
                self.sync_idle_inhibit(any);
                return;
            }
            EngineEvent::DownloadCancelled { url } => {
                self.downloads.borrow_mut().remove(url);
                self.save_downloads();
                self.refresh_sidebar();
                self.set_status("已取消下载");
                return;
            }
            EngineEvent::DownloadStarted { url, path } => {
                self.downloads.borrow_mut().started(url, path);
                self.save_downloads();
                self.refresh_sidebar();
                return;
            }
            EngineEvent::DownloadProgress { url, fraction } => {
                self.downloads.borrow_mut().progress(url, *fraction);
                return;
            }
            EngineEvent::DownloadFinished {
                url,
                path,
                ok,
                message,
            } => {
                self.downloads
                    .borrow_mut()
                    .finished(url, path, *ok, message);
                self.save_downloads();
                self.refresh_sidebar();
                self.set_status(if *ok {
                    "下载完成"
                } else {
                    "下载失败（下载面板里有原因）"
                });
                return;
            }
            _ => {}
        }

        let Some(index) = self.index_of_engine_tab(event.tab()) else {
            return;
        };
        let is_active = index == self.active.get();

        match event {
            EngineEvent::LoadChanged { state, .. } => match state {
                LoadState::Started => {
                    self.tabs.borrow()[index].loading.set(true);
                    if is_active {
                        self.progress.set_fraction(0.0);
                    }
                }
                LoadState::Redirected => {
                    if is_active {
                        self.progress.set_fraction(0.3);
                    }
                }
                LoadState::Committed => {
                    if is_active {
                        self.progress.set_fraction(0.6);
                    }
                }
                LoadState::Finished => {
                    self.tabs.borrow()[index].loading.set(false);
                    self.record_visit(index);
                    let engine_tab = self.tabs.borrow()[index].engine_tab;
                    self.bump_thumb_rev(engine_tab);
                }
            },
            EngineEvent::TitleChanged { title, .. } => {
                let (display, uri) = {
                    let tabs = self.tabs.borrow();
                    let tab = &tabs[index];
                    (
                        if title.trim().is_empty() {
                            tab.uri.clone()
                        } else {
                            title
                        },
                        tab.uri.clone(),
                    )
                };
                {
                    let mut tabs = self.tabs.borrow_mut();
                    let tab = &mut tabs[index];
                    tab.title = display.clone();
                    tab.label.set_text(&display);
                    tab.chip
                        .set_tooltip_text(Some(&format!("{display}\n{uri}")));
                }
                self.state.schedule_save();
            }
            EngineEvent::UriChanged { uri, .. } => {
                self.tabs.borrow_mut()[index].uri = uri.clone();
                let engine_tab = self.tabs.borrow()[index].engine_tab;
                self.bump_thumb_rev(engine_tab);
                if is_active {
                    if !self.editing_entry.get() {
                        self.set_entry_text(&uri);
                    }
                    let title = self.tabs.borrow()[index].title.clone();
                    if !title.is_empty() {
                        self.window
                            .set_title(Some(&self.title_with_suffix(Some(&title))));
                    }
                    self.status.set_text(&self.status_with_uri(&uri));
                }
                self.state.schedule_save();
            }
            EngineEvent::Progress { fraction, .. } => {
                if is_active {
                    self.progress.set_fraction(fraction);
                }
            }
            EngineEvent::LoadFailed { uri, message, .. } => {
                self.tabs.borrow()[index].loading.set(false);
                if is_active {
                    self.set_status(&format!("加载失败 {uri}：{message}"));
                }
            }
            EngineEvent::Crashed { .. } => {
                self.tabs.borrow()[index].loading.set(false);
                if is_active {
                    self.set_status("页面进程崩溃了（Ctrl+R 重新加载）");
                }
            }
            EngineEvent::NewWindowRequested { uri, .. } => {
                let this = self.this();
                this.new_tab(Some(&uri));
            }
            EngineEvent::DownloadStarted { .. }
            | EngineEvent::DownloadProgress { .. }
            | EngineEvent::DownloadFinished { .. }
            | EngineEvent::PermissionRequested { .. }
            | EngineEvent::TlsError { .. }
            | EngineEvent::ExternalNavigation { .. }
            | EngineEvent::FindResult { .. }
            | EngineEvent::DownloadNeedsDestination { .. }
            | EngineEvent::AudioPlaying { .. }
            | EngineEvent::DownloadCancelled { .. } => {}
        }

        if is_active {
            self.sync_chrome();
        }
    }
}

// ---------------------------------------------------------------- 小部件工厂

/// `report.pdf` 已存在 → `report (1).pdf`（与引擎里的落盘规则保持一致）
fn unique_download_path(dir: &std::path::Path, suggested: &str) -> std::path::PathBuf {
    let name = std::path::Path::new(suggested)
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "download".to_string());
    let stem = std::path::Path::new(&name)
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_string())
        .unwrap_or_else(|| "download".to_string());
    let ext = std::path::Path::new(&name)
        .extension()
        .map(|ext| format!(".{}", ext.to_string_lossy()))
        .unwrap_or_default();
    let mut candidate = dir.join(&name);
    let mut n = 1;
    while candidate.exists() && n < 10_000 {
        candidate = dir.join(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    candidate
}

/// 分屏的一栏：占满、可放一页，带自己的内边距与焦点高亮 class
#[cfg(test)]
mod tests {
    use super::unique_download_path;

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mojia-web-ui-{}-{tag}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn unique_download_path_dedupes_and_strips_dirs() {
        let dir = temp_dir("dl");
        let first = unique_download_path(&dir, "a.txt");
        assert_eq!(first.file_name().unwrap(), "a.txt");
        std::fs::write(&first, b"x").unwrap();

        let second = unique_download_path(&dir, "a.txt");
        assert_eq!(second.file_name().unwrap(), "a (1).txt");
        std::fs::write(&second, b"x").unwrap();
        assert_eq!(
            unique_download_path(&dir, "a.txt").file_name().unwrap(),
            "a (2).txt"
        );

        // "另存为"里用户可能粘贴带路径的名字：只取文件名
        assert_eq!(
            unique_download_path(&dir, "../../etc/passwd")
                .file_name()
                .unwrap(),
            "passwd"
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}

/// 休眠标签的占位页：不占内存，点标签就会换成真正的页面
fn placeholder_page() -> gtk::Widget {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 8);
    page.add_css_class("placeholder-page");
    page.set_valign(gtk::Align::Center);
    page.set_halign(gtk::Align::Center);
    let title = gtk::Label::new(Some("这个标签已休眠"));
    title.add_css_class("placeholder-title");
    let hint = gtk::Label::new(Some("内存已释放；点标签或按 Ctrl+Tab 回来会重新加载"));
    hint.add_css_class("placeholder-hint");
    page.append(&title);
    page.append(&hint);
    page.upcast()
}

fn split_pane() -> gtk::Box {
    let area = gtk::Box::new(gtk::Orientation::Vertical, 0);
    area.add_css_class("split-pane");
    area.set_hexpand(true);
    area.set_vexpand(true);
    area
}

/// 缩略图缓存条数上限（320px 宽的纹理约 230KB/张）
const THUMB_CACHE_SIZE: usize = 16;

fn nav_button(icon: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.set_tooltip_text(Some(tooltip));
    button.add_css_class("flat");
    button
}

fn color_dot(color: GroupColor) -> gtk::Label {
    let dot = gtk::Label::new(None);
    dot.set_markup(&format!(
        "<span foreground=\"{}\" size=\"large\">●</span>",
        color.hex()
    ));
    dot
}

fn group_label(color: GroupColor, name: &str, collapsed: bool, count: usize) -> gtk::Box {
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    line.set_margin_start(4);
    line.set_margin_end(2);
    line.append(&color_dot(color));

    let title = gtk::Label::new(Some(name));
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    title.set_max_width_chars(12);
    line.append(&title);

    if collapsed {
        let badge = gtk::Label::new(Some(&format!("{count}")));
        badge.add_css_class("group-count");
        line.append(&badge);
        let arrow = gtk::Label::new(Some("▸"));
        arrow.add_css_class("group-arrow");
        line.append(&arrow);
    } else {
        let arrow = gtk::Label::new(Some("▾"));
        arrow.add_css_class("group-arrow");
        line.append(&arrow);
    }
    line
}

fn two_line_row(title: &str, subtitle: &str, subtitle_class: &str) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    let line = gtk::Box::new(gtk::Orientation::Vertical, 0);
    line.set_margin_top(4);
    line.set_margin_bottom(4);
    let title = gtk::Label::new(Some(title));
    title.set_xalign(0.0);
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    line.append(&title);
    if !subtitle.is_empty() && subtitle != title.text() {
        let subtitle = gtk::Label::new(Some(subtitle));
        subtitle.set_xalign(0.0);
        subtitle.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        subtitle.add_css_class(subtitle_class);
        line.append(&subtitle);
    }
    row.set_child(Some(&line));
    row
}

fn suggestion_row(suggestion: &Suggestion) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    line.set_margin_top(4);
    line.set_margin_bottom(4);

    let kind = gtk::Label::new(Some(suggestion.kind.label()));
    kind.add_css_class("suggest-kind");
    line.append(&kind);

    let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
    text.set_hexpand(true);
    let title = gtk::Label::new(Some(&suggestion.title));
    title.set_xalign(0.0);
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    text.append(&title);
    let url = gtk::Label::new(Some(&suggestion.url));
    url.set_xalign(0.0);
    url.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    url.add_css_class("suggest-url");
    text.append(&url);
    line.append(&text);

    row.set_child(Some(&line));
    row
}
