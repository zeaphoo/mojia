//! 窗口骨架：headerbar（单行：＋ / 标签条 / 菜单 / 窗口按钮）、标签条、GAction。
//!
//! **为什么不用 `GtkNotebook`**：gnome-terminal 的标签是**长在标题栏里的**，
//! 和「＋」、汉堡菜单、窗口按钮同一行。GTK4 里把 notebook 塞进 headerbar 会把
//! 终端内容也塞进去，所以这里用 `GtkStack` 装内容 + 自己拼一条标签条
//! （可横向滚动的 `GtkBox`，每个标签是一个 `GtkToggleButton`）。
//!
//! 计划里写的 `GtkNotebook` 方案在 T1 实际做时改成了这个形状：
//! 视觉与 gnome-terminal 一致，代价是重排/拖出要自己写（T3）。

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use mojia_terminal_core::{
    cli::RunOptions,
    keymap::{self, KeyPress},
};
use vte4::prelude::*;

use crate::{menu, prefs, search::SearchBar, state::SharedState, term};

const DEFAULT_TAB_TITLE: &str = "终端";
const DEFAULT_WINDOW_TITLE: &str = "mojia-terminal";
const ZOOM_MIN: f64 = 0.3;
const ZOOM_MAX: f64 = 5.0;
const ZOOM_STEP: f64 = 0.1;

thread_local! {
    /// 活着的窗口。
    ///
    /// 为什么需要：`TermWindow` 是 Rc，所有信号/动作回调都只持有 `Weak`。
    /// 如果调用方（`open_window`）返回时把 Rc 丢掉，所有回调的 `upgrade()` 都会失败，
    /// 表现就是"界面上有窗口，但任何按键/动作都没反应"。所以窗口自己持有一份强引用，
    /// 在 GTK 销毁窗口时移除。
    static LIVE_WINDOWS: RefCell<Vec<Rc<TermWindow>>> = const { RefCell::new(Vec::new()) };
}

/// 标签当前「属于」哪个窗口。
///
/// 用一层 `RefCell<Weak<_>>` 而不是在信号里直接捕获 Weak：拖出标签时这个窗口会变，
/// 换 owner 比重连所有信号简单得多（也是 T3b 的关键设计）。
type Owner = Rc<RefCell<std::rc::Weak<TermWindow>>>;

struct Tab {
    id: String,
    term: vte4::Terminal,
    page: gtk::Box,
    owner: Owner,
    search: SearchBar,
    toggle: gtk::ToggleButton,
    label: gtk::Label,
    /// 空 = 还没收到 OSC 0/2，用默认标题
    title: RefCell<String>,
    /// OSC 7 报的当前目录，新标签/新窗口继承它
    cwd: RefCell<Option<String>>,
}

pub struct TermWindow {
    pub window: gtk::ApplicationWindow,
    app: gtk::Application,
    state: SharedState,
    stack: gtk::Stack,
    strip: gtk::Box,
    tabs: RefCell<Vec<Rc<Tab>>>,
    zoom: Cell<f64>,
    next_id: Cell<u32>,
}

impl TermWindow {
    pub fn new(app: &gtk::Application, state: SharedState) -> Rc<Self> {
        let window = gtk::ApplicationWindow::builder()
            .application(app)
            .title(DEFAULT_WINDOW_TITLE)
            .build();
        window.add_css_class("mojia-terminal-window");

        let stack = gtk::Stack::new();
        stack.set_transition_type(gtk::StackTransitionType::None);
        window.set_child(Some(&stack));

        let this = Rc::new(Self {
            window,
            app: app.clone(),
            state,
            stack,
            strip: gtk::Box::new(gtk::Orientation::Horizontal, 2),
            tabs: RefCell::new(Vec::new()),
            zoom: Cell::new(1.0),
            next_id: Cell::new(0),
        });

        this.build_chrome();
        this.install_actions();
        this.install_keys();

        // 配置变了（首选项保存）→ 重算外观
        let weak = Rc::downgrade(&this);
        this.state.subscribe(move || {
            if let Some(this) = weak.upgrade() {
                this.refresh_appearance();
            }
        });
        this.apply_theme_class();

        LIVE_WINDOWS.with(|live| live.borrow_mut().push(this.clone()));
        let weak = Rc::downgrade(&this);
        this.window.connect_destroy(move |_| {
            if let Some(this) = weak.upgrade() {
                LIVE_WINDOWS.with(|live| {
                    live.borrow_mut().retain(|w| !Rc::ptr_eq(w, &this));
                });
            }
        });

        this
    }

