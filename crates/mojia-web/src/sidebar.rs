//! 侧栏：书签 / 下载 / 历史 / 笔记 四个面板。
//!
//! 只负责**显示与回调**：数据都在 `WebWindow` 里（书签 JSON、历史 SQLite、下载 JSON、笔记目录），
//! 面板通过 `window` 的公开方法读写，避免两处各存一份。
//!
//! 行上都带一个"打开"和"删除"的语义：点行 = 在新标签打开；行尾小按钮 = 删。

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use gtk::gio;
use gtk::prelude::*;
use mojia_web_core::bookmarks::Bookmarks;
use mojia_web_core::history::{self as hcore, HistoryRow};
use mojia_web_core::session::Panel;

use crate::downloads::{DownloadState, Downloads};
use crate::window::WebWindow;

pub struct Sidebar {
    root: gtk::Box,
    stack: gtk::Stack,
    buttons: RefCell<Vec<(Panel, gtk::ToggleButton)>>,
    bookmark_list: gtk::ListBox,
    history_entry: gtk::Entry,
    history_list: gtk::ListBox,
    downloads_list: gtk::ListBox,
    notes_list: gtk::ListBox,
    window: Weak<WebWindow>,
    current: Cell<Panel>,
    /// 行下标 → 数据（免得把业务数据 encode 进控件）
    bookmark_ids: RefCell<Vec<u64>>,
    history_urls: RefCell<Vec<String>>,
}

impl Sidebar {
    pub fn new(window: &Rc<WebWindow>) -> Rc<Self> {
        let bookmark_list = gtk::ListBox::new();
        let history_list = gtk::ListBox::new();
        let downloads_list = gtk::ListBox::new();
        let notes_list = gtk::ListBox::new();
        for list in [&bookmark_list, &history_list, &downloads_list, &notes_list] {
            list.add_css_class("sidebar-list");
            list.set_selection_mode(gtk::SelectionMode::None);
        }

        let stack = gtk::Stack::new();
        stack.set_vexpand(true);

        // 四页**一次装好**：先 remove 再 add 会让列表控件被换到另一个 scroller 里，
        // 结果是"数据进去了、面板上什么都没有"（W2 踩过）。
        let bookmarks_page = gtk::Box::new(gtk::Orientation::Vertical, 4);
        bookmarks_page.add_css_class("sidebar-page");
        bookmarks_page.append(&scrolled(&bookmark_list));

        let downloads_page = gtk::Box::new(gtk::Orientation::Vertical, 4);
        downloads_page.add_css_class("sidebar-page");
        downloads_page.append(&scrolled(&downloads_list));

        let history_page = gtk::Box::new(gtk::Orientation::Vertical, 4);
        history_page.add_css_class("sidebar-page");
        let history_entry = gtk::Entry::builder()
            .placeholder_text("搜索历史…")
            .hexpand(true)
            .build();
        history_entry.add_css_class("sidebar-search");
        let clear_history = gtk::Button::from_icon_name("user-trash-symbolic");
        clear_history.add_css_class("flat");
        clear_history.set_tooltip_text(Some("清空历史"));
        let history_bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        history_bar.append(&history_entry);
        history_bar.append(&clear_history);
        history_page.append(&history_bar);
        history_page.append(&scrolled(&history_list));

        let notes_page = gtk::Box::new(gtk::Orientation::Vertical, 4);
        notes_page.add_css_class("sidebar-page");
        let new_note = gtk::Button::with_label("新建笔记");
        new_note.add_css_class("flat");
        new_note.set_halign(gtk::Align::Start);
        notes_page.append(&new_note);
        notes_page.append(&scrolled(&notes_list));

        stack.add_titled(&bookmarks_page, Some("bookmarks"), "书签");
        stack.add_titled(&downloads_page, Some("downloads"), "下载");
        stack.add_titled(&history_page, Some("history"), "历史");
        stack.add_titled(&notes_page, Some("notes"), "笔记");
        stack.set_visible_child_name("bookmarks");

        let this = Rc::new(Self {
            root: gtk::Box::new(gtk::Orientation::Vertical, 0),
            stack,
            buttons: RefCell::new(Vec::new()),
            bookmark_list,
            history_entry,
            history_list,
            downloads_list,
            notes_list,
            window: Rc::downgrade(window),
            current: Cell::new(Panel::Bookmarks),
            bookmark_ids: RefCell::new(Vec::new()),
            history_urls: RefCell::new(Vec::new()),
        });

        this.build_ui();
        this.wire(&new_note, &clear_history);
        this.refresh_all();
        this
    }

