//! 主窗口：headerbar（导航 + 面包屑/地址栏 + 视图/排序/隐藏项）、侧栏、标签页、状态栏。
//!
//! 分工：
//!
//! - [`crate::tab`] 管**每个标签页**的模型与枚举（自己的 `Cancellable`/generation）；
//! - 这里管**当前是哪个 tab**、外围控件、键盘、地址栏与 typeahead；
//! - 文件系统语义仍然全在 `mojia_files_core`（本 crate 的 Cargo.toml 里没有 `gio`）。
//!
//! 强引用纪律：窗口控件里存 `Rc<Window>`（`set_data`），`Window` 里只放 `WeakRef`；
//! 标签页不持有窗口，靠构造时传入的 `on_change` 回调通知刷新。

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use glib::prelude::*;
use gtk::prelude::*;
use mojia_files_core::format::items_text;
use mojia_files_core::integration;
use mojia_files_core::location::{complete, resolve_argument, Completion, Location};
use mojia_files_core::ops;

use crate::clipboard::{self, CutMarker};
use crate::dialogs::{self, Dialogs};
use crate::menus::{ContextAction, ContextMenu, SortMenu};
use crate::queue::{Job, Queue, QueueEvent};
use crate::sidebar::Sidebar;
use crate::tab::{Tab, ViewMode};
use crate::views::{DEFAULT_ZOOM, ICON_ZOOMS};

/// typeahead 的累积窗口。
const TYPEAHEAD_WINDOW_MS: u128 = 1200;

/// 主窗口。
pub struct Window {
    window: glib::WeakRef<gtk::ApplicationWindow>,
    notebook: gtk::Notebook,
    tabs: RefCell<Vec<Rc<Tab>>>,
    pathbar: gtk::Box,
    title_stack: gtk::Stack,
    entry: gtk::Entry,
    search_entry: gtk::SearchEntry,
    search_button: gtk::ToggleButton,
    search_timeout: RefCell<Option<glib::SourceId>>,
    completion: gtk::Popover,
    completion_list: gtk::ListBox,
    completions: RefCell<Vec<Completion>>,
    status: gtk::Label,
    back_button: gtk::Button,
    forward_button: gtk::Button,
    up_button: gtk::Button,
    hidden_button: gtk::ToggleButton,
    list_toggle: gtk::ToggleButton,
    grid_toggle: gtk::ToggleButton,
    sort_menu: SortMenu,
    context_menu: ContextMenu,
    sidebar: Sidebar,
    undo: RefCell<ops::undo::UndoJournal>,
    queue: Rc<Queue>,
    cut_marker: CutMarker,
    dialogs: Dialogs,
    volume_watch: RefCell<Option<mojia_files_core::volume::VolumeWatch>>,
    typeahead: RefCell<(String, Option<Instant>)>,
}