    // ---------------------------------------------------------------- 外观

    fn build_chrome(self: &Rc<Self>) {
        let header = gtk::HeaderBar::new();
        header.set_show_title_buttons(true);

        // 左边：新建标签（gnome-terminal 的位置）
        let new_tab = gtk::Button::from_icon_name("list-add-symbolic");
        new_tab.set_tooltip_text(Some("新建标签页"));
        new_tab.set_action_name(Some("win.new-tab"));
        new_tab.add_css_class("flat");
        header.pack_start(&new_tab);

        // 中间：标签条。放 ScrolledWindow 里，标签多了可以横向滚。
        self.strip.add_css_class("tab-strip");
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_width(true)
            .hexpand(true)
            .build();
        scroller.add_css_class("tab-scroller");
        scroller.set_child(Some(&self.strip));
        header.set_title_widget(Some(&scroller));

        // 右边：汉堡菜单（窗口按钮由 headerbar 自己放）
        let menu_button = gtk::MenuButton::new();
        menu_button.set_icon_name("open-menu-symbolic");
        menu_button.set_tooltip_text(Some("主菜单"));
        menu_button.set_menu_model(Some(&build_menu()));
        menu_button.add_css_class("flat");
        header.pack_end(&menu_button);

        self.window.set_titlebar(Some(&header));

        // 窗口尺寸：VTE 在 GTK4 下没有「按字符数」的几何提示，得自己算
        // （详见 docs/19-terminal-plan.md §7.3 第 4 条）
        let (_, header_h, _, _) = header.measure(gtk::Orientation::Vertical, -1);
        let profile = self.state.profile();
        let char_w = 10; // 首标签创建后会用真实字符宽度重设，这里先给个合理的初值
        let char_h = 20;
        self.window.set_default_size(
            profile.columns as i32 * char_w,
            profile.rows as i32 * char_h + header_h,
        );
    }

    /// 用真实字符尺寸把窗口调到 `columns × rows`
    fn retune_default_size(&self, term: &vte4::Terminal) {
        let header_h = self
            .window
            .titlebar()
            .map(|bar| bar.measure(gtk::Orientation::Vertical, -1).1)
            .unwrap_or(0);
        let profile = self.state.profile();
        let char_w = term.char_width().max(1) as i32;
        let char_h = term.char_height().max(1) as i32;
        self.window.set_default_size(
            profile.columns as i32 * char_w,
            profile.rows as i32 * char_h + header_h,
        );
    }

    // ---------------------------------------------------------------- 标签