    fn build_ui(self: &Rc<Self>) {
        self.root.add_css_class("sidebar");
        self.root.set_width_request(280);

        let header = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        header.add_css_class("sidebar-header");

        let first: RefCell<Option<gtk::ToggleButton>> = RefCell::new(None);
        for (panel, title) in [
            (Panel::Bookmarks, "书签"),
            (Panel::Downloads, "下载"),
            (Panel::History, "历史"),
            (Panel::Notes, "笔记"),
        ] {
            let button = gtk::ToggleButton::with_label(title);
            button.add_css_class("flat");
            button.add_css_class("sidebar-tab");
            // 注意：`if let Some(x) = cell.borrow().as_ref()` 会把借用活到整个 if-let 块，
            // 于是在 else 里再 borrow_mut() 就 panic（真踩过）。先 clone 出来。
            let leader = first.borrow().clone();
            match leader {
                Some(leader) => button.set_group(Some(&leader)),
                None => {
                    *first.borrow_mut() = Some(button.clone());
                    button.set_active(true);
                }
            }
            header.append(&button);
            self.buttons.borrow_mut().push((panel, button));
        }

        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        header.append(&spacer);

        let close = gtk::Button::from_icon_name("window-close-symbolic");
        close.add_css_class("flat");
        close.set_tooltip_text(Some("收起侧栏 (F9)"));
        header.append(&close);

        self.root.append(&header);
        self.root.append(&self.stack);

        // 点页签切面板（组内互斥）
        for (panel, button) in self.buttons.borrow().iter() {
            let this = self.clone();
            let panel = *panel;
            button.connect_toggled(move |button| {
                if button.is_active() {
                    this.set_panel(panel);
                }
            });
        }
        {
            let this = self.clone();
            close.connect_clicked(move |_| this.set_visible(false));
        }
    }

