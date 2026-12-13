//! 一个标签页：`GtkSourceView` + 查找栏 + 横幅 + 状态栏，以及它对应的文件身份。
//!
//! 页面自己知道「我是什么文件、脏没脏、能不能写、用什么编码/换行」；
//! 窗口只负责动作与对话框。

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk::prelude::*;
use sourceview5::prelude::*;
use sourceview5::{Encoding, NewlineType};

use mojia_text_core::hex;
use mojia_text_core::open::{self, OpenPlan};
use mojia_text_core::sniff::{self, BinaryReason, Sniff, SNIFF_LEN};
use mojia_text_core::stamp::Stamp;

/// hex 查找最多记多少个命中（够了：hex 里要的是"跳到哪一行"）。
const MAX_HEX_HITS: usize = 200;

#[derive(Default)]
struct State {
    path: Option<PathBuf>,
    /// 打开 / 保存时的文件身份戳（外部修改检测用）。
    stamp: Option<Stamp>,
    /// 这一页是 hex 只读视图（不是文本编辑）。
    hex: bool,
    read_only: bool,
    /// `GtkSourceFileLoader` 还在灌内容（自检要等它灌完）。
    loading: bool,
    /// 用户指定的编码（「用编码重新打开」），保存时也用它写回。
    encoding: Option<Encoding>,
    /// 用户指定的换行风格，保存时用它。
    newline: Option<NewlineType>,
    /// sniff 判成「非 UTF-8 文本」（编码是 loader 猜的）。
    non_utf8: bool,
    /// 文件长度（hex 状态栏算行号用）。
    len: u64,
}

pub struct Page {
    /// 加进 `GtkNotebook` 的控件（横幅 + 查找栏 + 编辑区 + 状态栏）。
    pub root: gtk::Box,
    /// 标签文字（未保存时带 `•`）。
    pub tab_label: gtk::Label,
    buffer: sourceview5::Buffer,
    view: sourceview5::View,
    /// "text" / "hex" 两套视图切换
    stack: gtk::Stack,
    hex_scroller: gtk::ScrolledWindow,
    hex_list: RefCell<Option<gtk::ListView>>,
    hex_model: RefCell<Option<crate::hex_model::HexModel>>,
    /// 刚跳过偏移：吞掉紧随而来的那次滚动回调（它给的是估算行号，会和精确值差几行）
    hex_suppress_scroll: std::cell::Cell<bool>,
    file: sourceview5::File,
    banner_box: gtk::Box,
    banner: gtk::Label,
    status: gtk::Label,
    search_bar: gtk::SearchBar,
    search_entry: gtk::SearchEntry,
    replace_entry: gtk::Entry,
    replace_box: gtk::Box,
    match_label: gtk::Label,
    search_settings: sourceview5::SearchSettings,
    search_context: sourceview5::SearchContext,
    regex_toggle: gtk::ToggleButton,
    case_toggle: gtk::ToggleButton,
    state: RefCell<State>,
}