    /// 新建一个标签并（默认）切过去
    pub fn open_tab(self: &Rc<Self>, opts: &RunOptions, switch_to: bool) {
        let id = format!("tab-{}", self.next_id.get());
        self.next_id.set(self.next_id.get() + 1);

        let profile = self.state.profile();
        let term = vte4::Terminal::new();
        term.add_css_class("mojia-terminal");
        term::apply_profile(&term, &profile);

        let scrolled = term::scroll_container(&term);
        scrolled.add_css_class("terminal-page");
        term::apply_opacity(&term, &profile);

        // 页面 = 查找条（可收起的 Revealer）+ 终端
        let search = SearchBar::new(&term);
        let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
        page.append(&search.revealer);
        page.append(&scrolled);

        // 右键菜单 / Ctrl+点击链接 / 悬停手型
        menu::attach(&term);
        self.stack.add_named(&page, Some(&id));

        // 标签控件：标题 + 关闭按钮，塞进 ToggleButton
        let label = gtk::Label::new(Some(DEFAULT_TAB_TITLE));
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        label.set_max_width_chars(24);
        label.add_css_class("tab-title");

        let close = gtk::Button::from_icon_name("window-close-symbolic");
        close.add_css_class("flat");
        close.add_css_class("tab-close");
        close.set_tooltip_text(Some("关闭标签页"));

        let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        content.append(&label);
        content.append(&close);

        let toggle = gtk::ToggleButton::new();
        toggle.add_css_class("tab");
        toggle.set_child(Some(&content));
        toggle.set_tooltip_text(Some("切换到该标签页"));
        self.strip.append(&toggle);

        tracing::debug!(tab = %id, "打开标签");

        let owner: Owner = Rc::new(RefCell::new(Rc::downgrade(self)));

        let tab = Rc::new(Tab {
            id: id.clone(),
            term: term.clone(),
            page: page.clone(),
            owner: owner.clone(),
            search,
            toggle: toggle.clone(),
            label,
            title: RefCell::new(String::new()),
            cwd: RefCell::new(None),
        });
        self.tabs.borrow_mut().push(tab.clone());

        self.connect_tab_signals(&tab);
        if self.tabs.borrow().len() == 1 {
            self.retune_default_size(&term);
        }

        // 标签按钮：点一下切过去；中键关闭（gnome-terminal 的老习惯）
        {
            let owner = owner.clone();
            let tab_id = id.clone();
            toggle.connect_toggled(move |button| {
                let Some(this) = owner.borrow().upgrade() else {
                    return;
                };
                if button.is_active() {
                    this.show_tab(&tab_id);
                } else if this.visible_tab_id().as_deref() == Some(tab_id.as_str()) {
                    // 别让用户把当前标签「点空」：立刻恢复
                    button.set_active(true);
                }
            });
        }
        {
            let owner = owner.clone();
            let tab_id = id.clone();
            let gesture = gtk::GestureClick::builder().button(2).build();
            gesture.set_propagation_phase(gtk::PropagationPhase::Capture);
            gesture.connect_pressed(move |gesture, _, _, _| {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                if let Some(this) = owner.borrow().upgrade() {
                    this.close_tab(&tab_id);
                }
            });
            toggle.add_controller(gesture);
        }

        // 标签右键菜单：分离到新窗口 / 关闭
        //
        // 这里原本用的是 GestureDrag（拖出标签条 → 新窗口），但实测在 GTK 4.14 上
        // 挂在 ToggleButton 上的 GtkGestureDrag 根本收不到 drag-begin（中键/右键手势都正常），
        // 所以 T3b 先用右键菜单这条**确定性**路径；拖拽留给以后用 GtkDragSource 重做。
        {
            let owner = owner.clone();
            let tab_id = id.clone();
            let toggle_for_menu = toggle.clone();
            let right_click = gtk::GestureClick::builder().button(3).build();
            right_click.set_propagation_phase(gtk::PropagationPhase::Capture);
            right_click.connect_pressed(move |gesture, _n, x, y| {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                if let Some(this) = owner.borrow().upgrade() {
                    // 右键先把该标签切到前台，菜单动作就是针对它
                    this.show_tab(&tab_id);
                }
                // 在当前 press 事件处理完之前 popup 会被立刻关掉，挪到 idle
                let widget = toggle_for_menu.clone().upcast::<gtk::Widget>();
                glib::idle_add_local_once(move || menu::show_tab_menu(&widget, x, y));
            });
            toggle.add_controller(right_click);
        }

        // 关闭按钮
        {
            let owner = owner.clone();
            let tab_id = id.clone();
            close.connect_clicked(move |_| {
                if let Some(this) = owner.borrow().upgrade() {
                    this.close_tab(&tab_id);
                }
            });
        }

        // 启动进程：新标签默认跑 shell（和 gnome-terminal 一致，
        // `-e` 只作用于第一个标签）
        let spawn_opts = RunOptions::default();
        let opts = if self.tabs.borrow().len() == 1 {
            opts
        } else {
            &spawn_opts
        };
        {
            let owner = owner.clone();
            let tab_id = id.clone();
            term::spawn_like_terminal(&term, &profile, opts, move |err| {
                tracing::error!(%err, "启动失败，关闭标签");
                if let Some(this) = owner.borrow().upgrade() {
                    this.close_tab(&tab_id);
                }
            });
        }

        // 拖文件进来 → 把路径（转义后）粘贴到光标处
        {
            let term = term.clone();
            let target = gtk::DropTarget::new(
                gtk::gdk::FileList::static_type(),
                gtk::gdk::DragAction::COPY,
            );
            target.connect_drop(move |_, value, _x, _y| {
                let Ok(list) = value.get::<gtk::gdk::FileList>() else {
                    return false;
                };
                let paths: Vec<String> = list
                    .files()
                    .iter()
                    .filter_map(|file| file.path())
                    .map(|path| path.to_string_lossy().into_owned())
                    .collect();
                if paths.is_empty() {
                    return false;
                }
                let text =
                    mojia_terminal_core::quote::quote_paths(paths.iter().map(String::as_str));
                tracing::info!(%text, "拖入文件：粘贴路径");
                term.feed_child(text.as_bytes());
                true
            });
            scrolled.add_controller(target);
        }

        if switch_to {
            self.show_tab(&id);
        }
    }