    fn wire(self: &Rc<Self>, new_note: &gtk::Button, clear_history: &gtk::Button) {
        // 收藏行：点开 / 删
        {
            let this = self.clone();
            self.bookmark_list.connect_row_activated(move |_, row| {
                let ids = this.bookmark_ids.borrow();
                let Some(id) = ids.get(row.index() as usize).copied() else {
                    return;
                };
                drop(ids);
                if let Some(window) = this.window.upgrade() {
                    if let Some(url) = window.bookmark_url(id) {
                        window.open_url_new_tab(&url);
                    }
                }
            });
        }
        // 历史行：点开
        {
            let this = self.clone();
            self.history_list.connect_row_activated(move |_, row| {
                let urls = this.history_urls.borrow();
                let Some(url) = urls.get(row.index() as usize).cloned() else {
                    return;
                };
                drop(urls);
                if let Some(window) = this.window.upgrade() {
                    window.open_url_new_tab(&url);
                }
            });
        }
        // 历史搜索
        {
            let this = self.clone();
            self.history_entry.connect_changed(move |_| this.refresh_history());
        }
        // 下载行：打开文件
        {
            let this = self.clone();
            self.downloads_list.connect_row_activated(move |_, row| {
                if let Some(window) = this.window.upgrade() {
                    let downloads = window.downloads_clone();
                    if let Some(item) = downloads.items.get(row.index() as usize) {
                        if !item.path.is_empty() {
                            window.open_file(&item.path);
                        }
                    }
                }
            });
        }
        // 笔记行：打开文件
        {
            let this = self.clone();
            self.notes_list.connect_row_activated(move |_, row| {
                if let Some(window) = this.window.upgrade() {
                    let notes = window.notes();
                    if let Some(path) = notes.get(row.index() as usize) {
                        window.open_file(&path.to_string_lossy());
                    }
                }
            });
        }
        // 清空历史
        {
            let this = self.clone();
            clear_history.connect_clicked(move |_| {
                if let Some(window) = this.window.upgrade() {
                    window.history_clear();
                    this.refresh_history();
                }
            });
        }
        // 新建笔记
        {
            let this = self.clone();
            new_note.connect_clicked(move |_| {
                if let Some(window) = this.window.upgrade() {
                    if let Some(path) = window.create_note() {
                        this.refresh_notes();
                        window.open_file(&path.to_string_lossy());
                    }
                }
            });
        }
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    pub fn is_visible(&self) -> bool {
        self.root.is_visible()
    }

    pub fn set_visible(&self, visible: bool) {
        self.root.set_visible(visible);
    }

    pub fn set_panel(self: &Rc<Self>, panel: Panel) {
        self.current.set(panel);
        let name = match panel {
            Panel::Bookmarks => "bookmarks",
            Panel::Downloads => "downloads",
            Panel::History => "history",
            Panel::Notes => "notes",
        };
        self.stack.set_visible_child_name(name);
        for (button_panel, button) in self.buttons.borrow().iter() {
            let active = *button_panel == panel;
            if button.is_active() != active {
                button.set_active(active);
            }
        }
        self.refresh_all();
    }

    pub fn open_panel(self: &Rc<Self>, panel: Panel) {
        self.set_visible(true);
        self.set_panel(panel);
    }

    pub fn refresh_all(self: &Rc<Self>) {
        self.refresh_bookmarks();
        self.refresh_history();
        self.refresh_downloads();
        self.refresh_notes();
    }

    pub fn refresh_bookmarks(self: &Rc<Self>) {
        clear(&self.bookmark_list);
        self.bookmark_ids.borrow_mut().clear();
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let bookmarks: Bookmarks = window.bookmarks_clone();
        if bookmarks.is_empty() {
            self.bookmark_list
                .append(&empty_row("还没有书签：Ctrl+D 收藏当前页"));
            return;
        }
        for bookmark in bookmarks.items.iter().rev() {
            let delete = gtk::Button::from_icon_name("user-trash-symbolic");
            delete.add_css_class("flat");
            delete.add_css_class("row-action");
            delete.set_tooltip_text(Some("删除书签"));
            {
                let this = self.clone();
                let id = bookmark.id;
                delete.connect_clicked(move |_| {
                    if let Some(window) = this.window.upgrade() {
                        window.remove_bookmark(id);
                        this.refresh_bookmarks();
                    }
                });
            }
            let row = two_line_row_action(
                &bookmark.display_title(),
                &hcore::host_of(&bookmark.url),
                Some(&delete),
            );
            self.bookmark_list.append(&row);
            self.bookmark_ids.borrow_mut().push(bookmark.id);
        }
    }

    pub fn refresh_history(self: &Rc<Self>) {
        clear(&self.history_list);
        self.history_urls.borrow_mut().clear();
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let query = self.history_entry.text().to_string();
        let rows: Vec<HistoryRow> = if query.trim().is_empty() {
            window.history_recent(200)
        } else {
            window.history_search(&query, 200)
        };
        let total = window.history_count();
        tracing::debug!("history panel: {} 行（库里 {} 条）", rows.len(), total);
        for (panel, button) in self.buttons.borrow().iter() {
            if *panel == Panel::History {
                button.set_tooltip_text(Some(&format!("历史里共 {total} 条")));
            }
        }
        if rows.is_empty() {
            self.history_list
                .append(&empty_row("没有历史记录（内部页不记录）"));
            return;
        }

        let now = mojia_web_core::history::now();
        let mut last_day = String::new();
        for row in rows {
            let day = hcore::day_label(row.last_visit, now);
            if day != last_day {
                self.history_list.append(&day_row(&day));
                last_day = day;
            }
            let subtitle = format!(
                "{} · {} 次",
                hcore::host_of(&row.url),
                row.visit_count
            );
            let delete = gtk::Button::from_icon_name("user-trash-symbolic");
            delete.add_css_class("flat");
            delete.add_css_class("row-action");
            delete.set_tooltip_text(Some("从历史里删除这一条"));
            {
                let this = self.clone();
                let url = row.url.clone();
                delete.connect_clicked(move |_| {
                    if let Some(window) = this.window.upgrade() {
                        window.history_delete(&url);
                        this.refresh_history();
                    }
                });
            }
            let list_row = two_line_row_action(&row.display_title(), &subtitle, Some(&delete));
            self.history_list.append(&list_row);
            self.history_urls.borrow_mut().push(row.url);
        }
    }

    pub fn refresh_downloads(self: &Rc<Self>) {
        clear(&self.downloads_list);
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let downloads: Downloads = window.downloads_clone();
        let active = downloads.active();
        let downloads_label = if active > 0 {
            format!("下载 ({active})")
        } else {
            "下载".to_string()
        };
        for (panel, button) in self.buttons.borrow().iter() {
            if *panel == Panel::Downloads {
                button.set_label(&downloads_label);
            }
        }
        if downloads.items.is_empty() {
            self.downloads_list
                .append(&empty_row("还没有下载（点页面里的链接开始）"));
            return;
        }
        for item in &downloads.items {
            let row = gtk::ListBoxRow::new();
            let outer = gtk::Box::new(gtk::Orientation::Horizontal, 4);
            outer.set_margin_top(6);
            outer.set_margin_bottom(6);

            let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
            text.set_hexpand(true);
            let title = gtk::Label::new(Some(&item.file_name()));
            title.set_xalign(0.0);
            title.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            text.append(&title);

            let subtitle = match item.state {
                DownloadState::Running => format!("下载中 {:.0}%", item.fraction * 100.0),
                DownloadState::Done => "已完成".to_string(),
                DownloadState::Failed => format!("失败：{}", item.message),
            };
            let note = gtk::Label::new(Some(&subtitle));
            note.set_xalign(0.0);
            note.add_css_class("row-subtitle");
            text.append(&note);

            if item.state == DownloadState::Running {
                let progress = gtk::ProgressBar::new();
                progress.set_fraction(item.fraction);
                progress.set_show_text(false);
                text.append(&progress);
            }
            outer.append(&text);

            let actions = gtk::Box::new(gtk::Orientation::Horizontal, 2);
            match item.state {
                DownloadState::Running => {
                    let cancel = icon_button("process-stop-symbolic", "取消下载");
                    let this = self.clone();
                    let url = item.url.clone();
                    cancel.connect_clicked(move |_| {
                        if let Some(window) = this.window.upgrade() {
                            window.cancel_download(&url);
                            this.refresh_downloads();
                        }
                    });
                    actions.append(&cancel);
                }
                DownloadState::Done => {
                    let open = icon_button("document-open-symbolic", "打开文件");
                    let this = self.clone();
                    let path = item.path.clone();
                    open.connect_clicked(move |_| {
                        if let Some(window) = this.window.upgrade() {
                            window.open_file(&path);
                        }
                    });
                    actions.append(&open);
                }
                DownloadState::Failed => {
                    let retry = icon_button("view-refresh-symbolic", "重试");
                    let this = self.clone();
                    let url = item.url.clone();
                    retry.connect_clicked(move |_| {
                        if let Some(window) = this.window.upgrade() {
                            window.retry_download(&url);
                        }
                    });
                    actions.append(&retry);
                }
            }
            let remove = icon_button("user-trash-symbolic", "从列表移除（不删文件）");
            {
                let this = self.clone();
                let url = item.url.clone();
                remove.connect_clicked(move |_| {
                    if let Some(window) = this.window.upgrade() {
                        window.remove_download(&url);
                        this.refresh_downloads();
                    }
                });
            }
            actions.append(&remove);
            outer.append(&actions);

            row.set_child(Some(&outer));
            self.downloads_list.append(&row);
        }
    }

    pub fn refresh_notes(self: &Rc<Self>) {
        clear(&self.notes_list);
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let notes = window.notes();
        if notes.is_empty() {
            self.notes_list
                .append(&empty_row("还没有笔记：点上面「新建笔记」"));
            return;
        }
        for path in notes {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_default();
            let subtitle = path
                .parent()
                .map(|dir| dir.to_string_lossy().to_string())
                .unwrap_or_default();
            self.notes_list.append(&two_line_row(&name, &subtitle));
        }
    }
}

fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.add_css_class("flat");
    button.add_css_class("row-action");
    button.set_tooltip_text(Some(tooltip));
    button
}

