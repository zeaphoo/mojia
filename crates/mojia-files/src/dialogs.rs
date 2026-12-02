//! 对话框：文本输入（重命名 / 新建文件夹）与二次确认（删除 / 清空回收站）。
//!
//! 不用 `GtkFileDialog`，也不需要 `gio` 的文件系统 API：
//! 输入框是自建的小窗口，确认框用 `GtkAlertDialog`（GTK 4.10+ 的 presenter 对象）。

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;

/// 活着的对话框（窗口关闭时把自己从列表里摘掉，避免删掉别人的强引用）。
pub type Dialogs = Rc<RefCell<Vec<gtk::Window>>>;

/// 建一个空的对话框列表。
pub fn dialogs() -> Dialogs {
    Rc::new(RefCell::new(Vec::new()))
}

/// 单行输入对话框；`on_accept` 拿到去掉首尾空白的文本。
///
/// 返回值握住对话框的强引用，窗口自己也会在关闭时移除。
pub fn text_dialog(
    parent: &impl IsA<gtk::Window>,
    dialogs: &Dialogs,
    title: &str,
    initial: &str,
    action: &str,
    on_accept: impl Fn(String) + 'static,
) -> Rc<gtk::Window> {
    let entry = gtk::Entry::new();
    entry.set_text(initial);
    entry.select_region(0, -1);
    entry.set_margin_top(12);
    entry.set_margin_bottom(12);
    entry.set_margin_start(12);
    entry.set_margin_end(12);

    let header = gtk::HeaderBar::new();
    let cancel = gtk::Button::with_label("取消");
    let confirm = gtk::Button::with_label(action);
    confirm.add_css_class("suggested-action");
    let title_label = gtk::Label::new(Some(title));
    title_label.add_css_class("title-4");
    header.set_title_widget(Some(&title_label));
    header.pack_start(&cancel);
    header.pack_end(&confirm);

    let dialog = gtk::Window::builder()
        .transient_for(parent)
        .modal(true)
        .default_width(420)
        .title(title)
        .child(&entry)
        .build();
    dialog.set_titlebar(Some(&header));

    let handle = Rc::new(dialog.clone());
    dialogs.borrow_mut().push(dialog.clone());

    let accept: Rc<dyn Fn()> = {
        let entry = entry.clone();
        let dialog = dialog.clone();
        let on_accept = RefCell::new(Some(on_accept));
        Rc::new(move || {
            let text = entry.text().to_string();
            let text = text.trim().to_string();
            if text.is_empty() {
                entry.add_css_class("error");
                return;
            }
            if let Some(callback) = on_accept.borrow_mut().take() {
                callback(text);
            }
            dialog.close();
        })
    };

    {
        let accept = accept.clone();
        confirm.connect_clicked(move |_| accept());
    }
    {
        let accept = accept.clone();
        entry.connect_activate(move |_| accept());
    }
    {
        let dialog = dialog.clone();
        cancel.connect_clicked(move |_| dialog.close());
    }

    // 关闭时从列表里摘掉（约定：对话框窗口只有这一个地方持有强引用）。
    let list = dialogs.clone();
    let weak = dialog.downgrade();
    dialog.connect_close_request(move |_| {
        if let Some(dialog) = weak.upgrade() {
            list.borrow_mut().retain(|candidate| candidate != &dialog);
        }
        glib::Propagation::Proceed
    });

    dialog.present();
    entry.grab_focus();
    handle
}

/// 冲突对话框：目标处已有同名文件时问"怎么办"。
///
/// 三个选项对应 `core` 的 `ConflictPolicy`；`全部应用` 的语义就是"这一次选择对
/// 本批所有冲突都生效"（队列是串行的，逐条问会把界面拖成弹窗地狱）。
pub fn choose_conflict(
    parent: &impl IsA<gtk::Window>,
    count: usize,
    examples: &str,
    on_choice: impl Fn(mojia_files_core::ops::transfer::ConflictPolicy) + 'static,
) {
    use mojia_files_core::ops::transfer::ConflictPolicy;
    let dialog = gtk::AlertDialog::builder()
        .message(format!("有 {count} 个同名文件"))
        .detail(format!(
            "{examples}\n\n选「重命名」最安全：新文件会变成 name (1).ext。"
        ))
        .buttons(["取消", "跳过", "替换", "重命名"])
        .cancel_button(0)
        .default_button(3)
        .modal(true)
        .build();
    let choice = RefCell::new(Some(on_choice));
    dialog.choose(Some(parent), gtk::gio::Cancellable::NONE, move |result| {
        let policy = match result {
            Ok(1) => Some(ConflictPolicy::Skip),
            Ok(2) => Some(ConflictPolicy::Replace),
            Ok(3) => Some(ConflictPolicy::Rename),
            _ => None,
        };
        let Some(policy) = policy else { return };
        if let Some(callback) = choice.borrow_mut().take() {
            callback(policy);
        }
    });
}

/// 二次确认；用户点了确认才执行 `on_accept`。
pub fn confirm(
    parent: &impl IsA<gtk::Window>,
    message: &str,
    detail: &str,
    accept_label: &str,
    on_accept: impl Fn() + 'static,
) {
    let dialog = gtk::AlertDialog::builder()
        .message(message)
        .detail(detail)
        .buttons(["取消", accept_label])
        .cancel_button(0)
        .default_button(0)
        .modal(true)
        .build();
    let accept = RefCell::new(Some(on_accept));
    dialog.choose(Some(parent), gtk::gio::Cancellable::NONE, move |result| {
        if let Ok(1) = result {
            if let Some(callback) = accept.borrow_mut().take() {
                callback();
            }
        }
    });
}