    fn connect_tab_signals(self: &Rc<Self>, tab: &Rc<Tab>) {
        // 终端标题（OSC 0/2）→ 标签文字 + 窗口标题
        {
            let weak = Rc::downgrade(self);
            let tab_cb = tab.clone();
            tab_cb
                .term
                .clone()
                .connect_window_title_changed(move |term| {
                    let Some(this) = weak.upgrade() else { return };
                    let title = term
                        .window_title()
                        .map(|s| s.to_string())
                        .unwrap_or_default();
                    *tab_cb.title.borrow_mut() = title.clone();
                    let text = if title.is_empty() {
                        DEFAULT_TAB_TITLE
                    } else {
                        &title
                    };
                    tab_cb.label.set_label(text);
                    tab_cb.toggle.set_tooltip_text(Some(text));
                    if this.visible_tab_id().as_deref() == Some(tab_cb.id.as_str()) {
                        this.sync_window_title();
                    }
                });
        }

        // OSC 7 → 记住当前目录，新标签/新窗口继承
        {
            let tab_cb = tab.clone();
            tab_cb
                .term
                .clone()
                .connect_current_directory_uri_changed(move |term| {
                    *tab_cb.cwd.borrow_mut() = term.current_directory_uri().map(|s| s.to_string());
                });
        }

        // 前台进程退出 → 关这个标签（最后一个标签关掉，窗口就没了）
        {
            let owner = tab.owner.clone();
            let tab_id = tab.id.clone();
            tab.term.clone().connect_child_exited(move |_, status| {
                let code = mojia_terminal_core::spawn::decode_wait_status(status);
                tracing::info!(tab = %tab_id, %code, "前台进程已退出");
                if let Some(this) = owner.borrow().upgrade() {
                    this.close_tab(&tab_id);
                }
            });
        }
    }

    fn visible_tab_id(&self) -> Option<String> {
        self.stack.visible_child_name().map(|s| s.to_string())
    }