impl Page {
    /// 一个空的「未命名」页。
    pub fn new() -> Rc<Self> {
        let buffer = sourceview5::Buffer::new(None);
        let view = sourceview5::View::with_buffer(&buffer);
        view.set_show_line_numbers(true);
        view.set_highlight_current_line(true);
        view.set_auto_indent(true);
        view.set_tab_width(4);

        let banner = gtk::Label::builder().xalign(0.0).wrap(true).build();
        let banner_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        banner_box.add_css_class("banner");
        banner_box.append(&banner);
        banner_box.set_visible(false);

        let scroller = gtk::ScrolledWindow::builder().vexpand(true).build();
        scroller.set_child(Some(&view));

        // hex 视图是**另一套**控件（GtkListView 虚拟化），和文本视图同一个 Stack
        let hex_scroller = gtk::ScrolledWindow::builder().vexpand(true).build();
        let stack = gtk::Stack::new();
        stack.set_vexpand(true);
        stack.add_named(&scroller, Some("text"));
        stack.add_named(&hex_scroller, Some("hex"));

        let status = gtk::Label::builder().xalign(0.0).build();
        status.add_css_class("status");

        // ---- 查找 / 替换栏 ----
        let search_settings = sourceview5::SearchSettings::new();
        search_settings.set_wrap_around(true);
        let search_context = sourceview5::SearchContext::new(&buffer, Some(&search_settings));

        let search_entry = gtk::SearchEntry::new();
        search_entry.set_placeholder_text(Some("查找"));
        search_entry.set_width_chars(24);

        let prev = gtk::Button::builder()
            .icon_name("go-up-symbolic")
            .tooltip_text("上一个 (Shift+Ctrl+G)")
            .build();
        let next = gtk::Button::builder()
            .icon_name("go-down-symbolic")
            .tooltip_text("下一个 (Ctrl+G)")
            .build();

        let match_label = gtk::Label::new(None);
        match_label.add_css_class("dim-label");

        let regex = gtk::ToggleButton::builder()
            .label(".*")
            .tooltip_text("正则表达式")
            .build();
        let case = gtk::ToggleButton::builder()
            .label("Aa")
            .tooltip_text("区分大小写")
            .build();

        let replace_entry = gtk::Entry::new();
        replace_entry.set_placeholder_text(Some("替换为"));
        replace_entry.set_width_chars(20);
        let replace_one = gtk::Button::with_label("替换");
        let replace_all = gtk::Button::with_label("全部替换");
        let replace_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        replace_box.append(&gtk::Label::new(Some("→")));
        replace_box.append(&replace_entry);
        replace_box.append(&replace_one);
        replace_box.append(&replace_all);
        replace_box.set_visible(false);

        let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        top.append(&search_entry);
        top.append(&prev);
        top.append(&next);
        top.append(&match_label);
        top.append(&regex);
        top.append(&case);

        let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
        content.append(&top);
        content.append(&replace_box);
        // GtkSearchBar 把子控件摆在中间；hexpand + Fill 才能撑满（靠左对齐）。
        // 这一步是截图对比出来的：不加就只有中间一小条，和编辑器不符。
        content.set_hexpand(true);
        content.set_halign(gtk::Align::Fill);
        content.set_margin_start(12);
        content.set_margin_end(12);
        content.set_margin_top(6);
        content.set_margin_bottom(6);

        let search_bar = gtk::SearchBar::new();
        search_bar.set_child(Some(&content));
        search_bar.connect_entry(&search_entry);
        search_bar.set_search_mode(false);

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&banner_box);
        root.append(&search_bar);
        root.append(&stack);
        root.append(&status);

        let tab_label = gtk::Label::new(None);

        let page = Rc::new(Self {
            root,
            tab_label,
            buffer,
            view,
            stack,
            hex_scroller,
            hex_list: RefCell::new(None),
            hex_model: RefCell::new(None),
            hex_suppress_scroll: std::cell::Cell::new(false),
            file: sourceview5::File::new(),
            banner_box,
            banner,
            status,
            search_bar,
            search_entry,
            replace_entry,
            replace_box,
            match_label,
            search_settings,
            search_context,
            regex_toggle: regex.clone(),
            case_toggle: case.clone(),
            state: RefCell::new(State::default()),
        });