impl Window {
    /// 建窗口并打开 `initial`。
    pub fn new(app: &gtk::Application, initial: Location) -> Rc<Self> {
        let notebook = gtk::Notebook::new();
        notebook.set_scrollable(true);
        notebook.set_show_border(false);
        notebook.set_vexpand(true);
        notebook.add_css_class("folder-notebook");

        let pathbar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        pathbar.add_css_class("path-bar");

        let entry = gtk::Entry::new();
        entry.set_placeholder_text(Some("输入路径（支持 ~ 与 Tab 补全）"));
        entry.add_css_class("path-entry");
        entry.set_width_chars(40);

        let completion_list = gtk::ListBox::new();
        completion_list.set_selection_mode(gtk::SelectionMode::Single);
        completion_list.add_css_class("completion-list");
        let completion_scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .min_content_width(460)
            .max_content_height(300)
            .propagate_natural_height(true)
            .child(&completion_list)
            .build();
        let completion = gtk::Popover::new();
        completion.set_autohide(false);
        completion.set_has_arrow(false);
        completion.set_position(gtk::PositionType::Bottom);
        completion.set_offset(0, 4);
        completion.add_css_class("completion-popover");
        completion.set_size_request(480, -1);
        completion.set_child(Some(&completion_scroller));

        let search_entry = gtk::SearchEntry::new();
        search_entry.set_placeholder_text(Some("在当前文件夹里递归搜索…"));
        search_entry.set_width_chars(36);

        let title_stack = gtk::Stack::new();
        title_stack.add_named(&pathbar, Some("crumbs"));
        title_stack.add_named(&entry, Some("entry"));
        title_stack.add_named(&search_entry, Some("search"));
        title_stack.set_visible_child_name("crumbs");
        title_stack.set_hexpand(true);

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
        let search_button = gtk::ToggleButton::builder()
            .icon_name("system-search-symbolic")
            .tooltip_text("搜索 (Ctrl+F)")
            .build();

        let list_toggle = gtk::ToggleButton::builder()
            .icon_name("view-list-symbolic")
            .tooltip_text("详情列表 (Ctrl+1)")
            .build();
        let grid_toggle = gtk::ToggleButton::builder()
            .icon_name("view-grid-symbolic")
            .tooltip_text("图标网格 (Ctrl+2)")
            .build();
        grid_toggle.set_group(Some(&list_toggle));
        let view_switcher = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        view_switcher.add_css_class("linked");
        view_switcher.append(&list_toggle);
        view_switcher.append(&grid_toggle);
        list_toggle.set_active(true);

        let sort_menu = SortMenu::new();
        let context_menu = ContextMenu::new();
        let queue = Queue::new();

        let header = gtk::HeaderBar::new();
        header.pack_start(&back_button);
        header.pack_start(&forward_button);
        header.pack_start(&up_button);
        header.set_title_widget(Some(&title_stack));
        header.pack_end(&hidden_button);
        header.pack_end(&search_button);
        header.pack_end(&sort_menu.button);
        header.pack_end(&view_switcher);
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
        content.append(&notebook);
        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        content.append(queue.widget());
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
            notebook,
            tabs: RefCell::new(Vec::new()),
            pathbar,
            title_stack,
            entry,
            search_entry,
            search_button,
            search_timeout: RefCell::new(None),
            completion,
            completion_list,
            completions: RefCell::new(Vec::new()),
            status,
            back_button,
            forward_button,
            up_button,
            hidden_button,
            list_toggle,
            grid_toggle,
            sort_menu,
            context_menu,
            sidebar,
            undo: RefCell::new(ops::undo::UndoJournal::new(20)),
            queue: queue.clone(),
            cut_marker: CutMarker::default(),
            dialogs: dialogs::dialogs(),
            volume_watch: RefCell::new(None),
            typeahead: RefCell::new((String::new(), None)),
        });
        this.window.set(Some(&window));
        // 补全列表挂到窗口上（挂到 Entry 上会被 Entry 的高度夹住），
        // 显示时再用 `pointing_to` 指到地址栏下面。
        this.completion.set_parent(&window);
        this.context_menu.attach(&window);
        // SAFETY: 键固定、值类型固定是 `Rc<Window>`，只写不读；窗口析构时一起释放。
        unsafe { window.set_data("mojia-files-state", this.clone()) };
        Self::connect(&this, &reload_button, &window);
        this.open_tab(initial, true);
        this
    }

    /// 显示窗口。
    pub fn present(&self) {
        if let Some(window) = self.window.upgrade() {
            window.present();
        }
    }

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
                if let Some(tab) = this.active_tab() {
                    tab.set_show_hidden(button.is_active());
                }
                this.update_status();
            }
        });

        let weak = Rc::downgrade(this);
        this.list_toggle.connect_toggled(move |button| {
            if !button.is_active() {
                return;
            }
            if let Some(this) = weak.upgrade() {
                if let Some(tab) = this.active_tab() {
                    tab.set_mode(ViewMode::List);
                }
            }
        });
        let weak = Rc::downgrade(this);
        this.grid_toggle.connect_toggled(move |button| {
            if !button.is_active() {
                return;
            }
            if let Some(this) = weak.upgrade() {
                if let Some(tab) = this.active_tab() {
                    tab.set_mode(ViewMode::Icon);
                    tab.set_zoom(tab.zoom());
                }
            }
        });

        let weak = Rc::downgrade(this);
        this.sort_menu.connect(move |spec| {
            tracing::debug!(?spec, "排序菜单");
            if let Some(this) = weak.upgrade() {
                if let Some(tab) = this.active_tab() {
                    tab.set_sort(spec);
                }
            }
        });

        // 切标签页 → 外围控件跟着当前 tab 走。
        let weak = Rc::downgrade(this);
        this.notebook.connect_switch_page(move |_, _, _| {
            if let Some(this) = weak.upgrade() {
                this.sync_from_active();
            }
        });

        // 侧栏导航。
        let weak = Rc::downgrade(this);
        this.sidebar.connect(move |location| {
            if let Some(this) = weak.upgrade() {
                this.navigate(location);
            }
        });

        // 设备：弹出/卸载。
        let weak = Rc::downgrade(this);
        this.sidebar.connect_eject(move |uri| {
            if let Some(this) = weak.upgrade() {
                this.eject_volume(uri);
            }
        });

        // 卷插拔：刷新侧栏（监视器要一直活着，存进字段）。
        //
        // 轮询线程是 **Send** 的（它跑在 core 自己的线程上，不碰 GTK），所以这里
        // 用一条通道把"变了"送回主循环——桥在消费方，core 不认识主循环。
        {
            let (sender, receiver) = async_channel::unbounded::<()>();
            let watch = mojia_files_core::volume::watch_changes(move || {
                let _ = sender.send_blocking(());
            });
            let weak = Rc::downgrade(this);
            glib::spawn_future_local(async move {
                while receiver.recv().await.is_ok() {
                    if let Some(this) = weak.upgrade() {
                        this.sidebar.refresh_devices();
                    }
                }
            });
            this.volume_watch.replace(Some(watch));
        }

        // 地址栏。
        let weak = Rc::downgrade(this);
        this.entry.connect_activate(move |entry| {
            if let Some(this) = weak.upgrade() {
                this.accept_address(entry.text().as_str());
            }
        });
        let weak = Rc::downgrade(this);
        this.entry.connect_changed(move |entry| {
            if let Some(this) = weak.upgrade() {
                this.refresh_completions(entry.text().as_str());
            }
        });
        let weak = Rc::downgrade(this);
        this.completion_list.connect_row_activated(move |_, row| {
            if let Some(this) = weak.upgrade() {
                #[allow(clippy::cast_sign_loss)]
                this.accept_completion(row.index() as usize);
            }
        });

        // 右键菜单：每一项接到窗口的方法上。
        for (action, handler) in [
            (
                ContextAction::Open,
                Rc::new(|this: &Rc<Window>| this.open_selected()) as Rc<dyn Fn(&Rc<Window>)>,
            ),
            (
                ContextAction::ViewHex,
                Rc::new(|this: &Rc<Window>| this.view_hex_selected()),
            ),
            (
                ContextAction::Rename,
                Rc::new(|this: &Rc<Window>| this.rename_selected()),
            ),
            (
                ContextAction::Trash,
                Rc::new(|this: &Rc<Window>| this.trash_selected()),
            ),
            (
                ContextAction::Restore,
                Rc::new(|this: &Rc<Window>| this.restore_selected()),
            ),
            (
                ContextAction::Delete,
                Rc::new(|this: &Rc<Window>| this.delete_selected()),
            ),
            (
                ContextAction::EmptyTrash,
                Rc::new(|this: &Rc<Window>| this.empty_trash()),
            ),
            (
                ContextAction::NewFolder,
                Rc::new(|this: &Rc<Window>| this.new_folder()),
            ),
            (
                ContextAction::Copy,
                Rc::new(|this: &Rc<Window>| this.copy_selected(false)),
            ),
            (
                ContextAction::Cut,
                Rc::new(|this: &Rc<Window>| this.copy_selected(true)),
            ),
            (
                ContextAction::Paste,
                Rc::new(|this: &Rc<Window>| this.paste()),
            ),
            (
                ContextAction::Properties,
                Rc::new(|this: &Rc<Window>| this.show_properties()),
            ),
            (
                ContextAction::BatchRename,
                Rc::new(|this: &Rc<Window>| this.batch_rename()),
            ),
        ] {
            let weak = Rc::downgrade(this);
            let button = this.context_menu.button(action).clone();
            let handler = handler.clone();
            button.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.context_menu.popdown();
                    handler(&this);
                }
            });
        }

        // 搜索：按钮开合 → 搜索栏；输入变化（250ms 防抖）→ 递归搜索。
        let weak = Rc::downgrade(this);
        this.search_button.connect_toggled(move |button| {
            if let Some(this) = weak.upgrade() {
                this.toggle_search(button.is_active());
            }
        });
        let weak = Rc::downgrade(this);
        this.search_entry.connect_search_changed(move |entry| {
            if let Some(this) = weak.upgrade() {
                let text = entry.text().to_string();
                this.schedule_search(text);
            }
        });
        let weak = Rc::downgrade(this);
        this.search_entry.connect_stop_search(move |_| {
            if let Some(this) = weak.upgrade() {
                this.search_button.set_active(false);
            }
        });

        // 队列事件：进度进状态栏，结束时刷新列表并写撤销日志。
        {
            let weak = Rc::downgrade(this);
            this.queue.connect(move |event| {
                let Some(this) = weak.upgrade() else { return };
                match event {
                    QueueEvent::Progress { done, total, name } => {
                        let text = if total > 0 {
                            #[allow(clippy::cast_precision_loss)]
                            let percent = (done as f64 / total as f64 * 100.0).round();
                            format!("正在传输：{name}（{percent:.0}%）")
                        } else {
                            format!("正在传输：{name}")
                        };
                        this.status.set_text(&text);
                    }
                    QueueEvent::Finished { report, mode } => {
                        if mode == ops::transfer::TransferMode::Copy && !report.cancelled {
                            let created: Vec<String> =
                                report.done.iter().map(|item| item.to_uri.clone()).collect();
                            if !created.is_empty() {
                                this.undo
                                    .borrow_mut()
                                    .record(ops::undo::UndoOp::Pasted { to_uris: created });
                            }
                        }
                        let message = report.summary(mode);
                        if let Some(tab) = this.active_tab() {
                            tab.reload();
                        }
                        this.status.set_text(&message);
                    }
                    QueueEvent::Idle => this.update_status(),
                }
            });
        }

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
            let shift = state.contains(ModifierType::SHIFT_MASK);
            tracing::trace!(?key, alt, ctrl, shift, "按键");
            match (key, alt, ctrl, shift) {
                (Key::Left, true, false, _) => {
                    this.go_back();
                    glib::Propagation::Stop
                }
                (Key::Right, true, false, _) => {
                    this.go_forward();
                    glib::Propagation::Stop
                }
                (Key::Up, true, false, _) => {
                    this.go_up();
                    glib::Propagation::Stop
                }
                (Key::F5, false, false, _) => {
                    this.reload();
                    glib::Propagation::Stop
                }
                (Key::h | Key::H, false, true, _) => {
                    this.hidden_button
                        .set_active(!this.hidden_button.is_active());
                    glib::Propagation::Stop
                }
                (Key::l | Key::L, false, true, _) => {
                    this.show_address_bar();
                    glib::Propagation::Stop
                }
                (Key::t | Key::T, false, true, _) => {
                    this.open_tab(this.current_location(), true);
                    glib::Propagation::Stop
                }
                (Key::w | Key::W, false, true, _) => {
                    this.close_active_tab();
                    glib::Propagation::Stop
                }
                (Key::Page_Up, false, true, _) => {
                    this.cycle_tab(-1);
                    glib::Propagation::Stop
                }
                (Key::Page_Down, false, true, _) => {
                    this.cycle_tab(1);
                    glib::Propagation::Stop
                }
                (Key::_1, false, true, _) => {
                    this.list_toggle.set_active(true);
                    glib::Propagation::Stop
                }
                (Key::_2, false, true, _) => {
                    this.grid_toggle.set_active(true);
                    glib::Propagation::Stop
                }
                (Key::plus | Key::equal, false, true, _) => {
                    this.zoom_by(1);
                    glib::Propagation::Stop
                }
                (Key::minus, false, true, _) => {
                    this.zoom_by(-1);
                    glib::Propagation::Stop
                }
                (Key::_0, false, true, _) => {
                    this.set_zoom(DEFAULT_ZOOM);
                    glib::Propagation::Stop
                }
                (Key::F2, false, false, _) => {
                    this.rename_selected();
                    glib::Propagation::Stop
                }
                (Key::Delete, false, false, false) => {
                    this.trash_selected();
                    glib::Propagation::Stop
                }
                (Key::Delete, false, false, true) => {
                    this.delete_selected();
                    glib::Propagation::Stop
                }
                (Key::f | Key::F, false, true, _) => {
                    this.search_button
                        .set_active(!this.search_button.is_active());
                    glib::Propagation::Stop
                }
                (Key::a | Key::A, false, true, _) => {
                    if let Some(tab) = this.active_tab() {
                        tab.select_all();
                    }
                    glib::Propagation::Stop
                }
                (Key::i | Key::I, false, true, _) => {
                    this.show_properties();
                    glib::Propagation::Stop
                }
                (Key::n | Key::N, false, true, true) => {
                    this.new_folder();
                    glib::Propagation::Stop
                }
                (Key::z | Key::Z, false, true, _) => {
                    this.undo_last();
                    glib::Propagation::Stop
                }
                (Key::c | Key::C, false, true, _) => {
                    this.copy_selected(false);
                    glib::Propagation::Stop
                }
                (Key::x | Key::X, false, true, _) => {
                    this.copy_selected(true);
                    glib::Propagation::Stop
                }
                (Key::v | Key::V, false, true, _) => {
                    this.paste();
                    glib::Propagation::Stop
                }
                (Key::Escape, false, false, _) => {
                    if this.title_stack.visible_child_name().as_deref() == Some("entry") {
                        this.hide_address_bar();
                    }
                    glib::Propagation::Stop
                }
                // typeahead：无修饰键的可打印字符
                (_, false, false, _) => {
                    if let Some(ch) = key.to_unicode().filter(|ch| !ch.is_control()) {
                        this.typeahead(ch);
                        return glib::Propagation::Proceed;
                    }
                    glib::Propagation::Proceed
                }
                _ => glib::Propagation::Proceed,
            }
        });
        window.add_controller(keys);

        // 关窗口时清掉标签页（枚举线程在 `Listing` 的 Drop 里被取消）。
        let weak = Rc::downgrade(this);
        window.connect_close_request(move |_| {
            if let Some(this) = weak.upgrade() {
                this.completion.unparent();
                this.context_menu.detach();
                this.tabs.borrow_mut().clear();
            }
            glib::Propagation::Proceed
        });
    }

    /// 打开一个标签页；`switch` 为真时切过去。
    pub fn open_tab(self: &Rc<Self>, location: Location, switch: bool) -> Rc<Tab> {
        let weak = Rc::downgrade(self);
        let tab = Tab::new(move || {
            if let Some(this) = weak.upgrade() {
                this.on_active_tab_changed();
            }
        });

        // 两个视图的"打开"都路由到窗口。
        let weak = Rc::downgrade(self);
        let this_tab = tab.clone();
        tab.list().connect_activate(move |_, position| {
            if let Some(this) = weak.upgrade() {
                this.open_at(&this_tab, position);
            }
        });
        let weak = Rc::downgrade(self);
        let this_tab = tab.clone();
        tab.grid().connect_activate(move |_, position| {
            if let Some(this) = weak.upgrade() {
                this.open_at(&this_tab, position);
            }
        });

        // 拖出：把当前选中项作为 uri-list 交给别的应用。
        //
        // 注意：一个 `GtkEventController` 只能挂到一个控件上（挂第二个会触发
        // "controller_get_widget == NULL" 的断言），所以列表和网格各建一个。
        let views: [gtk::Widget; 2] = [tab.list().clone().upcast(), tab.grid().clone().upcast()];
        for view in &views {
            let source = gtk::DragSource::new();
            source.set_actions(gtk::gdk::DragAction::COPY);
            let weak = Rc::downgrade(self);
            let this_tab = tab.clone();
            source.connect_prepare(move |_, _, _| {
                weak.upgrade()?;
                let uris: Vec<String> = this_tab
                    .selected()
                    .into_iter()
                    .map(|item| item.uri)
                    .collect();
                (!uris.is_empty()).then(|| clipboard::provider(&uris, false))
            });
            view.add_controller(source);
        }

        // 拖入：目标是当前文件夹（F4 仍不区分"拖到某个文件夹行上"，见 docs/20 §19.5）。
        for view in &views {
            let target = gtk::DropTarget::new(
                gtk::gdk::FileList::static_type(),
                gtk::gdk::DragAction::COPY,
            );
            let weak = Rc::downgrade(self);
            let this_tab = tab.clone();
            target.connect_drop(move |_, value, _, _| {
                let Some(this) = weak.upgrade() else {
                    return false;
                };
                let Ok(list) = value.get::<gtk::gdk::FileList>() else {
                    return false;
                };
                let uris: Vec<String> = list
                    .files()
                    .iter()
                    .map(|file| file.uri().to_string())
                    .filter(|uri| !uri.is_empty())
                    .collect();
                if uris.is_empty() || this_tab.in_trash() {
                    return false;
                }
                // F4：落到当前文件夹。"拖到某个文件夹行上"需要把控件反查成行，
                // 而 gtk4-rs 0.11 的 `ColumnViewCell` 是 `GtkListItem`（不是 Widget），
                // 没有受支持的映射 —— 见 docs/20 §19.5。
                let Some(destination) = this_tab
                    .location()
                    .map(|location| location.uri().to_string())
                else {
                    return false;
                };
                this.drop_files(uris, destination);
                true
            });
            view.add_controller(target);
        }

        // 右键菜单（列表与网格各接一个手势；菜单本身挂在窗口上）。
        for widget in [
            tab.list().clone().upcast::<gtk::Widget>(),
            tab.grid().clone().upcast::<gtk::Widget>(),
        ] {
            let gesture = gtk::GestureClick::new();
            gesture.set_button(3);
            let weak = Rc::downgrade(self);
            let this_tab = tab.clone();
            gesture.connect_pressed(move |gesture, _, x, y| {
                let Some(this) = weak.upgrade() else { return };
                let Some(window) = this.window.upgrade() else {
                    return;
                };
                let can_paste = clipboard::has_files(&gtk::prelude::WidgetExt::display(&window));
                let selected = this_tab.selected();
                this.context_menu.sync(
                    !selected.is_empty(),
                    this_tab.in_trash(),
                    can_paste,
                    selected.len() > 1,
                );
                let origin = gesture
                    .widget()
                    .and_then(|widget| {
                        widget
                            .compute_point(&window, &gtk::graphene::Point::new(x as f32, y as f32))
                    })
                    .unwrap_or_else(|| gtk::graphene::Point::new(0.0, 0.0));
                this.context_menu
                    .popup_at(f64::from(origin.x()), f64::from(origin.y()));
            });
            widget.add_controller(gesture);
        }

        let close = gtk::Button::from_icon_name("window-close-symbolic");
        close.add_css_class("flat");
        close.set_tooltip_text(Some("关闭标签页 (Ctrl+W)"));
        let weak = Rc::downgrade(self);
        let this_tab = tab.clone();
        close.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.close_tab_of(&this_tab);
            }
        });
        let tab_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        tab_box.append(&tab.tab_label);
        tab_box.append(&close);
        tab_box.set_tooltip_text(location.uri().into());

        self.tabs.borrow_mut().push(tab.clone());
        let index = self.notebook.append_page(&tab.page, Some(&tab_box));
        self.notebook.set_tab_reorderable(&tab.page, true);
        tab.navigate(location);
        if switch {
            self.notebook.set_current_page(Some(index));
            self.sync_from_active();
        }
        tab
    }

    fn active_index(&self) -> Option<usize> {
        let current = self.notebook.current_page()?;
        #[allow(clippy::cast_sign_loss)]
        Some(current as usize)
    }

    fn active_tab(&self) -> Option<Rc<Tab>> {
        let index = self.active_index()?;
        self.tabs.borrow().get(index).cloned()
    }

    fn tab_index(&self, tab: &Rc<Tab>) -> Option<usize> {
        self.tabs
            .borrow()
            .iter()
            .position(|candidate| Rc::ptr_eq(candidate, tab))
    }

    fn current_location(&self) -> Location {
        self.active_tab()
            .and_then(|tab| tab.location())
            .unwrap_or_else(Location::home)
    }

    fn navigate(self: &Rc<Self>, location: Location) {
        match self.active_tab() {
            Some(tab) => {
                tab.navigate(location);
            }
            None => {
                self.open_tab(location, true);
            }
        }
    }

    fn go_back(self: &Rc<Self>) {
        if let Some(tab) = self.active_tab() {
            let location = tab.history().back();
            if let Some(location) = location {
                tab.show(location);
            }
        }
    }

    fn go_forward(self: &Rc<Self>) {
        if let Some(tab) = self.active_tab() {
            let location = tab.history().forward();
            if let Some(location) = location {
                tab.show(location);
            }
        }
    }

    fn go_up(self: &Rc<Self>) {
        let parent = self.current_location().parent();
        if let Some(parent) = parent {
            self.navigate(parent);
        }
    }

    fn reload(self: &Rc<Self>) {
        if let Some(tab) = self.active_tab() {
            if let Some(location) = tab.location() {
                tab.show(location);
            }
        }
    }

    fn cycle_tab(&self, delta: i32) {
        let pages = self.notebook.n_pages();
        if pages < 2 {
            return;
        }
        let current = self.active_index().unwrap_or(0) as i32;
        #[allow(clippy::cast_sign_loss, clippy::cast_possible_wrap)]
        let next = ((current + delta).rem_euclid(pages as i32)) as u32;
        self.notebook.set_current_page(Some(next));
    }

    fn close_active_tab(self: &Rc<Self>) {
        if let Some(tab) = self.active_tab() {
            self.close_tab_of(&tab);
        }
    }

    fn close_tab_of(self: &Rc<Self>, tab: &Rc<Tab>) {
        let Some(index) = self.tab_index(tab) else {
            return;
        };
        self.tabs.borrow_mut().remove(index);
        self.notebook.remove_page(Some(index as u32));
        if self.tabs.borrow().is_empty() {
            if let Some(window) = self.window.upgrade() {
                window.close();
            }
        } else {
            self.sync_from_active();
        }
    }

    fn open_at(self: &Rc<Self>, tab: &Rc<Tab>, position: u32) {
        let Some((uri, is_dir)) = tab.uri_at(position) else {
            return;
        };
        if is_dir {
            if let Ok(location) = Location::parse(&uri) {
                tab.navigate(location);
                self.sync_from_active();
            }
        } else if let Err(error) = integration::launch_default(&uri) {
            tracing::warn!("打开 {uri} 失败：{error}");
            self.status.set_text(&format!("无法打开：{error}"));
        }
    }

    /// 当前标签页有任何变化（加载、选择、排序）时刷新外围控件。
    fn on_active_tab_changed(self: &Rc<Self>) {
        if self.tabs.borrow().is_empty() {
            return;
        }
        let Some(tab) = self.active_tab() else { return };
        // 只有"当前页"的变化才需要刷 headerbar，否则会串台。
        self.update_status();
        self.sync_nav();
        let location = tab.location();
        if let Some(location) = location {
            self.rebuild_pathbar(&location);
            self.sidebar.sync(&location);
            if let Some(window) = self.window.upgrade() {
                window.set_title(Some(location.name()));
            }
        }
    }

    /// 切标签页后把外围控件对齐到新的当前页。
    fn sync_from_active(self: &Rc<Self>) {
        let Some(tab) = self.active_tab() else { return };
        self.hidden_button.set_active(tab.show_hidden());
        match tab.mode() {
            ViewMode::List => self.list_toggle.set_active(true),
            ViewMode::Icon => self.grid_toggle.set_active(true),
        }
        self.sort_menu.sync(tab.sort_spec());
        self.hide_address_bar();
        self.on_active_tab_changed();
    }

    fn update_status(&self) {
        // 传输进行中时状态栏归队列管，别被"共 N 项"盖掉。
        if self.queue.is_busy() {
            return;
        }
        if let Some(tab) = self.active_tab() {
            if tab.is_searching() {
                let summary = tab
                    .search_summary()
                    .unwrap_or_else(|| "正在搜索…".to_string());
                self.status.set_text(&summary);
                return;
            }
            self.status
                .set_text(&items_text(tab.visible_count(), tab.selected_count()));
        } else {
            self.status.set_text("");
        }
    }

    fn sync_nav(&self) {
        let Some(tab) = self.active_tab() else {
            self.back_button.set_sensitive(false);
            self.forward_button.set_sensitive(false);
            self.up_button.set_sensitive(false);
            return;
        };
        let history = tab.history();
        self.back_button.set_sensitive(history.can_back());
        self.forward_button.set_sensitive(history.can_forward());
        drop(history);
        let can_up = tab
            .location()
            .is_some_and(|location| location.parent().is_some());
        self.up_button.set_sensitive(can_up);
    }

    fn zoom_by(self: &Rc<Self>, delta: i32) {
        let Some(tab) = self.active_tab() else { return };
        let current = tab.zoom();
        let index = ICON_ZOOMS
            .iter()
            .position(|size| *size == current)
            .unwrap_or(2);
        #[allow(clippy::cast_possible_wrap, clippy::cast_sign_loss)]
        let next = (index as i32 + delta).clamp(0, ICON_ZOOMS.len() as i32 - 1) as usize;
        self.set_zoom(ICON_ZOOMS[next]);
    }

    fn set_zoom(&self, zoom: i32) {
        if let Some(tab) = self.active_tab() {
            tab.set_zoom(zoom);
            if tab.mode() == ViewMode::List {
                // 列表视图没有格子尺寸，用一次切换把用户带到图标视图的尺度上不礼貌，
                // 所以这里只把尺寸记下，切到图标视图时生效。
                tracing::debug!(zoom, "图标尺寸已记录（列表视图下切到网格才可见）");
            }
        }
    }

    // ------------------------------------------------------------------
    // 文件操作（F2）：打开 / 重命名 / 新建 / 回收站 / 永久删除 / 撤销
    // ------------------------------------------------------------------

    /// 打开选中项（右键菜单第一项）。
    fn open_selected(self: &Rc<Self>) {
        let Some(tab) = self.active_tab() else { return };
        let Some(first) = tab.selected().into_iter().next() else {
            return;
        };
        if first.is_dir {
            if let Ok(location) = Location::parse(&first.uri) {
                tab.navigate(location);
                self.sync_from_active();
            }
        } else if let Err(error) = integration::launch_default(&first.uri) {
            self.status.set_text(&format!("无法打开：{error}"));
        }
    }

    /// 「以十六进制查看」：把第一个选中的文件交给 `mojia-text --hex`。
    ///
    /// hex 视图住在文本编辑器里（`docs/26` D3），这里**不**自己做查看器：
    /// 否则就是第二套窗口、第二份 .desktop、第二套最近文件。
    fn view_hex_selected(self: &Rc<Self>) {
        let Some(tab) = self.active_tab() else { return };
        let Some(first) = tab.selected().into_iter().next() else {
            return;
        };
        if first.is_dir {
            self.status.set_text("以十六进制查看只能用于文件");
            return;
        }
        let address = match mojia_files_core::fs::address_of(&first.uri) {
            Ok(address) => address,
            Err(error) => {
                self.status
                    .set_text(&format!("看不懂这个地址：{}", error.message));
                return;
            }
        };
        let path = std::path::PathBuf::from(address.path.as_str());
        match mojia_files_core::integration::launch_hex_viewer(&path) {
            Ok(()) => self
                .status
                .set_text("已在 mojia-text 的十六进制视图里打开（只读）"),
            Err(error) => self.status.set_text(&format!("打不开：{error}")),
        }
    }

    /// `F2`：重命名第一个选中项。
    fn rename_selected(self: &Rc<Self>) {
        let Some(tab) = self.active_tab() else { return };
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let Some(target) = tab.selected().into_iter().next() else {
            self.status.set_text("先选一个文件再重命名");
            return;
        };
        let weak = Rc::downgrade(self);
        dialogs::text_dialog(
            &window,
            &self.dialogs,
            "重命名",
            &target.name,
            "重命名",
            move |name| {
                let Some(this) = weak.upgrade() else { return };
                let uri = target.uri.clone();
                glib::spawn_future_local(async move {
                    match ops::rename::rename(uri, name.clone()).await {
                        Ok(renamed) => {
                            this.undo.borrow_mut().record(ops::undo::UndoOp::Renamed {
                                from_uri: renamed.from_uri,
                                to_uri: renamed.to_uri,
                            });
                            this.reload_active();
                            this.status
                                .set_text(&format!("已重命名为 {}", renamed.to_name));
                        }
                        Err(error) => this.show_op_error(&error),
                    }
                });
            },
        );
    }

    /// `Ctrl+Shift+N`：新建文件夹。
    fn new_folder(self: &Rc<Self>) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let Some(tab) = self.active_tab() else { return };
        if tab.in_trash() {
            self.status.set_text("回收站里不能新建文件夹");
            return;
        }
        let Some(location) = tab.location() else {
            return;
        };
        let parent = location.uri().to_string();
        let weak = Rc::downgrade(self);
        dialogs::text_dialog(
            &window,
            &self.dialogs,
            "新建文件夹",
            "新建文件夹",
            "创建",
            move |name| {
                let Some(this) = weak.upgrade() else { return };
                let parent = parent.clone();
                glib::spawn_future_local(async move {
                    match ops::create::create_folder(parent, name).await {
                        Ok(uri) => {
                            this.undo
                                .borrow_mut()
                                .record(ops::undo::UndoOp::CreatedFolder { uri });
                            this.reload_active();
                            this.status.set_text("已新建文件夹");
                        }
                        Err(error) => this.show_op_error(&error),
                    }
                });
            },
        );
    }

    /// `Delete`：移到回收站（不弹确认，和 Nautilus 一致）。
    fn trash_selected(self: &Rc<Self>) {
        let Some(tab) = self.active_tab() else { return };
        if tab.in_trash() {
            self.delete_selected();
            return;
        }
        let targets: Vec<String> = tab.selected().into_iter().map(|item| item.uri).collect();
        if targets.is_empty() {
            self.status.set_text("没有选中项");
            return;
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let report = ops::trash::trash_items(targets).await;
            let Some(this) = weak.upgrade() else { return };
            for item in &report.trashed {
                this.undo.borrow_mut().record(ops::undo::UndoOp::Trashed {
                    original_path: item.original_path.clone(),
                });
            }
            let message = report.summary();
            this.reload_active();
            this.status.set_text(&message);
            if let Some((_, error)) = report.failed.first() {
                if error.kind == ops::OpErrorKind::TrashUnsupported {
                    this.status
                        .set_text("这个位置不支持回收站：请用 Shift+Delete 永久删除");
                }
            }
        });
    }

    /// `Shift+Delete`：永久删除（二次确认）。
    fn delete_selected(self: &Rc<Self>) {
        let Some(tab) = self.active_tab() else { return };
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let targets: Vec<String> = tab.selected().into_iter().map(|item| item.uri).collect();
        if targets.is_empty() {
            self.status.set_text("没有选中项");
            return;
        }
        let count = targets.len();
        let weak = Rc::downgrade(self);
        dialogs::confirm(
            &window,
            &format!("永久删除 {count} 项？"),
            "这些文件不会进入回收站，删除后无法恢复。",
            "永久删除",
            move || {
                let Some(this) = weak.upgrade() else { return };
                let targets = targets.clone();
                glib::spawn_future_local(async move {
                    let report = ops::delete::delete_items(targets).await;
                    let message = match (report.trashed.len(), report.failed.len()) {
                        (ok, 0) => format!("已永久删除：{ok} 项"),
                        (0, failed) => format!("删除失败：{failed} 项"),
                        (ok, failed) => format!("已删除 {ok} 项，{failed} 项失败"),
                    };
                    this.reload_active();
                    this.status.set_text(&message);
                });
            },
        );
    }

    /// 开合搜索栏。
    fn toggle_search(self: &Rc<Self>, active: bool) {
        if active {
            self.title_stack.set_visible_child_name("search");
            self.search_entry.grab_focus();
            let text = self.search_entry.text().to_string();
            if !text.trim().is_empty() {
                self.schedule_search(text);
            }
        } else {
            self.search_timeout.replace(None);
            self.title_stack.set_visible_child_name("crumbs");
            if let Some(tab) = self.active_tab() {
                tab.stop_search();
            }
            self.update_status();
        }
    }

    /// 输入防抖 250ms 再搜（每敲一个字都遍历一遍目录太浪费）。
    fn schedule_search(self: &Rc<Self>, text: String) {
        if let Some(source) = self.search_timeout.replace(None) {
            source.remove();
        }
        let trimmed = text.trim().to_string();
        if trimmed.is_empty() {
            if let Some(tab) = self.active_tab() {
                tab.stop_search();
            }
            self.update_status();
            return;
        }
        let weak = Rc::downgrade(self);
        let source =
            glib::timeout_add_local_once(std::time::Duration::from_millis(250), move || {
                let Some(this) = weak.upgrade() else { return };
                this.search_timeout.replace(None);
                if let Some(tab) = this.active_tab() {
                    tab.start_search(trimmed.clone());
                }
                this.status.set_text("正在搜索…");
            });
        self.search_timeout.replace(Some(source));
    }

    /// 属性（`Ctrl+I` / 右键菜单）。
    fn show_properties(self: &Rc<Self>) {
        let Some(tab) = self.active_tab() else { return };
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let Some(target) = tab.selected().into_iter().next() else {
            self.status.set_text("先选一个文件再看属性");
            return;
        };
        match ops::inspect::details_now(&target.uri) {
            Ok(details) => {
                dialogs::properties_window(&window, &self.dialogs, details);
            }
            Err(error) => self.show_op_error(&error),
        }
    }

    /// 批量重命名（选中 ≥2 项时可用）。
    fn batch_rename(self: &Rc<Self>) {
        let Some(tab) = self.active_tab() else { return };
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let sources: Vec<String> = tab.selected().into_iter().map(|item| item.uri).collect();
        if sources.len() < 2 {
            self.status.set_text("批量重命名需要选中至少两个条目");
            return;
        }
        let weak = Rc::downgrade(self);
        dialogs::batch_rename_window(&window, &self.dialogs, sources, move |plan| {
            let Some(this) = weak.upgrade() else { return };
            let pairs: Vec<(String, String)> = plan
                .steps
                .iter()
                .map(|step| (step.from_uri.clone(), step.to_uri.clone()))
                .collect();
            glib::spawn_future_local(async move {
                match ops::batch_rename::apply(plan).await {
                    Ok(done) => {
                        this.undo
                            .borrow_mut()
                            .record(ops::undo::UndoOp::BatchRenamed { pairs });
                        this.reload_active();
                        this.status.set_text(&format!("已重命名 {done} 项"));
                    }
                    Err(error) => this.show_op_error(&error),
                }
            });
        });
    }

    /// 弹出/卸载一个卷。
    fn eject_volume(self: &Rc<Self>, uri: String) {
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = mojia_files_core::volume::unmount(uri).await;
            let Some(this) = weak.upgrade() else { return };
            match result {
                Ok(()) => this.status.set_text("已弹出"),
                Err(error) => {
                    tracing::warn!("弹出失败：{error}");
                    this.status.set_text(&format!("弹出失败：{error}"));
                }
            }
            this.sidebar.refresh_devices();
        });
    }

    /// 处理 `org.freedesktop.FileManager1` / `--select` 的"显示并选中"。
    pub fn show_files(self: &Rc<Self>, uris: Vec<String>, select: bool) {
        let Some(first) = uris.first().cloned() else {
            return;
        };
        let Ok(location) = Location::parse(&first) else {
            return;
        };
        // 文件 → 打开它所在的目录（并把文件选中）；目录 → 直接打开。
        let is_dir = mojia_files_core::location::is_directory(&location);
        let target = if select && !is_dir {
            location.parent().unwrap_or_else(|| location.clone())
        } else {
            location.clone()
        };
        tracing::info!(uri = %target.uri(), select, "打开位置");
        match self.active_tab() {
            Some(tab) => {
                if select {
                    tab.navigate_selecting(target, first);
                } else {
                    tab.navigate(target);
                }
                self.sync_from_active();
            }
            None => {
                let tab = self.open_tab(target, true);
                if select {
                    tab.navigate_selecting(tab.location().unwrap_or_else(Location::home), first);
                }
            }
        }
    }

    /// `Ctrl+C` / `Ctrl+X`：把选中项写进剪贴板。
    fn copy_selected(self: &Rc<Self>, cut: bool) {
        let Some(tab) = self.active_tab() else { return };
        let uris: Vec<String> = tab.selected().into_iter().map(|item| item.uri).collect();
        if uris.is_empty() {
            self.status.set_text("没有选中项");
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let display = gtk::prelude::WidgetExt::display(&window);
        clipboard::write(&display, &uris, cut);
        if cut {
            self.cut_marker.mark(&uris);
        } else {
            self.cut_marker.clear();
        }
        self.status.set_text(&format!(
            "已{} {} 项",
            if cut { "剪切" } else { "复制" },
            uris.len()
        ));
    }

    /// `Ctrl+V`：把剪贴板里的文件复制/移动进当前文件夹。
    ///
    /// 只有**我们自己**剪过的那批才是"移动"，其余一律复制（见 `clipboard.rs`）。
    fn paste(self: &Rc<Self>) {
        let Some(tab) = self.active_tab() else { return };
        if tab.in_trash() {
            self.status.set_text("回收站里不能粘贴");
            return;
        }
        let Some(location) = tab.location() else {
            return;
        };
        let destination = location.uri().to_string();
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let display = gtk::prelude::WidgetExt::display(&window);

        let weak = Rc::downgrade(self);
        clipboard::read(&display, move |files| {
            let Some(this) = weak.upgrade() else { return };
            if files.uris.is_empty() {
                this.status.set_text("剪贴板里没有文件");
                return;
            }
            let mode = if this.cut_marker.matches(&files.uris) {
                ops::transfer::TransferMode::Move
            } else {
                ops::transfer::TransferMode::Copy
            };
            let sources = files.uris.clone();
            if mode == ops::transfer::TransferMode::Move {
                this.cut_marker.clear();
            }
            this.start_transfer(sources, destination, mode);
        });
    }

    /// 拖放进来的文件：复制到当前文件夹。
    fn drop_files(self: &Rc<Self>, uris: Vec<String>, destination: String) {
        if uris.is_empty() {
            return;
        }
        self.start_transfer(uris, destination, ops::transfer::TransferMode::Copy);
    }

    /// 入队：先扫冲突，再决定要不要弹"冲突怎么办"。
    fn start_transfer(
        self: &Rc<Self>,
        sources: Vec<String>,
        destination: String,
        mode: ops::transfer::TransferMode,
    ) {
        if sources.is_empty() {
            return;
        }
        let conflicts = ops::transfer::conflicts(&sources, &destination);
        let job = |policy| Job {
            sources: sources.clone(),
            destination: destination.clone(),
            mode,
            policy,
        };
        if conflicts.is_empty() {
            self.queue.push(job(ops::transfer::ConflictPolicy::Rename));
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let examples = conflicts
            .iter()
            .take(3)
            .map(|conflict| conflict.name.clone())
            .collect::<Vec<_>>()
            .join("、");
        let weak = Rc::downgrade(self);
        dialogs::choose_conflict(&window, conflicts.len(), &examples, move |policy| {
            if let Some(this) = weak.upgrade() {
                this.queue.push(Job {
                    sources: sources.clone(),
                    destination: destination.clone(),
                    mode,
                    policy,
                });
            }
        });
    }

    /// 回收站视图里的"还原"。
    fn restore_selected(self: &Rc<Self>) {
        let Some(tab) = self.active_tab() else { return };
        let items: Vec<(String, String)> = tab
            .selected()
            .into_iter()
            .filter_map(|item| item.trash_orig_path.map(|path| (item.uri, path)))
            .collect();
        if items.is_empty() {
            self.status.set_text("选中的条目没有原始位置信息");
            return;
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let mut restored = 0;
            let mut failed = 0;
            for (uri, path) in items {
                match ops::trash::restore(uri, path).await {
                    Ok(_) => restored += 1,
                    Err(error) => {
                        tracing::warn!("还原失败：{error}");
                        failed += 1;
                    }
                }
            }
            let Some(this) = weak.upgrade() else { return };
            this.reload_active();
            this.status.set_text(&if failed == 0 {
                format!("已还原：{restored} 项")
            } else {
                format!("已还原 {restored} 项，{failed} 项失败")
            });
        });
    }

    /// 清空回收站（二次确认）。
    fn empty_trash(self: &Rc<Self>) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let weak = Rc::downgrade(self);
        dialogs::confirm(
            &window,
            "清空回收站？",
            "回收站里的内容会被永久删除，此操作不可撤销。",
            "清空",
            move || {
                let Some(this) = weak.upgrade() else { return };
                glib::spawn_future_local(async move {
                    let report = ops::trash::empty_trash().await;
                    let message = match (report.trashed.len(), report.failed.len()) {
                        (ok, 0) => format!("已清空回收站：{ok} 项"),
                        (0, failed) => format!("清空失败：{failed} 项"),
                        (ok, failed) => format!("已清空 {ok} 项，{failed} 项失败"),
                    };
                    this.reload_active();
                    this.status.set_text(&message);
                });
            },
        );
    }

    /// `Ctrl+Z`：撤销最近一步（回收站 / 重命名 / 新建）。
    fn undo_last(self: &Rc<Self>) {
        let mut undo = self.undo.borrow_mut();
        if !undo.can_undo() {
            self.status.set_text("没有可撤销的操作");
            return;
        }
        let label = undo.peek_label().unwrap_or("撤销").to_string();
        match undo.undo_last_now() {
            Ok(_) => {
                drop(undo);
                self.reload_active();
                self.status.set_text(&label);
            }
            Err(error) => {
                drop(undo);
                self.show_op_error(&error);
            }
        }
    }

    fn reload_active(self: &Rc<Self>) {
        if let Some(tab) = self.active_tab() {
            tab.reload();
        }
    }

    fn show_op_error(&self, error: &ops::OpError) {
        let text = match error.kind {
            ops::OpErrorKind::Refused => format!("已拒绝：{}", error.message),
            ops::OpErrorKind::TrashUnsupported => "这个位置不支持回收站".to_string(),
            _ => format!("操作失败：{}", error.message),
        };
        tracing::warn!("{text}");
        self.status.set_text(&text);
    }

    /// typeahead：累积输入，跳到第一个匹配项。
    fn typeahead(&self, ch: char) {
        let now = Instant::now();
        let mut state = self.typeahead.borrow_mut();
        // 注意：`Option::is_none_or` 要 Rust 1.82，而 workspace 的 MSRV 是 1.79。
        let expired = match state.1 {
            None => true,
            Some(started) => now.duration_since(started).as_millis() > TYPEAHEAD_WINDOW_MS,
        };
        if expired {
            state.0.clear();
        }
        state.1 = Some(now);
        state.0.push(ch);
        let prefix = state.0.clone();
        drop(state);

        if let Some(tab) = self.active_tab() {
            if let Some(position) = tab.find_by_prefix(&prefix) {
                tab.focus_row(position);
            }
        }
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

    fn show_address_bar(&self) {
        let text = self.current_location().uri().to_string();
        self.entry.set_text(&text);
        self.entry.select_region(0, -1);
        self.title_stack.set_visible_child_name("entry");
        self.entry.grab_focus();
        self.refresh_completions(&text);
    }

    fn hide_address_bar(&self) {
        if self.title_stack.visible_child_name().as_deref() == Some("entry") {
            self.title_stack.set_visible_child_name("crumbs");
        }
        self.completion.popdown();
    }

    fn refresh_completions(&self, text: &str) {
        while let Some(child) = self.completion_list.first_child() {
            self.completion_list.remove(&child);
        }
        let completions = complete(text, 12);
        for completion in &completions {
            let icon = gtk::Image::from_icon_name(if completion.is_dir {
                "folder-symbolic"
            } else {
                "text-x-generic-symbolic"
            });
            icon.set_pixel_size(16);
            let label = gtk::Label::new(Some(&completion.label));
            label.set_xalign(0.0);
            label.set_hexpand(true);
            label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            row.append(&icon);
            row.append(&label);
            self.completion_list.append(&row);
        }
        *self.completions.borrow_mut() = completions;
        if self.completions.borrow().is_empty() {
            self.completion.popdown();
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        if let Some(rect) = self.entry.compute_bounds(&window) {
            let gdk_rect = gtk::gdk::Rectangle::new(
                rect.x() as i32,
                rect.y() as i32,
                rect.width() as i32,
                rect.height() as i32,
            );
            self.completion.set_pointing_to(Some(&gdk_rect));
        }
        self.completion.popup();
    }

    fn accept_completion(self: &Rc<Self>, index: usize) {
        let Some(completion) = self.completions.borrow().get(index).cloned() else {
            return;
        };
        if completion.is_dir {
            // 目录：填进去继续补全，不导航（Nautilus 的手感）。
            self.entry.set_text(&completion.fill);
            self.entry.set_position(-1);
            self.entry.grab_focus();
            self.refresh_completions(&completion.fill);
        } else {
            self.accept_address(&completion.fill);
        }
    }

    fn accept_address(self: &Rc<Self>, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            self.hide_address_bar();
            return;
        }
        // 先按输入解析；解析不出/不存在时用第一条补全（Nautilus 的手感：
        // 输入 `/usr/lib/x86` 回车去 `x86_64-linux-gnu/`）。
        let resolved = resolve_argument(text).ok().filter(Location::exists);
        let target = resolved.or_else(|| {
            let first = self.completions.borrow().first().cloned()?;
            resolve_argument(&first.fill).ok().filter(Location::exists)
        });
        match target {
            Some(location) => {
                self.hide_address_bar();
                self.navigate(location);
            }
            None => {
                self.status.set_text(&format!("打不开：{text}"));
                self.entry.add_css_class("error");
            }
        }
    }
}