    fn show_tab(&self, id: &str) {
        // 切走的标签把查找条收起来（正则高亮留在隐藏页上没意义）
        let tabs: Vec<Rc<Tab>> = self.tabs.borrow().iter().cloned().collect();
        for tab in &tabs {
            if tab.id != id && tab.search.revealer.reveals_child() {
                tab.search.close();
            }
        }
        if self.visible_tab_id().as_deref() != Some(id) {
            self.stack.set_visible_child_name(id);
        }
        // 同步所有按钮状态（要先把 Vec 复制出来，避免在 GTK 回调里重复 borrow）
        let tabs: Vec<Rc<Tab>> = self.tabs.borrow().iter().cloned().collect();
        for tab in tabs {
            let active = tab.id == id;
            if tab.toggle.is_active() != active {
                tab.toggle.set_active(active);
            }
            tab.toggle.set_can_focus(active);
        }
        self.sync_window_title();
        if let Some(tab) = self.tabs.borrow().iter().find(|t| t.id == id) {
            tab.term.grab_focus();
        }
    }

    fn sync_window_title(&self) {
        let title = self
            .tabs
            .borrow()
            .iter()
            .find(|t| Some(t.id.as_str()) == self.visible_tab_id().as_deref())
            .map(|t| t.title.borrow().clone())
            .unwrap_or_default();
        self.window.set_title(Some(if title.is_empty() {
            DEFAULT_WINDOW_TITLE
        } else {
            &title
        }));
    }

    pub fn close_tab(&self, id: &str) {
        let index = {
            let tabs = self.tabs.borrow();
            let Some(index) = tabs.iter().position(|t| t.id == id) else {
                return;
            };
            index
        };

        tracing::debug!(tab = %id, "关闭标签");
        let tab = self.tabs.borrow_mut().remove(index);
        if let Some(page) = self.stack.child_by_name(&tab.id) {
            self.stack.remove(&page);
        }
        self.strip.remove(&tab.toggle);

        let remaining = self.tabs.borrow().len();
        if remaining == 0 {
            // 最后一个标签：关窗口，应用随之退出
            self.window.close();
            return;
        }

        // 关掉的是当前标签才需要换一个（优先右边，再退到左边）
        if self.visible_tab_id().is_none_or(|visible| visible == id) {
            let next = {
                let tabs = self.tabs.borrow();
                tabs.get(index.min(remaining - 1)).map(|t| t.id.clone())
            };
            if let Some(next) = next {
                self.show_tab(&next);
            }
        }
        self.sync_window_title();
    }

    /// 把标签从本窗口摘下来（**不杀进程**），交给新窗口收养
    fn detach_tab(&self, id: &str) -> Option<Rc<Tab>> {
        let index = {
            let tabs = self.tabs.borrow();
            tabs.iter().position(|t| t.id == id)?
        };

        tracing::debug!(tab = %id, "拖出标签");
        let tab = self.tabs.borrow_mut().remove(index);
        self.stack.remove(&tab.page);
        self.strip.remove(&tab.toggle);

        let remaining = self.tabs.borrow().len();
        if remaining == 0 {
            // 唯一一个标签被拖走：本窗口没内容了，关掉（进程在新窗口里继续跑）
            self.window.close();
            return Some(tab);
        }
        if self.visible_tab_id().is_none_or(|visible| visible == id) {
            let next = {
                let tabs = self.tabs.borrow();
                tabs.get(index.min(remaining - 1)).map(|t| t.id.clone())
            };
            if let Some(next) = next {
                self.show_tab(&next);
            }
        }
        Some(tab)
    }

    /// 收养一个从别的窗口拖来的标签：换 owner、把控件挂到本窗口
    fn adopt_tab(self: &Rc<Self>, tab: Rc<Tab>) {
        *tab.owner.borrow_mut() = Rc::downgrade(self);
        self.stack.add_named(&tab.page, Some(&tab.id));
        self.strip.append(&tab.toggle);
        self.tabs.borrow_mut().push(tab.clone());
        self.retune_default_size(&tab.term);
        self.show_tab(&tab.id);
    }