        // 未保存标记：`•` 跟着 buffer 的 modified 走。
        //
        // 为什么不在 `changed` 里直接刷新：`GtkTextBuffer` 先发 `changed`、
        // **之后**才更新 `modified` 属性，所以在 `changed` 里读到的还是旧值
        // （自检第一次跑就抓到了：标签永远少一个 `•`）。用 idle 挪到本轮
        // 信号分发之后再读，才是编辑后的真实状态。
        let weak = Rc::downgrade(&page);
        page.buffer.connect_changed(move |_| {
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                if let Some(page) = weak.upgrade() {
                    page.refresh_label();
                }
            });
        });

        page.wire_search(&prev, &next, &replace_one, &replace_all, &regex, &case);
        page.follow_theme();
        page.refresh_label();
        page.refresh_status();
        page
    }

    fn wire_search(
        self: &Rc<Self>,
        prev: &gtk::Button,
        next: &gtk::Button,
        replace_one: &gtk::Button,
        replace_all: &gtk::Button,
        regex: &gtk::ToggleButton,
        case: &gtk::ToggleButton,
    ) {
        // 边打边搜：文本一变就更新高亮与计数
        let weak = Rc::downgrade(self);
        self.search_entry.connect_search_changed(move |entry| {
            let Some(page) = weak.upgrade() else { return };
            page.sync_query();
            if !entry.text().is_empty() {
                page.find(true);
            }
        });

        // Enter = 下一个
        let weak = Rc::downgrade(self);
        self.search_entry.connect_activate(move |_| {
            if let Some(page) = weak.upgrade() {
                page.find(true);
            }
        });
        // Esc = 关掉查找栏
        let weak = Rc::downgrade(self);
        self.search_entry.connect_stop_search(move |_| {
            if let Some(page) = weak.upgrade() {
                page.close_search();
            }
        });

        let weak = Rc::downgrade(self);
        let prev = prev.clone();
        prev.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.find(false);
            }
        });
        let weak = Rc::downgrade(self);
        let next = next.clone();
        next.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.find(true);
            }
        });
        let weak = Rc::downgrade(self);
        replace_one.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.replace_current();
            }
        });
        let weak = Rc::downgrade(self);
        replace_all.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.replace_all();
            }
        });

        // 正则 / 大小写：改了要重新搜
        for toggle in [regex, case] {
            let weak = Rc::downgrade(self);
            toggle.connect_toggled(move |_| {
                if let Some(page) = weak.upgrade() {
                    page.sync_query();
                }
            });
        }

        // 计数联动（搜索上下文算完才给数）
        let weak = Rc::downgrade(self);
        self.search_context
            .connect_occurrences_count_notify(move |_| {
                if let Some(page) = weak.upgrade() {
                    page.refresh_match_label();
                }
            });
    }

    /// 把查找框的当前状态写进 `SearchSettings`。
    fn sync_query(&self) {
        let text = self.search_entry.text().to_string();
        self.search_settings.set_search_text(Some(&text));
        self.search_settings.set_regex_enabled(self.regex_enabled());
        self.search_settings
            .set_case_sensitive(self.case_sensitive());
        self.search_context.set_highlight(true);
        self.refresh_match_label();
    }

    fn regex_enabled(&self) -> bool {
        self.regex_toggle.is_active()
    }

    fn case_sensitive(&self) -> bool {
        self.case_toggle.is_active()
    }

    pub fn buffer(&self) -> &sourceview5::Buffer {
        &self.buffer
    }

    /// 整个 buffer 的文本（自检与状态栏用；`GtkTextBuffer::text` 要传区间）。
    pub fn text(&self) -> String {
        self.buffer
            .text(&self.buffer.start_iter(), &self.buffer.end_iter(), true)
            .to_string()
    }

    pub fn file(&self) -> &sourceview5::File {
        &self.file
    }

    pub fn path(&self) -> Option<PathBuf> {
        self.state.borrow().path.clone()
    }

    pub fn stamp(&self) -> Option<Stamp> {
        self.state.borrow().stamp
    }

    /// 内容还在异步加载。
    pub fn is_loading(&self) -> bool {
        self.state.borrow().loading
    }

    pub fn is_hex(&self) -> bool {
        self.state.borrow().hex
    }

    pub fn is_read_only(&self) -> bool {
        let state = self.state.borrow();
        state.read_only || state.hex
    }

    pub fn is_modified(&self) -> bool {
        self.buffer.is_modified() && !self.is_hex()
    }

    /// 样式方案跟随系统的深色偏好（GtkSourceView 自带 `Adwaita` / `Adwaita-dark`）。
    fn follow_theme(self: &Rc<Self>) {
        let apply = {
            let buffer = self.buffer.clone();
            move || {
                let dark = gtk::Settings::default()
                    .map(|settings| settings.is_gtk_application_prefer_dark_theme())
                    .unwrap_or(false);
                let name = if dark { "Adwaita-dark" } else { "Adwaita" };
                let manager = sourceview5::StyleSchemeManager::new();
                if let Some(scheme) = manager.scheme(name) {
                    buffer.set_style_scheme(Some(&scheme));
                }
            }
        };
        apply();
        if let Some(settings) = gtk::Settings::default() {
            settings.connect_gtk_application_prefer_dark_theme_notify(move |_| apply());
        }
    }

    /// 把键盘焦点交给编辑区。
    pub fn grab_focus(&self) {
        self.view.grab_focus();
    }

    /// 标签 / 标题用的名字。
    pub fn title(&self) -> String {
        match self.path() {
            Some(path) => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string()),
            None => "未命名".to_string(),
        }
    }

    pub fn set_status(&self, text: &str) {
        self.status.set_label(text);
    }

    pub fn show_banner(&self, text: &str) {
        self.banner.set_label(text);
        self.banner_box.set_visible(true);
    }

    pub fn hide_banner(&self) {
        self.banner_box.set_visible(false);
    }

    // ---- 查找 / 替换 ----------------------------------------------------

    /// 打开查找栏（`replace = true` 时连替换行一起）。
    pub fn open_search(&self, replace: bool) {
        self.search_bar.set_search_mode(true);
        self.replace_box.set_visible(replace);
        self.search_entry.grab_focus();
        self.search_entry.select_region(0, -1);
    }

    /// 自检用：设置查找文本（会触发 search-changed，即完整的 UI 路径）。
    pub fn set_search_text(&self, text: &str) {
        self.search_entry.set_text(text);
    }

    /// 自检用：设置替换文本。
    pub fn set_replace_text(&self, text: &str) {
        self.replace_entry.set_text(text);
    }

    /// 自检用：hex 模型的总行数（不是 hex 页就是 None）。
    pub fn hex_rows(&self) -> Option<u64> {
        self.hex_model.borrow().as_ref().map(|model| model.rows())
    }

    /// 自检用：hex 第 `row` 行的文本。
    pub fn hex_row_text(&self, row: u64) -> Option<String> {
        self.hex_model.borrow().as_ref()?.row_text(row)
    }

    /// 自检用：查找计数标签的文字。
    pub fn match_label_text(&self) -> String {
        self.match_label.text().to_string()
    }

    /// 当前匹配数（-1 表示还没算出来）。
    pub fn occurrences(&self) -> i32 {
        self.search_context.occurrences_count()
    }

    pub fn close_search(&self) {
        self.search_bar.set_search_mode(false);
        self.search_settings.set_search_text(None);
        self.view.grab_focus();
    }

    /// 找下一个 / 上一个。
    pub fn find(&self, forward: bool) {
        self.sync_query();
        if self.search_entry.text().is_empty() {
            return;
        }
        if self.is_hex() {
            // hex 视图没有文本 buffer：扫文件字节，跳到命中的行
            if forward {
                self.hex_find();
            }
            return;
        }
        let iter = self.buffer.iter_at_mark(&self.buffer.get_insert());
        let hit = if forward {
            self.search_context.forward(&iter)
        } else {
            self.search_context.backward(&iter)
        };
        let Some((start, end, _wrapped)) = hit else {
            self.match_label.set_label("没找到");
            return;
        };
        self.buffer.select_range(&start, &end);
        self.buffer.place_cursor(&start);
        self.view.scroll_mark_onscreen(&self.buffer.get_insert());
        self.refresh_match_label();
    }

    pub fn replace_current(&self) {
        self.sync_query();
        let replacement = self.replace_entry.text().to_string();
        let iter = self.buffer.iter_at_mark(&self.buffer.get_insert());
        let Some((mut start, mut end, _wrapped)) = self.search_context.forward(&iter) else {
            self.set_status("没有可替换的匹配");
            return;
        };
        match self
            .search_context
            .replace(&mut start, &mut end, &replacement)
        {
            Ok(()) => self.find(true),
            Err(error) => self.set_status(&format!("替换失败：{error}")),
        }
    }

    pub fn replace_all(&self) {
        self.sync_query();
        let replacement = self.replace_entry.text().to_string();
        match self.search_context.replace_all(&replacement) {
            Ok(0) => self.set_status("没有可替换的匹配"),
            Ok(count) => {
                self.find(true);
                self.set_status(&format!("已替换 {count} 处"));
            }
            Err(error) => self.set_status(&format!("全部替换失败：{error}")),
        }
    }

    fn refresh_match_label(&self) {
        // hex 页的计数由 hex_find 自己写：`GtkSourceSearchContext` 绑的是**文本 buffer**，
        // 在 hex 页里那个 buffer 是旧的/空的，它的 notify 会把正确计数覆盖成"没找到"
        // （自检抓到过）。
        if self.is_hex() {
            return;
        }
        let count = self.search_context.occurrences_count();
        self.match_label.set_label(&describe_match_count(count));
    }

    // ---- 编码 / 换行 ----------------------------------------------------

    /// 当前编码的显示名（iconv 名，例如 `UTF-8` / `GB18030`）。
    pub fn encoding_label(&self) -> String {
        // 注意：`GtkSourceFile` 的 encoding 在 loader 灌完之前是 **NULL**，
        // 而 gtk-rs 的 getter 是 `from_glib_none`（NULL 会断言失败、直接 panic）。
        // 所以"还没加载 / 还没有文件"这两个状态一律不碰它。
        let (override_encoding, loading, has_path) = {
            let state = self.state.borrow();
            (state.encoding.clone(), state.loading, state.path.is_some())
        };
        if let Some(encoding) = override_encoding {
            return encoding.charset().to_string();
        }
        if loading || !has_path {
            return "…".to_string();
        }
        self.file.encoding().charset().to_string()
    }

    /// 当前换行风格的显示名。
    pub fn newline_label(&self) -> &'static str {
        let kind = self
            .state
            .borrow()
            .newline
            .unwrap_or_else(|| self.file.newline_type());
        match kind {
            NewlineType::CrLf => "CRLF",
            NewlineType::Cr => "CR",
            _ => "LF",
        }
    }

    /// 换行风格：只影响**下次保存**写什么，不改 buffer 里的字符。
    pub fn set_newline(&self, kind: NewlineType) {
        if self.is_hex() {
            self.set_status("十六进制视图没有换行风格可改");
            return;
        }
        self.state.borrow_mut().newline = Some(kind);
        self.buffer.set_modified(true);
        self.refresh_status();
        self.set_status(&format!(
            "换行风格改为 {}（保存时生效）",
            match kind {
                NewlineType::CrLf => "CRLF",
                NewlineType::Cr => "CR",
                _ => "LF",
            }
        ));
    }

    /// 「用某个编码重新打开」：用 loader 的候选编码强制解码，再重新加载。
    pub fn reopen_with_encoding(self: &Rc<Self>, id: &str) {
        let Some(encoding) = Encoding::from_charset(id) else {
            self.set_status(&format!("不支持编码 {id}"));
            return;
        };
        self.state.borrow_mut().encoding = Some(encoding);
        self.reload();
    }

    /// 从磁盘重新载入（丢弃未保存的改动由调用方确认）。
    pub fn reload(self: &Rc<Self>) {
        let Some(path) = self.path() else { return };
        let read_only = self.is_read_only();
        self.load_text(&path, read_only);
        self.refresh_status();
    }

    /// 保存前把「用户指定的编码 / 换行」贴到 saver 上。
    pub fn apply_save_options(&self, saver: &sourceview5::FileSaver) {
        let state = self.state.borrow();
        if let Some(encoding) = state.encoding.clone() {
            saver.set_encoding(Some(&encoding));
        }
        if let Some(newline) = state.newline {
            saver.set_newline_type(newline);
        }
    }

    // ---- 状态栏 / 标签 --------------------------------------------------

    /// 状态栏：`文本 · 7.8 KB · UTF-8 · LF · /path`（hex 页另有一套）。
    pub fn refresh_status(&self) {
        if self.is_hex() && self.path().is_some() {
            // hex 页的状态由 update_hex_status 写（含行号/偏移），这里不覆盖
            return;
        }
        let Some(path) = self.path() else {
            self.status.set_label("新建文件 · Ctrl+S 保存");
            return;
        };
        let size = std::fs::metadata(&path)
            .map(|metadata| metadata.len())
            .unwrap_or(0);
        let kind = if self.is_read_only() {
            OpenPlan::TextReadOnly.label()
        } else if self.state.borrow().non_utf8 {
            OpenPlan::TextOtherEncoding.label()
        } else {
            OpenPlan::Text.label()
        };
        self.status.set_label(&format!(
            "{kind} · {} · {} · {} · {}",
            human_size(size),
            self.encoding_label(),
            self.newline_label(),
            path.display()
        ));
    }

    /// 把标签文字刷新成「名字 + 可选 •」。
    fn refresh_label(&self) {
        let mut label = self.title();
        if self.is_hex() {
            label.push_str("（hex）");
        }
        if self.is_modified() {
            label.push_str(" •");
        }
        self.tab_label.set_label(&label);
    }

    // ---- 打开 ----------------------------------------------------------

    /// 打开一个文件（判定 → 文本页或 hex 页）。
    pub fn load(self: &Rc<Self>, path: &Path, force_hex: bool) {
        let metadata = match std::fs::metadata(path) {
            Ok(metadata) => metadata,
            Err(error) => {
                self.fail(&format!("打不开 {}：{error}", path.display()));
                return;
            }
        };
        if metadata.is_dir() {
            self.fail(&format!("{} 是目录（用 mojia-files 打开）", path.display()));
            return;
        }

        let len = metadata.len();
        let head = read_head(path, len);
        let sniffed = sniff::sniff(&head);
        let planned = open::plan(len, sniffed);

        // `--hex` 能覆盖「文本」的判定，但覆盖不了「二进制」——那本来就是 hex
        let is_hex = force_hex || matches!(planned, OpenPlan::Hex(_));
        let reason = match sniffed {
            Sniff::Binary(reason) => Some(reason),
            Sniff::Text | Sniff::TextNonUtf8 => None,
        };
        let read_only = matches!(planned, OpenPlan::TextReadOnly);
        let non_utf8 = planned == OpenPlan::TextOtherEncoding;

        {
            let mut state = self.state.borrow_mut();
            state.path = Some(path.to_path_buf());
            state.stamp = Stamp::of(path).ok();
            state.hex = is_hex;
            state.read_only = read_only;
            state.len = len;
            state.non_utf8 = non_utf8;
            // 新文件：编码/换行覆盖清空（不要从上一个文件带过来）
            if state.encoding.is_some() {
                state.encoding = None;
            }
            state.newline = None;
        }

        if is_hex {
            self.load_hex(path, len, reason);
        } else {
            if read_only {
                self.show_banner(&format!(
                    "大文件（{}），以只读方式打开：GtkSourceView 在 32 MiB 以上会卡（docs/26 R3）",
                    human_size(len)
                ));
            } else if non_utf8 {
                self.show_banner(
                    "这段内容不是合法 UTF-8（可能是 GB18030 / Big5 / Shift_JIS 的老文件）。\
                     已按候选编码解码，编码见状态栏；乱码就用菜单「用编码重新打开」。",
                );
            } else {
                self.hide_banner();
            }
            self.load_text(path, read_only);
            self.refresh_status();
        }
        self.refresh_label();
    }

    /// 文本：交给 `GtkSourceFileLoader`（编码 / BOM / 换行风格都由它处理）。
    fn load_text(self: &Rc<Self>, path: &Path, read_only: bool) {
        self.stack.set_visible_child_name("text");
        *self.hex_list.borrow_mut() = None;
        *self.hex_model.borrow_mut() = None;
        self.view.remove_css_class("hexview");
        self.view.set_editable(!read_only);
        self.state.borrow_mut().loading = true;

        let location = gio::File::for_path(path);
        self.file.set_location(Some(&location));
        let loader = sourceview5::FileLoader::new(&self.buffer, &self.file);

        // 用户指定了编码（「用…重新打开」）就强制它，否则让 loader 自己探测
        if let Some(encoding) = self.state.borrow().encoding.clone() {
            crate::encoding_ffi::force_encoding(&loader, &encoding);
        }

        // 回调要求 `Send`，GTK 对象不是 Send → 只回传 Result，UI 在 spawn_local 里处理
        let (sender, receiver) = async_channel::bounded(1);
        loader.load_async(
            glib::Priority::DEFAULT,
            gio::Cancellable::NONE,
            move |result| {
                let _ = sender.send_blocking(result.map_err(|error| error.to_string()));
            },
        );

        let page = self.clone();
        let filename = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let path = path.to_path_buf();
        glib::MainContext::default().spawn_local(async move {
            match receiver.recv().await {
                Ok(Ok(())) => {
                    guess_language(&page.buffer, &filename);
                    page.buffer.set_modified(false);
                    {
                        let mut state = page.state.borrow_mut();
                        state.loading = false;
                        state.stamp = Stamp::of(&path).ok();
                    }
                    page.refresh_label();
                    page.refresh_status();
                }
                Ok(Err(message)) => {
                    page.state.borrow_mut().loading = false;
                    page.fail(&format!("读不了这个文件：{message}"))
                }
                Err(_) => page.state.borrow_mut().loading = false,
            }
        });
    }

    /// hex：`GtkListView` + 虚拟化 `ListModel`（`docs/26` §6）。
    ///
    /// 关键：模型的行数就是整个文件的行数，所以滚动条覆盖全文件；
    /// `item()` 只在可见行被调用，字节由 `hex::Chunks` 按 1 MiB 块缓存。
    fn load_hex(self: &Rc<Self>, path: &Path, len: u64, reason: Option<BinaryReason>) {
        self.state.borrow_mut().len = len;

        let chunks = match hex::Chunks::open(path) {
            Ok(chunks) => chunks,
            Err(error) => {
                self.fail(&format!("读不了 {}：{error}", path.display()));
                return;
            }
        };
        let model = crate::hex_model::HexModel::new(chunks, len);

        let selection = gtk::SingleSelection::new(Some(model.clone()));
        selection.set_autoselect(false);
        selection.set_can_unselect(true);

        let factory = gtk::SignalListItemFactory::new();
        factory.connect_setup(|_, list_item| {
            let Some(list_item) = list_item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let label = gtk::Label::builder().xalign(0.0).build();
            label.add_css_class("hexrow");
            list_item.set_child(Some(&label));
        });
        factory.connect_bind(|_, list_item| {
            let Some(list_item) = list_item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let Some(label) = list_item
                .child()
                .and_then(|child| child.downcast::<gtk::Label>().ok())
            else {
                return;
            };
            let text = list_item
                .item()
                .and_then(|object| object.downcast::<gtk::StringObject>().ok())
                .map(|object| object.string().to_string())
                .unwrap_or_default();
            label.set_label(&text);
        });

        let list = gtk::ListView::new(Some(selection), Some(factory));
        list.add_css_class("hexlist");
        self.hex_scroller.set_child(Some(&list));

        // 滚动时更新状态栏（行 / 偏移）
        let weak = Rc::downgrade(self);
        self.hex_scroller
            .vadjustment()
            .connect_value_changed(move |adjustment| {
                if let Some(page) = weak.upgrade() {
                    page.update_hex_status(adjustment);
                }
            });

        *self.hex_list.borrow_mut() = Some(list);
        *self.hex_model.borrow_mut() = Some(model);
        self.stack.set_visible_child_name("hex");
        self.view.set_editable(false);
        self.view.remove_css_class("hexview");
        self.buffer.set_modified(false);

        let why = match reason {
            Some(reason) => reason.label().to_string(),
            None => "你指定了 --hex".to_string(),
        };
        self.show_banner(&format!(
            "以十六进制查看（只读）：{why} · Ctrl+F 找字节，Ctrl+L 跳偏移",
        ));
        self.update_hex_status(&self.hex_scroller.vadjustment());
    }

    /// hex 页状态栏：行号 / 偏移 / 大小。
    fn update_hex_status(&self, adjustment: &gtk::Adjustment) {
        // 滚动条的位置只能**估算**行号（upper / 行数 不是精确行高），
        // 而跳偏移时我们有精确行号；所以刚跳完的那一次回调直接吞掉。
        if self.hex_suppress_scroll.replace(false) {
            return;
        }
        let (len, path) = {
            let state = self.state.borrow();
            (state.len, state.path.clone())
        };
        let rows = hex::total_rows(len);
        let upper = adjustment.upper();
        let row = if upper > 0.0 && rows > 0 {
            ((adjustment.value() / upper) * rows as f64).floor() as u64
        } else {
            0
        }
        .min(rows.saturating_sub(1));
        let path = path
            .map(|path| path.display().to_string())
            .unwrap_or_default();
        self.status.set_label(&format!(
            "十六进制（只读） · 行 {}/{rows} · 偏移 0x{:0width$x} · {} · {path}",
            row + 1,
            hex::row_offset(row),
            human_size(len),
            width = hex::offset_width(len),
        ));
    }

    /// 跳到某个字节偏移（hex 页的 Ctrl+G 与查找都走这里）。
    pub fn jump_to_offset(&self, offset: u64) {
        let row = hex::row_of_offset(offset);
        let Some(list) = self.hex_list.borrow().clone() else {
            return;
        };
        let row = row.min(u32::MAX as u64) as u32;
        self.hex_suppress_scroll.set(true);
        list.scroll_to(row, gtk::ListScrollFlags::NONE, None);
        if let Some(selection) = list
            .model()
            .and_then(|model| model.downcast::<gtk::SingleSelection>().ok())
        {
            selection.set_selected(row);
        }
        self.set_status(&format!(
            "跳到 0x{offset:0width$x}（第 {} 行）",
            hex::row_of_offset(offset) + 1,
            width = hex::offset_width(self.state.borrow().len)
        ));
    }

    /// hex 页的查找：扫全文件，跳到第一个命中。
    fn hex_find(&self) {
        let needle = self.search_entry.text().to_string();
        if needle.is_empty() {
            return;
        }
        let Some(path) = self.path() else { return };
        match hex::find_all(&path, needle.as_bytes(), MAX_HEX_HITS) {
            Ok(hits) => {
                let count = hits.len();
                let label = if count >= MAX_HEX_HITS {
                    format!("≥{count} 处")
                } else if count == 0 {
                    "没找到".to_string()
                } else {
                    format!("{count} 处")
                };
                self.match_label.set_label(&label);
                if let Some(offset) = hits.first() {
                    self.jump_to_offset(*offset);
                }
            }
            Err(error) => self.set_status(&format!("hex 查找失败：{error}")),
        }
    }

    /// 保存成功后：更新路径、身份戳、脏标记与状态栏。
    pub fn after_save(&self, path: &Path) {
        {
            let mut state = self.state.borrow_mut();
            state.path = Some(path.to_path_buf());
            state.stamp = Stamp::of(path).ok();
            state.hex = false;
            state.read_only = false;
            // 保存后文件就是我们写的那份（编码/换行已经是我们选的），提示可以收了
            state.non_utf8 = false;
            // 保存过的编码/换行现在是"文件的事实"，覆盖继续保留即可
            state.newline = None;
        }
        self.file.set_location(Some(&gio::File::for_path(path)));
        self.buffer.set_modified(false);
        self.hide_banner();
        self.view.set_editable(true);
        if let Some(name) = path.file_name() {
            guess_language(&self.buffer, &name.to_string_lossy());
        }
        self.refresh_status();
        self.refresh_label();
    }

    fn fail(&self, message: &str) {
        self.status.set_label(message);
        tracing::warn!("{message}");
        let dialog = gtk::AlertDialog::builder()
            .message("mojia-text")
            .detail(message)
            .build();
        dialog.show(Some(&nearest_window(&self.root)));
    }
}

