//! 终端上方的查找条（`Ctrl+Shift+F`）。
//!
//! VTE 的正则搜索接口有两个硬要求（见 `docs/19-terminal-plan.md` §7.2）：
//! `Regex::for_search()` + 标志位必须含 `PCRE2_MULTILINE`；用户输入按字面量转义。

use gtk::prelude::*;
use mojia_terminal_core::search;
use vte4::prelude::*;

/// 查找条：一个 Revealer（由页面负责放进布局）+ 逻辑
pub struct SearchBar {
    pub revealer: gtk::Revealer,
    bar: Bar,
}

/// 内部的纯 GObject 句柄：GTK 回调里 clone 它就行（`SearchBar` 本身不是 GObject）
#[derive(Clone)]
struct Bar {
    entry: gtk::SearchEntry,
    match_case: gtk::ToggleButton,
    term: vte4::Terminal,
}

impl SearchBar {
    pub fn new(term: &vte4::Terminal) -> Self {
        let entry = gtk::SearchEntry::new();
        entry.set_placeholder_text(Some("在终端里查找…"));
        entry.set_hexpand(true);

        let prev = gtk::Button::from_icon_name("go-up-symbolic");
        prev.set_tooltip_text(Some("上一个"));
        let next = gtk::Button::from_icon_name("go-down-symbolic");
        next.set_tooltip_text(Some("下一个"));
        let match_case = gtk::ToggleButton::with_label("Aa");
        match_case.set_tooltip_text(Some("区分大小写"));
        let close = gtk::Button::from_icon_name("window-close-symbolic");
        close.set_tooltip_text(Some("关闭查找（Esc）"));

        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row.add_css_class("search-bar");
        row.append(&entry);
        row.append(&prev);
        row.append(&next);
        row.append(&match_case);
        row.append(&close);

        let revealer = gtk::Revealer::new();
        revealer.set_transition_type(gtk::RevealerTransitionType::SlideDown);
        revealer.set_reveal_child(false);
        revealer.set_child(Some(&row));

        // 滚动到底后回到顶部继续找
        term.search_set_wrap_around(true);

        let bar = Bar {
            entry: entry.clone(),
            match_case: match_case.clone(),
            term: term.clone(),
        };

        {
            let bar = bar.clone();
            entry.connect_search_changed(move |_| bar.refresh());
        }
        {
            let bar = bar.clone();
            entry.connect_activate(move |_| bar.next_match());
        }
        {
            // Esc：收起查找条并把正则清掉
            let bar = bar.clone();
            let revealer = revealer.clone();
            entry.connect_stop_search(move |_| bar.close(&revealer));
        }
        {
            let bar = bar.clone();
            entry.connect_search_changed(move |_| bar.refresh());
        }
        {
            let bar = bar.clone();
            match_case.connect_toggled(move |_| bar.refresh());
        }
        {
            let bar = bar.clone();
            next.connect_clicked(move |_| bar.next_match());
        }
        {
            let bar = bar.clone();
            prev.connect_clicked(move |_| bar.previous_match());
        }
        {
            let bar = bar.clone();
            let revealer_cb = revealer.clone();
            close.connect_clicked(move |_| bar.close(&revealer_cb));
        }

        Self { revealer, bar }
    }

    pub fn open(&self) {
        self.bar.open(&self.revealer);
    }

    pub fn close(&self) {
        self.bar.close(&self.revealer);
    }

    pub fn toggle(&self) {
        if self.revealer.reveals_child() {
            self.close();
        } else {
            self.open();
        }
    }
}

impl Bar {
    fn open(&self, revealer: &gtk::Revealer) {
        revealer.set_reveal_child(true);
        self.entry.grab_focus();
        self.entry.select_region(0, -1);
        if !self.entry.text().is_empty() {
            self.refresh();
        }
    }

    fn close(&self, revealer: &gtk::Revealer) {
        self.term.search_set_regex(None, 0);
        revealer.set_reveal_child(false);
        self.term.grab_focus();
    }

    /// 文字或「区分大小写」变了：重新编译正则并跳到第一个匹配
    fn refresh(&self) {
        let text = self.entry.text();
        if text.is_empty() {
            self.term.search_set_regex(None, 0);
            return;
        }
        let pattern = search::literal_pattern(text.as_str());
        let flags = search::flags(self.match_case.is_active());
        match vte4::Regex::for_search(&pattern, flags) {
            Ok(regex) => {
                self.term.search_set_regex(Some(&regex), 0);
                self.term.search_find_next();
            }
            Err(err) => tracing::debug!(%err, pattern, "搜索正则编译失败"),
        }
    }

    fn next_match(&self) {
        if !self.entry.text().is_empty() {
            self.term.search_find_next();
        }
    }

    fn previous_match(&self) {
        if !self.entry.text().is_empty() {
            self.term.search_find_previous();
        }
    }
}