    /// 拖出标签 → 新建一个窗口装着它
    fn detach_to_new_window(self: &Rc<Self>, id: &str) {
        let Some(tab) = self.detach_tab(id) else {
            return;
        };
        let new_window = TermWindow::new(&self.app, self.state.clone());
        new_window.adopt_tab(tab);
        new_window.window.present();
    }

    fn cycle_tab(&self, delta: isize) {
        let ids: Vec<String> = self.tabs.borrow().iter().map(|t| t.id.clone()).collect();
        if ids.len() < 2 {
            return;
        }
        let current = self
            .visible_tab_id()
            .and_then(|visible| ids.iter().position(|id| *id == visible))
            .unwrap_or(0) as isize;
        let count = ids.len() as isize;
        let next = ((current + delta) % count + count) % count;
        self.show_tab(&ids[next as usize]);
    }

    fn new_tab_from_active(self: &Rc<Self>) {
        // 继承当前标签的目录（OSC 7），gnome-terminal 也是这个行为
        let working_directory = self
            .tabs
            .borrow()
            .iter()
            .find(|t| Some(t.id.as_str()) == self.visible_tab_id().as_deref())
            .and_then(|t| t.cwd.borrow().clone())
            .and_then(|uri| glib::filename_from_uri(&uri).ok().map(|(path, _)| path))
            .map(|path| path.to_string_lossy().to_string());

        let opts = RunOptions {
            working_directory,
            ..Default::default()
        };
        self.open_tab(&opts, true);
    }

    fn active_tab(&self) -> Option<Rc<Tab>> {
        let visible = self.visible_tab_id()?;
        self.tabs.borrow().iter().find(|t| t.id == visible).cloned()
    }

    fn active_term(&self) -> Option<vte4::Terminal> {
        let visible = self.visible_tab_id()?;
        self.tabs
            .borrow()
            .iter()
            .find(|t| t.id == visible)
            .map(|t| t.term.clone())
    }

    fn set_zoom(&self, zoom: f64) {
        let zoom = zoom.clamp(ZOOM_MIN, ZOOM_MAX);
        self.zoom.set(zoom);
        tracing::debug!(zoom, "缩放已应用");
        let tabs: Vec<Rc<Tab>> = self.tabs.borrow().iter().cloned().collect();
        for tab in tabs {
            tab.term.set_font_scale(zoom);
        }
    }

    /// 深色/浅色窗口底色（浅色时窗口边框才不会还是一坨黑）
    fn apply_theme_class(&self) {
        if self.state.is_dark() {
            self.window.remove_css_class("light");
        } else {
            self.window.add_css_class("light");
        }
    }

    /// 配置变了：把所有标签按新 profile 重画
    pub fn refresh_appearance(&self) {
        self.apply_theme_class();
        let profile = self.state.profile();
        let tabs: Vec<Rc<Tab>> = self.tabs.borrow().iter().cloned().collect();
        for tab in tabs {
            term::apply_profile(&tab.term, &profile);
            term::apply_opacity(&tab.term, &profile);
        }
    }

    // ---------------------------------------------------------------- 动作

    fn install_actions(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);

        let action = gio::SimpleAction::new("new-tab", None);
        {
            let weak = weak.clone();
            action.connect_activate(move |_, _| {
                if let Some(this) = weak.upgrade() {
                    this.new_tab_from_active();
                }
            });
        }
        self.window.add_action(&action);

        let action = gio::SimpleAction::new("close-tab", None);
        {
            let weak = weak.clone();
            action.connect_activate(move |_, _| {
                if let Some(this) = weak.upgrade() {
                    if let Some(id) = this.visible_tab_id() {
                        this.close_tab(&id);
                    }
                }
            });
        }
        self.window.add_action(&action);

        let action = gio::SimpleAction::new("close-window", None);
        {
            let weak = weak.clone();
            action.connect_activate(move |_, _| {
                if let Some(this) = weak.upgrade() {
                    this.window.close();
                }
            });
        }
        self.window.add_action(&action);