fn scrolled(list: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .build();
    scroller.set_child(Some(list));
    scroller
}

fn clear(list: &gtk::ListBox) {
    while let Some(row) = list.row_at_index(0) {
        list.remove(&row);
    }
}

fn empty_row(text: &str) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    row.set_selectable(false);
    row.set_activatable(false);
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.set_wrap(true);
    label.add_css_class("row-subtitle");
    label.set_margin_top(10);
    label.set_margin_bottom(10);
    row.set_child(Some(&label));
    row
}

fn day_row(text: &str) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    row.set_selectable(false);
    row.set_activatable(false);
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.add_css_class("sidebar-day");
    label.set_margin_top(8);
    row.set_child(Some(&label));
    row
}

fn two_line_row(title: &str, subtitle: &str) -> gtk::ListBoxRow {
    two_line_row_action(title, subtitle, None::<&gtk::Widget>)
}

/// 两行行（标题 + 副标题），可在行尾放一个动作按钮。
///
/// **别在 `set_child` 之后再 reparent**：GTK4 里把 `ListBoxRow` 的 child 挪到新建的
/// `GtkBox` 里会出现"行还在、内容不见了"的鬼样子（W2 踩过）。行尾按钮一开始就给。
fn two_line_row_action(
    title: &str,
    subtitle: &str,
    action: Option<&impl IsA<gtk::Widget>>,
) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    let outer = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    outer.set_margin_top(5);
    outer.set_margin_bottom(5);

    let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
    text.set_hexpand(true);
    let title_label = gtk::Label::new(Some(title));
    title_label.set_xalign(0.0);
    title_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    title_label.add_css_class("row-title");
    text.append(&title_label);
    if !subtitle.is_empty() {
        let subtitle_label = gtk::Label::new(Some(subtitle));
        subtitle_label.set_xalign(0.0);
        subtitle_label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        subtitle_label.add_css_class("row-subtitle");
        text.append(&subtitle_label);
    }
    outer.append(&text);

    if let Some(action) = action {
        outer.append(action);
    }

    row.set_child(Some(&outer));
    row
}

/// 让工具栏/面板里打开文件时不用关心 `gio`
pub fn open_with_default_app(path: &str) {
    let uri = if path.starts_with("file://") {
        path.to_string()
    } else {
        format!("file://{}", path)
    };
    if let Err(err) = gio::AppInfo::launch_default_for_uri(&uri, None::<&gio::AppLaunchContext>) {
        tracing::warn!("打开 {path} 失败：{err}");
    }
}
