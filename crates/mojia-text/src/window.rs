//! 窗口：`GtkNotebook` 多标签 + headerbar + GAction。
//!
//! **为什么这里的标签用 `GtkNotebook`**：编辑器的标签本来就长在内容上方
//! （与 `mojia-files` 一致），`GtkNotebook` 直接给标签关闭按钮、重排、切换；
//! `mojia-terminal` 不用它，是因为终端标签要**长在标题栏里**（gnome-terminal 的样子），
//! 那是另一个取舍，不是"哪个更好"。
//!
//! 数据安全的东西集中在这里：保存前比对文件身份戳（外部修改检测），
//! 关标签 / 关窗口前确认未保存的改动。

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gtk::prelude::*;
use sourceview5::prelude::*;

use mojia_text_core::stamp::Stamp;

use crate::page::Page;
use crate::Options;

thread_local! {
    /// 活着的窗口。
    ///
    /// 为什么需要：所有信号/动作的闭包只持有 `Weak`（否则 `Rc<Window>` 里装着
    /// 引用自己的闭包 → 循环引用，窗口永不释放）。所以必须有人**持有**强引用，
    /// 窗口销毁时摘掉。`mojia-terminal` 已经踩过这个坑，照抄它的做法。
    static LIVE_WINDOWS: RefCell<Vec<Rc<Window>>> = const { RefCell::new(Vec::new()) };
}

pub struct Window {
    pub window: gtk::ApplicationWindow,
    notebook: gtk::Notebook,
    /// 所有标签页。顺序不一定是标签顺序（`GtkNotebook` 可重排），
    /// 所以index 一律用 `notebook.page_num(&page.root)` 现查。
    pages: RefCell<Vec<Rc<Page>>>,
}

impl Window {
    /// 建窗口并打开 `options.path`（没有就开一个空白标签）。
    pub fn open(app: &gtk::Application, options: Options) -> Rc<Self> {
        let window = gtk::ApplicationWindow::builder()
            .application(app)
            .title("文本编辑器")
            .default_width(980)
            .default_height(720)
            .build();

        // 显式用 HeaderBar：没有窗口管理器时（Xvfb / 裸 DRM）默认标题栏不出现
        let header = gtk::HeaderBar::new();
        window.set_titlebar(Some(&header));

        let notebook = gtk::Notebook::new();
        notebook.set_scrollable(true);
        notebook.set_show_border(false);
        window.set_child(Some(&notebook));

        let this = Rc::new(Self {
            window: window.clone(),
            notebook: notebook.clone(),
            pages: RefCell::new(Vec::new()),
        });
        LIVE_WINDOWS.with(|live| live.borrow_mut().push(this.clone()));

        this.build_header(&header);
        this.install_actions(app);
        this.install_notebook_handlers();
        this.install_close_guard();

        // 窗口必须已映射，错误对话框才会出现（T0 实测过）
        window.present();

        match options.path {
            Some(path) => this.open_path(&path, options.force_hex),
            None => this.new_tab(),
        }

        // 窗口销毁时把自己从 LIVE 里摘掉
        let weak = Rc::downgrade(&this);
        window.connect_destroy(move |_| {
            let Some(this) = weak.upgrade() else { return };
            LIVE_WINDOWS.with(|live| {
                live.borrow_mut().retain(|other| !Rc::ptr_eq(other, &this));
            });
        });

        this
    }