        for (name, delta) in [("next-tab", 1isize), ("prev-tab", -1)] {
            let action = gio::SimpleAction::new(name, None);
            let weak = weak.clone();
            action.connect_activate(move |_, _| {
                if let Some(this) = weak.upgrade() {
                    this.cycle_tab(delta);
                }
            });
            self.window.add_action(&action);
        }

        let action = gio::SimpleAction::new("copy", None);
        {
            let weak = weak.clone();
            action.connect_activate(move |_, _| {
                if let Some(term) = weak.upgrade().and_then(|this| this.active_term()) {
                    term.copy_clipboard_format(vte4::Format::Text);
                }
            });
        }
        self.window.add_action(&action);

        let action = gio::SimpleAction::new("paste", None);
        {
            let weak = weak.clone();
            action.connect_activate(move |_, _| {
                if let Some(term) = weak.upgrade().and_then(|this| this.active_term()) {
                    term.paste_clipboard();
                }
            });
        }
        self.window.add_action(&action);

        for (name, factor) in [
            ("zoom-in", 1.0 + ZOOM_STEP),
            ("zoom-out", 1.0 / (1.0 + ZOOM_STEP)),
        ] {
            let action = gio::SimpleAction::new(name, None);
            let weak = weak.clone();
            action.connect_activate(move |_, _| {
                if let Some(this) = weak.upgrade() {
                    this.set_zoom(this.zoom.get() * factor);
                }
            });
            self.window.add_action(&action);
        }

        let action = gio::SimpleAction::new("zoom-reset", None);
        {
            let weak = weak.clone();
            action.connect_activate(move |_, _| {
                if let Some(this) = weak.upgrade() {
                    this.set_zoom(1.0);
                }
            });
        }
        self.window.add_action(&action);

        let action = gio::SimpleAction::new("find", None);
        {
            let weak = weak.clone();
            action.connect_activate(move |_, _| {
                if let Some(this) = weak.upgrade() {
                    if let Some(tab) = this.active_tab() {
                        tab.search.toggle();
                    }
                }
            });
        }
        self.window.add_action(&action);

        let action = gio::SimpleAction::new("detach-tab", None);
        {
            let weak = weak.clone();
            action.connect_activate(move |_, _| {
                if let Some(this) = weak.upgrade() {
                    if let Some(id) = this.visible_tab_id() {
                        this.detach_to_new_window(&id);
                    }
                }
            });
        }
        self.window.add_action(&action);

        let action = gio::SimpleAction::new("select-all", None);
        {
            let weak = weak.clone();
            action.connect_activate(move |_, _| {
                if let Some(term) = weak.upgrade().and_then(|this| this.active_term()) {
                    term.select_all();
                }
            });
        }
        self.window.add_action(&action);

        let action = gio::SimpleAction::new("clear", None);
        {
            let weak = weak.clone();
            action.connect_activate(move |_, _| {
                if let Some(term) = weak.upgrade().and_then(|this| this.active_term()) {
                    // 清屏并把终端状态重置回初始（和 gnome-terminal 的「重置并清空」一致）
                    term.reset(true, true);
                }
            });
        }
        self.window.add_action(&action);

        let action = gio::SimpleAction::new("open-link", Some(glib::VariantTy::STRING));
        action.connect_activate(|_, param| {
            if let Some(uri) = param.and_then(|value| value.get::<String>()) {
                menu::open_uri(&uri);
            }
        });
        self.window.add_action(&action);

        let action = gio::SimpleAction::new("preferences", None);
        {
            let weak = weak.clone();
            action.connect_activate(move |_, _| {
                if let Some(this) = weak.upgrade() {
                    prefs::open(
                        &this.app,
                        this.window.upcast_ref::<gtk::Window>(),
                        this.state.clone(),
                    );
                }
            });
        }
        self.window.add_action(&action);

