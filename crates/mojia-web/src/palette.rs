//! 命令面板（F2）：搜命令 → 回车执行。
//!
//! 命令表来自 `mojia-web-core::command`（键盘、面板、手势共用一张表），
//! 执行统一走 `WebWindow::run_command`，所以这里不需要知道任何命令的细节。

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use gtk::prelude::*;
use mojia_web_core::command::{self, Command};

use crate::window::WebWindow;

pub struct Palette {
    popover: gtk::Popover,
    entry: gtk::Entry,
    list: gtk::ListBox,
    hits: RefCell<Vec<&'static str>>,
    window: Weak<WebWindow>,
}

impl Palette {
    pub fn new(parent: &impl IsA<gtk::Widget>, window: &Rc<WebWindow>) -> Rc<Self> {
        let entry = gtk::Entry::builder()
            .placeholder_text("输入命令…（Enter 执行，Esc 关闭）")
            .build();
        entry.add_css_class("palette-entry");

        let list = gtk::ListBox::new();
        list.add_css_class("palette-list");
        list.set_selection_mode(gtk::SelectionMode::Single);

        let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
        content.add_css_class("palette");
        content.append(&entry);
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(360)
            .build();
        scroller.set_child(Some(&list));
        content.append(&scroller);

        let popover = gtk::Popover::new();
        popover.set_child(Some(&content));
        popover.set_parent(parent);
        popover.set_has_arrow(true);
        popover.set_width_request(460);

        let this = Rc::new(Self {
            popover,
            entry,
            list,
            hits: RefCell::new(Vec::new()),
            window: Rc::downgrade(window),
        });

        {
            let this2 = this.clone();
            let entry = this.entry.clone();
            entry.connect_changed(move |_| this2.refill());
        }
        {
            let this2 = this.clone();
            let entry = this.entry.clone();
            entry.connect_activate(move |_| this2.run_selected());
        }
        {
            let this2 = this.clone();
            let list = this.list.clone();
            list.connect_row_activated(move |_, row| this2.run_row(row.index() as usize));
        }
        // Up/Down/Esc
        let keys = gtk::EventControllerKey::new();
        {
            let this2 = this.clone();
            keys.connect_key_pressed(move |_, keyval, _, _| match keyval {
                gtk::gdk::Key::Escape => {
                    this2.popover.popdown();
                    glib::Propagation::Stop
                }
                gtk::gdk::Key::Down => {
                    this2.move_selection(1);
                    glib::Propagation::Stop
                }
                gtk::gdk::Key::Up => {
                    this2.move_selection(-1);
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            });
        }
        this.entry.add_controller(keys);

        this
    }

    pub fn show(self: &Rc<Self>) {
        self.entry.set_text("");
        self.refill();
        self.popover.popup();
        // popover 刚 popup 时还没 map，立刻 grab_focus 会被忽略 —— 等一次 idle 再抢
        let entry = self.entry.clone();
        glib::idle_add_local_once(move || {
            entry.grab_focus();
            entry.select_region(0, -1);
        });
        tracing::debug!("palette 打开（{} 条命令）", self.hits.borrow().len());
    }

    pub fn is_visible(&self) -> bool {
        self.popover.is_visible()
    }

    pub fn popdown(&self) {
        self.popover.popdown();
    }

    fn refill(&self) {
        while let Some(row) = self.list.row_at_index(0) {
            self.list.remove(&row);
        }
        self.hits.borrow_mut().clear();

        let matches = command::search(&self.entry.text());
        for command in matches {
            self.list.append(&command_row(command));
            self.hits.borrow_mut().push(command.id);
        }
        if let Some(first) = self.list.row_at_index(0) {
            self.list.select_row(Some(&first));
        }
    }

    fn move_selection(&self, delta: i32) {
        let count = self.hits.borrow().len() as i32;
        if count == 0 {
            return;
        }
        let current = self
            .list
            .selected_row()
            .map(|row| row.index())
            .unwrap_or(0);
        let next = (current + delta).rem_euclid(count);
        if let Some(row) = self.list.row_at_index(next) {
            self.list.select_row(Some(&row));
        }
    }

    fn run_selected(&self) {
        let index = self
            .list
            .selected_row()
            .map(|row| row.index() as usize)
            .unwrap_or(0);
        self.run_row(index);
    }

    fn run_row(&self, index: usize) {
        let Some(&id) = self.hits.borrow().get(index) else {
            return;
        };
        self.popover.popdown();
        if let Some(window) = self.window.upgrade() {
            window.run_command(id);
        }
    }
}

fn command_row(command: &'static Command) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    line.set_margin_top(5);
    line.set_margin_bottom(5);

    let title = gtk::Label::new(Some(command.title));
    title.set_xalign(0.0);
    title.set_hexpand(true);
    line.append(&title);

    if let Some(spec) = command.key {
        if let Ok(chord) = command::parse(spec) {
            let key = gtk::Label::new(Some(&chord.to_string()));
            key.add_css_class("palette-key");
            line.append(&key);
        }
    }

    let id = gtk::Label::new(Some(command.id));
    id.add_css_class("palette-id");
    line.append(&id);

    row.set_child(Some(&line));
    row
}