    fn build_header(self: &Rc<Self>, header: &gtk::HeaderBar) {
        let new_tab = gtk::Button::builder()
            .icon_name("tab-new-symbolic")
            .tooltip_text("新建标签 (Ctrl+T)")
            .build();
        let weak = Rc::downgrade(self);
        new_tab.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.new_tab();
            }
        });
        header.pack_start(&new_tab);

        let menu = gio::Menu::new();

        let file = gio::Menu::new();
        file.append(Some("新建标签"), Some("win.new"));
        file.append(Some("打开…"), Some("win.open"));
        file.append(Some("保存"), Some("win.save"));
        file.append(Some("另存为…"), Some("win.save-as"));
        file.append(Some("重新载入"), Some("win.reload"));
        file.append(Some("关闭标签"), Some("win.close-tab"));
        file.append(Some("退出"), Some("app.quit"));
        menu.append_submenu(Some("文件"), &file);

        let edit = gio::Menu::new();
        edit.append(Some("查找…"), Some("win.find"));
        edit.append(Some("查找并替换…"), Some("win.find-replace"));
        edit.append(Some("查找下一个"), Some("win.find-next"));
        edit.append(Some("查找上一个"), Some("win.find-prev"));
        edit.append(Some("跳到偏移…（hex）"), Some("win.goto-offset"));
        menu.append_submenu(Some("编辑"), &edit);

        // 「用编码重新打开」：候选清单来自 core（形式是 `action::参数`）
        let encodings = gio::Menu::new();
        for candidate in mojia_text_core::encoding::CANDIDATES {
            encodings.append(
                Some(candidate.label),
                Some(&format!("win.reopen-encoding::{}", candidate.id)),
            );
        }
        menu.append_submenu(Some("用编码重新打开"), &encodings);

        let newlines = gio::Menu::new();
        for (label, id) in [
            ("LF（Unix）", "lf"),
            ("CRLF（Windows）", "crlf"),
            ("CR（老 Mac）", "cr"),
        ] {
            newlines.append(Some(label), Some(&format!("win.newline::{id}")));
        }
        menu.append_submenu(Some("换行风格"), &newlines);

        let menu_button = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .tooltip_text("主菜单")
            .menu_model(&menu)
            .build();
        header.pack_end(&menu_button);
    }

    fn install_actions(self: &Rc<Self>, app: &gtk::Application) {
        // 窗口动作：闭包只拿 Weak，避免「Window 装着引用自己的闭包」
        self.action("new", |this| this.new_tab());
        self.action("open", |this| this.open_dialog());
        self.action("save", |this| this.save_current(false));
        self.action("save-as", |this| this.save_current(true));
        self.action("close-tab", |this| this.close_current_tab());
        self.action("reload", |this| this.reload_current());
        self.action("find", |this| this.search_current(true, false));
        self.action("find-replace", |this| this.search_current(true, true));
        self.action("find-next", |this| this.search_current(false, false));
        self.action("find-prev", |this| this.search_step(false));
        self.action("goto-offset", |this| this.goto_offset_dialog());

        // 带参数的动作：编码 / 换行
        let reopen = gio::SimpleAction::new("reopen-encoding", Some(glib::VariantTy::STRING));
        let weak = Rc::downgrade(self);
        reopen.connect_activate(move |_, parameter| {
            let Some(this) = weak.upgrade() else { return };
            let Some(id) = parameter.and_then(|value| value.str()) else {
                return;
            };
            this.reopen_current(id);
        });
        self.window.add_action(&reopen);

        let newline = gio::SimpleAction::new("newline", Some(glib::VariantTy::STRING));
        let weak = Rc::downgrade(self);
        newline.connect_activate(move |_, parameter| {
            let Some(this) = weak.upgrade() else { return };
            let Some(kind) = parameter.and_then(|value| value.str()) else {
                return;
            };
            let kind = match kind {
                "crlf" => sourceview5::NewlineType::CrLf,
                "cr" => sourceview5::NewlineType::Cr,
                _ => sourceview5::NewlineType::Lf,
            };
            if let Some(page) = this.current_page() {
                page.set_newline(kind);
            }
        });
        self.window.add_action(&newline);

        let quit = gio::SimpleAction::new("quit", None);
        let window = self.window.clone();
        quit.connect_activate(move |_, _| window.close());
        app.add_action(&quit);

        app.set_accels_for_action("win.new", &["<Control>t"]);
        app.set_accels_for_action("win.open", &["<Control>o"]);
        app.set_accels_for_action("win.save", &["<Control>s"]);
        app.set_accels_for_action("win.save-as", &["<Control><Shift>s"]);
        app.set_accels_for_action("win.close-tab", &["<Control>w"]);
        app.set_accels_for_action("win.reload", &["F5"]);
        app.set_accels_for_action("win.find", &["<Control>f"]);
        app.set_accels_for_action("win.find-replace", &["<Control>h"]);
        app.set_accels_for_action("win.find-next", &["<Control>g"]);
        app.set_accels_for_action("win.find-prev", &["<Control><Shift>g"]);
        app.set_accels_for_action("win.goto-offset", &["<Control>l"]);
        app.set_accels_for_action("app.quit", &["<Control>q"]);
    }

    fn action<F>(self: &Rc<Self>, name: &str, run: F)
    where
        F: Fn(&Rc<Window>) + 'static,
    {
        let action = gio::SimpleAction::new(name, None);
        let weak = Rc::downgrade(self);
        action.connect_activate(move |_, _| {
            if let Some(this) = weak.upgrade() {
                run(&this);
            }
        });
        self.window.add_action(&action);
    }

    fn install_notebook_handlers(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.notebook.connect_switch_page(move |_, _, _| {
            if let Some(this) = weak.upgrade() {
                this.update_title();
                // 切页后焦点必须落在编辑区，否则打字没反应
                if let Some(page) = this.current_page() {
                    page.grab_focus();
                }
            }
        });
    }

    /// 关窗口前拦一下：有未保存改动就问。
    fn install_close_guard(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.window.connect_close_request(move |window| {
            let Some(this) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let dirty: Vec<String> = this
                .pages()
                .iter()
                .filter(|page| page.is_modified())
                .map(|page| page.title())
                .collect();
            if dirty.is_empty() {
                return glib::Propagation::Proceed;
            }

            let dialog = gtk::AlertDialog::builder()
                .message(format!("有 {} 个文件没保存", dirty.len()))
                .detail(format!(
                    "{}\n\n关掉就丢了。想保存先按 Ctrl+S（T2 会做「逐个询问」）。",
                    dirty.join("、")
                ))
                .buttons(["取消", "不保存并关闭"])
                .cancel_button(0)
                .default_button(0)
                .modal(true)
                .build();
            let parent = window.clone();
            let to_destroy = window.clone();
            dialog.choose(Some(&parent), gio::Cancellable::NONE, move |result| {
                if let Ok(1) = result {
                    to_destroy.destroy();
                }
            });
            glib::Propagation::Stop
        });
    }

    pub(crate) fn page_count(&self) -> usize {
        self.notebook.n_pages() as usize
    }

    pub(crate) fn pages(&self) -> Vec<Rc<Page>> {
        self.pages.borrow().clone()
    }

    fn current_page(&self) -> Option<Rc<Page>> {
        let index = self.notebook.current_page()?;
        self.pages
            .borrow()
            .iter()
            .find(|page| self.notebook.page_num(&page.root) == Some(index))
            .cloned()
    }

    /// 新标签（空白，未命名）。
    pub(crate) fn new_tab(self: &Rc<Self>) {
        let page = Page::new();
        page.set_status("新建文件 · Ctrl+S 保存");
        self.add_page(page);
    }

    /// 打开一个路径：已经有这个文件的标签就切过去（不重复开）。
    pub(crate) fn open_path(self: &Rc<Self>, path: &PathBuf, force_hex: bool) {
        let canonical = std::fs::canonicalize(path).ok();
        if let Some(existing) = self.pages().into_iter().find(|page| {
            let Some(open) = page.path() else {
                return false;
            };
            match (&canonical, std::fs::canonicalize(&open).ok()) {
                (Some(a), Some(b)) => *a == b,
                _ => open == *path,
            }
        }) {
            self.select(&existing);
            return;
        }

        let page = Page::new();
        self.add_page(page.clone());
        page.load(path, force_hex);
        self.update_title();
    }

    fn add_page(self: &Rc<Self>, page: Rc<Page>) {
        let tab = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        tab.append(&page.tab_label);
        let close = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .has_frame(false)
            .tooltip_text("关闭标签 (Ctrl+W)")
            .build();
        close.add_css_class("flat");
        tab.append(&close);

        let index = self.notebook.append_page(&page.root, Some(&tab));
        self.notebook.set_tab_reorderable(&page.root, true);
        self.notebook.set_current_page(Some(index));
        self.pages.borrow_mut().push(page.clone());
        page.grab_focus();

        let weak = Rc::downgrade(self);
        let target = page.clone();
        close.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.close_page(&target);
            }
        });

        self.update_title();
    }

    fn select(&self, page: &Rc<Page>) {
        if let Some(index) = self.notebook.page_num(&page.root) {
            self.notebook.set_current_page(Some(index));
        }
    }

    /// 关一个标签；有未保存改动就先问。
    fn close_page(self: &Rc<Self>, page: &Rc<Page>) {
        if !page.is_modified() {
            self.remove_page(page);
            return;
        }

        let dialog = gtk::AlertDialog::builder()
            .message(format!("{} 还没保存", page.title()))
            .detail("关掉就丢了。")
            .buttons(["取消", "不保存", "保存"])
            .cancel_button(0)
            .default_button(2)
            .modal(true)
            .build();

        let this = self.clone();
        let target = page.clone();
        dialog.choose(
            Some(&self.window),
            gio::Cancellable::NONE,
            move |result| match result {
                Ok(1) => this.remove_page(&target),
                Ok(2) => {
                    let next = this.clone();
                    let target2 = target.clone();
                    this.save_page(
                        target,
                        false,
                        Some(Box::new(move || next.remove_page(&target2))),
                    );
                }
                _ => {}
            },
        );
    }

    fn remove_page(self: &Rc<Self>, page: &Rc<Page>) {
        if let Some(index) = self.notebook.page_num(&page.root) {
            self.notebook.remove_page(Some(index));
        }
        self.pages
            .borrow_mut()
            .retain(|other| !Rc::ptr_eq(other, page));
        if self.notebook.n_pages() == 0 {
            self.window.close();
        }
        self.update_title();
    }

    fn close_current_tab(self: &Rc<Self>) {
        if let Some(page) = self.current_page() {
            self.close_page(&page);
        }
    }

    /// 打开查找栏（`focus = true`）或直接找下一个。
    fn search_current(self: &Rc<Self>, open_bar: bool, replace: bool) {
        let Some(page) = self.current_page() else {
            return;
        };
        if page.is_hex() {
            page.set_status("十六进制视图里没有查找（T3 再考虑扫块）");
            return;
        }
        if open_bar {
            page.open_search(replace);
        } else {
            page.find(true);
        }
    }

    fn search_step(self: &Rc<Self>, forward: bool) {
        if let Some(page) = self.current_page() {
            page.find(forward);
        }
    }

    /// 重新载入：脏的话先问（丢弃改动是不可逆的）。
    fn reload_current(self: &Rc<Self>) {
        let Some(page) = self.current_page() else {
            return;
        };
        if page.path().is_none() {
            page.set_status("这个标签还没有文件，没什么可重新载入的");
            return;
        }
        if !page.is_modified() {
            page.reload();
            return;
        }

        let dialog = gtk::AlertDialog::builder()
            .message(format!("{} 有没保存的改动", page.title()))
            .detail("重新载入会丢掉这些改动。")
            .buttons(["取消", "丢弃并重新载入"])
            .cancel_button(0)
            .default_button(0)
            .modal(true)
            .build();
        let target = page.clone();
        dialog.choose(Some(&self.window), gio::Cancellable::NONE, move |result| {
            if let Ok(1) = result {
                target.reload();
            }
        });
    }

    fn reopen_current(self: &Rc<Self>, id: &str) {
        let Some(page) = self.current_page() else {
            return;
        };
        if page.path().is_none() || page.is_hex() {
            page.set_status("只有文本页能换编码重新打开");
            return;
        }
        // 换了编码等于换了解释方式：未保存的改动先问一句
        if page.is_modified() {
            let dialog = gtk::AlertDialog::builder()
                .message(format!("{} 有没保存的改动", page.title()))
                .detail("换编码会重新从磁盘读取，未保存的改动会丢。")
                .buttons(["取消", "丢弃并重开"])
                .cancel_button(0)
                .default_button(0)
                .modal(true)
                .build();
            let target = page.clone();
            let id = id.to_string();
            dialog.choose(Some(&self.window), gio::Cancellable::NONE, move |result| {
                if let Ok(1) = result {
                    target.reopen_with_encoding(&id);
                }
            });
            return;
        }
        page.reopen_with_encoding(id);
    }

    /// hex 页的「跳到偏移」：一个小窗口 + 一个输入框（`GtkAlertDialog` 没有输入框）。
    fn goto_offset_dialog(self: &Rc<Self>) {
        let Some(page) = self.current_page() else {
            return;
        };
        if !page.is_hex() {
            page.set_status("「跳到偏移」只对十六进制视图有意义");
            return;
        }

        let dialog = gtk::Window::builder()
            .title("跳到偏移")
            .modal(true)
            .transient_for(&self.window)
            .default_width(360)
            .build();
        let entry = gtk::Entry::new();
        entry.set_placeholder_text(Some("0x1f40 或 8000（裸数字按十进制）"));

        let go = gtk::Button::with_label("跳转");
        go.add_css_class("suggested-action");
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row.set_margin_top(12);
        row.set_margin_bottom(12);
        row.set_margin_start(12);
        row.set_margin_end(12);
        row.append(&entry);
        row.append(&go);
        entry.set_hexpand(true);
        dialog.set_child(Some(&row));

        // 两个入口（Enter / 按钮）共用一份"跳"，所以用 Rc<dyn Fn> 而不是 FnOnce
        let target = page.clone();
        let window = dialog.clone();
        let entry_for_jump = entry.clone();
        let jump: Rc<dyn Fn()> = Rc::new(move || {
            let Some(offset) = mojia_text_core::hex::parse_offset(&entry_for_jump.text()) else {
                target.set_status("看不懂这个偏移：写 0x1f40 或 8000");
                return;
            };
            target.jump_to_offset(offset);
            window.close();
        });
        let jump_enter = jump.clone();
        entry.connect_activate(move |_| jump_enter());
        go.connect_clicked(move |_| jump());

        dialog.present();
        entry.grab_focus();
    }

    fn update_title(&self) {
        let title = match self.current_page() {
            Some(page) => {
                let mut title = page.title();
                if page.is_modified() {
                    title.push_str(" •");
                }
                title
            }
            None => "文本编辑器".to_string(),
        };
        self.window.set_title(Some(&title));
    }

    fn open_dialog(self: &Rc<Self>) {
        let dialog = gtk::FileDialog::new();
        dialog.set_title("打开文件");
        dialog.set_modal(true);

        let filter = gtk::FileFilter::new();
        filter.set_name(Some("所有文件"));
        filter.add_pattern("*");
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        dialog.set_filters(Some(&filters));
        dialog.set_default_filter(Some(&filter));

        let this = self.clone();
        dialog.open(Some(&self.window), gio::Cancellable::NONE, move |result| {
            if let Ok(file) = result {
                if let Some(path) = file.path() {
                    this.open_path(&path, false);
                }
            }
        });
    }

    fn save_current(self: &Rc<Self>, save_as: bool) {
        let Some(page) = self.current_page() else {
            return;
        };
        if page.is_hex() {
            page.set_status("十六进制视图是只读的，不能保存");
            return;
        }
        if page.is_read_only() {
            // 大文件只读：直接转「另存为」
            return self.save_page(page, true, None);
        }
        self.save_page(page, save_as, None);
    }

    /// 保存。`then` 在保存成功后执行（关标签时用）。
    fn save_page(self: &Rc<Self>, page: Rc<Page>, save_as: bool, then: Option<Box<dyn FnOnce()>>) {
        let Some(path) = page.path() else {
            return self.save_as_dialog(page, then);
        };
        if save_as {
            return self.save_as_dialog(page, then);
        }

        // 外部修改检测：打开之后文件被别人改过/换过就问一句
        let changed = match (page.stamp(), Stamp::of(&path).ok()) {
            (Some(before), Some(now)) if before.differs_from(&now) => Some((before, now)),
            _ => None,
        };
        if let Some((before, now)) = changed {
            let why = before.explain_difference(&now).to_string();
            // 缓冲是干净的：正解是「重新载入」，而不是让我们覆盖别人
            if !page.is_modified() {
                let dialog = gtk::AlertDialog::builder()
                    .message(format!("{} 在磁盘上变了", page.title()))
                    .detail(format!("{why}\n\n你没有未保存的改动，重新载入最安全。"))
                    .buttons(["取消", "重新载入"])
                    .cancel_button(0)
                    .default_button(1)
                    .modal(true)
                    .build();
                let target = page.clone();
                dialog.choose(Some(&self.window), gio::Cancellable::NONE, move |result| {
                    if let Ok(1) = result {
                        target.reload();
                    }
                });
                return;
            }

            let dialog = gtk::AlertDialog::builder()
                .message(format!("{} 在磁盘上变了", page.title()))
                .detail(format!("{why}\n\n覆盖会丢掉别人的改动；另存为最安全。"))
                .buttons(["取消", "重新载入", "另存为…", "覆盖"])
                .cancel_button(0)
                .default_button(2)
                .modal(true)
                .build();
            let this = self.clone();
            dialog.choose(
                Some(&self.window),
                gio::Cancellable::NONE,
                move |result| match result {
                    // 重新载入会丢未保存的改动，所以二次确认放在 reload_current 里
                    Ok(1) => this.reload_current(),
                    Ok(2) => this.save_as_dialog(page.clone(), then),
                    Ok(3) => this.write_page_to(page.clone(), path.clone(), then),
                    _ => {}
                },
            );
            return;
        }

        self.write_page_to(page, path, then);
    }

    fn save_as_dialog(self: &Rc<Self>, page: Rc<Page>, then: Option<Box<dyn FnOnce()>>) {
        let dialog = gtk::FileDialog::new();
        dialog.set_title("另存为");
        dialog.set_modal(true);
        let name = match page.path() {
            Some(path) => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "未命名.txt".to_string()),
            None => "未命名.txt".to_string(),
        };
        dialog.set_initial_name(Some(&name));

        let this = self.clone();
        dialog.save(Some(&self.window), gio::Cancellable::NONE, move |result| {
            let Ok(file) = result else { return };
            let Some(path) = file.path() else { return };
            this.write_page_to(page.clone(), path, then);
        });
    }

    /// 真正落盘：`GtkSourceFileSaver`（原子替换）→ 成功后更新状态。
    fn write_page_to(
        self: &Rc<Self>,
        page: Rc<Page>,
        path: PathBuf,
        then: Option<Box<dyn FnOnce()>>,
    ) {
        let receiver = start_save(&page, &path);

        let this = self.clone();
        glib::MainContext::default().spawn_local(async move {
            match receiver.recv().await {
                Ok(Ok(())) => {
                    page.after_save(&path);
                    this.update_title();
                    if let Some(then) = then {
                        then();
                    }
                }
                Ok(Err(message)) => page.set_status(&format!("保存失败：{message}")),
                Err(_) => {}
            }
        });
    }
}

/// 起一次保存，返回「结果通道」。
///
/// 单独抽出来是因为 `save_async` 的回调要求 `Send`（GTK 对象不是 Send），
/// 而 `--self-check` 需要自己 await 这个结果（不能走 spawn_local 里的后续动作）。
pub(crate) fn start_save(
    page: &Rc<Page>,
    path: &std::path::Path,
) -> async_channel::Receiver<Result<(), String>> {
    page.file().set_location(Some(&gio::File::for_path(path)));
    let saver = sourceview5::FileSaver::new(page.buffer(), page.file());
    page.apply_save_options(&saver);
    let (sender, receiver) = async_channel::bounded(1);
    saver.save_async(
        glib::Priority::DEFAULT,
        gio::Cancellable::NONE,
        move |result| {
            let _ = sender.send_blocking(result.map_err(|error| error.to_string()));
        },
    );
    receiver
}