/// 查找计数的措辞。
mod match_counts {
    pub fn describe(count: i32) -> String {
        match count {
            n if n < 0 => String::new(),
            0 => "没找到".to_string(),
            n => format!("{n} 处"),
        }
    }
}
use match_counts::describe as describe_match_count;

/// 从控件往上找窗口（对话框的 parent）。
fn nearest_window(widget: &impl IsA<gtk::Widget>) -> gtk::Window {
    widget
        .as_ref()
        .root()
        .and_then(|root| root.downcast::<gtk::Window>().ok())
        .unwrap_or_else(gtk::Window::new)
}

/// 只读文件头（够嗅探就行）。
fn read_head(path: &Path, len: u64) -> Vec<u8> {
    read_prefix(path, len.min(SNIFF_LEN as u64)).unwrap_or_else(|error| {
        tracing::warn!(path = %path.display(), %error, "读文件头失败，按文本处理");
        Vec::new()
    })
}

fn read_prefix(path: &Path, limit: u64) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let file = std::fs::File::open(path)?;
    let mut bytes = Vec::with_capacity(limit as usize);
    file.take(limit).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// 按文件名猜语言（高亮）。`GtkSourceLanguageManager` 自带这份表。
pub fn guess_language(buffer: &sourceview5::Buffer, filename: &str) {
    let manager = sourceview5::LanguageManager::new();
    if let Some(language) = manager.guess_language(Some(filename), None) {
        buffer.set_language(Some(&language));
    }
}

/// 人读的大小（十进制单位，与 mojia-image-core 一致）。
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::human_size;
    use super::match_counts;

    #[test]
    fn human_size_reads_like_a_file_manager() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(999), "999 B");
        assert_eq!(human_size(1000), "1.0 KB");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(human_size(32 * 1024 * 1024), "33.6 MB");
    }

    #[test]
    fn match_count_wording() {
        assert_eq!(match_counts::describe(-1), "", "还没算出来时不显示");
        assert_eq!(match_counts::describe(0), "没找到");
        assert_eq!(match_counts::describe(7), "7 处");
    }
}