        let action = gio::SimpleAction::new("fullscreen", None);
        {
            let window = self.window.clone();
            action.connect_activate(move |_, _| {
                if window.is_fullscreen() {
                    window.unfullscreen();
                } else {
                    window.fullscreen();
                }
            });
        }
        self.window.add_action(&action);

        // 应用级：新窗口 / 退出
        let action = gio::SimpleAction::new("new-window", None);
        let app = self.app.clone();
        let state = self.state.clone();
        action.connect_activate(move |_, _| {
            let new_window = TermWindow::new(&app, state.clone());
            let opts = RunOptions::default();
            new_window.open_tab(&opts, true);
            new_window.window.present();
        });
        self.app.add_action(&action);

        let action = gio::SimpleAction::new("quit", None);
        let app = self.app.clone();
        action.connect_activate(move |_, _| app.quit());
        self.app.add_action(&action);
    }

    // ---------------------------------------------------------------- 键位

    fn install_keys(self: &Rc<Self>) {
        // 用 EventControllerKey + core 的 Keymap（而不是 GtkShortcutController）：
        // 实测本机 GTK 4.14 上挂在窗口的 ShortcutController 完全不触发，
        // 而窗口级 Capture 阶段的 EventControllerKey 能正常收到按键。
        // 捕获阶段 + 返回 Stop，保证 Ctrl+Shift+C 不会被 VTE 当成 Ctrl+C（SIGINT）。
        let controller = gtk::EventControllerKey::new();
        controller.set_propagation_phase(gtk::PropagationPhase::Capture);

        let weak = Rc::downgrade(self);
        controller.connect_key_pressed(move |_, keyval, _keycode, state| {
            let Some(this) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let keymap = this.state.keymap.borrow();
            let press = KeyPress {
                key: keymap::normalize_key(&keyval.name().unwrap_or_default()),
                ctrl: state.contains(gtk::gdk::ModifierType::CONTROL_MASK),
                shift: state.contains(gtk::gdk::ModifierType::SHIFT_MASK),
                alt: state.contains(gtk::gdk::ModifierType::ALT_MASK),
                super_key: state.contains(gtk::gdk::ModifierType::SUPER_MASK),
            };
            let Some(action) = keymap.action_for(&press) else {
                return glib::Propagation::Proceed;
            };
            let Some(name) = action.action_name() else {
                // 还没实现的动作：吃掉按键，别让它漏到 shell 里
                tracing::debug!(?action, "动作还没实现（T3）");
                return glib::Propagation::Stop;
            };
            let _ = gtk::prelude::WidgetExt::activate_action(&this.window, name, None);
            glib::Propagation::Stop
        });

        self.window.add_controller(controller);
    }
}

fn build_menu() -> gio::Menu {
    let menu = gio::Menu::new();

    let tabs = gio::Menu::new();
    tabs.append(Some("新建标签页"), Some("win.new-tab"));
    tabs.append(Some("新建窗口"), Some("app.new-window"));
    tabs.append(Some("关闭标签页"), Some("win.close-tab"));
    menu.append_section(None, &tabs);

    let edit = gio::Menu::new();
    edit.append(Some("复制"), Some("win.copy"));
    edit.append(Some("粘贴"), Some("win.paste"));
    edit.append(Some("查找…"), Some("win.find"));
    menu.append_section(None, &edit);

    let view = gio::Menu::new();
    view.append(Some("放大"), Some("win.zoom-in"));
    view.append(Some("缩小"), Some("win.zoom-out"));
    view.append(Some("实际大小"), Some("win.zoom-reset"));
    view.append(Some("全屏"), Some("win.fullscreen"));
    view.append(Some("首选项"), Some("win.preferences"));
    menu.append_section(None, &view);

    let quit = gio::Menu::new();
    quit.append(Some("退出"), Some("app.quit"));
    menu.append_section(None, &quit);

    menu
}
