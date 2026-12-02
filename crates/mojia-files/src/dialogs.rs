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

/// 属性窗口（名称/类型/大小/位置/修改时间/权限/属主）。
///
/// 目录的大小要递归统计，所以先显示"计算中…"，算完再更新（可关闭，不算完也没关系）。
pub fn properties_window(
    parent: &impl IsA<gtk::Window>,
    dialogs: &Dialogs,
    details: mojia_files_core::ops::inspect::ItemDetails,
) -> Rc<gtk::Window> {
    let body = gtk::Box::new(gtk::Orientation::Vertical, 6);
    body.set_margin_top(12);
    body.set_margin_bottom(12);
    body.set_margin_start(16);
    body.set_margin_end(16);

    let add_row = |label: &str, value: &str| -> gtk::Label {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let key = gtk::Label::new(Some(label));
        key.set_xalign(0.0);
        key.add_css_class("dim-label");
        key.set_width_chars(8);
        let text = gtk::Label::new(Some(value));
        text.set_xalign(0.0);
        text.set_selectable(true);
        text.set_hexpand(true);
        text.set_wrap(true);
        row.append(&key);
        row.append(&text);
        body.append(&row);
        text
    };

    add_row("名称", &details.name);
    add_row("类型", &details.type_label);
    let size_label = match details.size {
        Some(bytes) => Some(add_row(
            "大小",
            &mojia_files_core::format::size_text(Some(bytes)),
        )),
        None => Some(add_row("大小", "计算中…")),
    };
    add_row("位置", &details.uri);
    if let Some(target) = &details.symlink_target {
        add_row("链接到", target);
    }
    if let Some(modified) = details.modified {
        let now = glib::DateTime::now_local()
            .map(|now| now.to_unix())
            .unwrap_or_default();
        add_row(
            "修改时间",
            &mojia_files_core::format::modified_text(Some(modified), now),
        );
    }
    if let Some(permissions) = &details.permissions {
        add_row("权限", permissions);
    }
    if let Some(owner) = &details.owner {
        add_row("属主", owner);
    }

    let header = gtk::HeaderBar::new();
    let close = gtk::Button::with_label("关闭");
    header.pack_end(&close);
    let title = gtk::Label::new(Some("属性"));
    title.add_css_class("title-4");
    header.set_title_widget(Some(&title));

    let window = gtk::Window::builder()
        .transient_for(parent)
        .modal(false)
        .default_width(460)
        .title("属性")
        .child(&body)
        .build();
    window.set_titlebar(Some(&header));
    dialogs.borrow_mut().push(window.clone());
    {
        let dialogs = dialogs.clone();
        let weak = window.downgrade();
        window.connect_close_request(move |_| {
            if let Some(window) = weak.upgrade() {
                dialogs
                    .borrow_mut()
                    .retain(|candidate| candidate != &window);
            }
            glib::Propagation::Proceed
        });
    }
    {
        let window = window.clone();
        close.connect_clicked(move |_| window.close());
    }

    // 目录大小：异步算，窗口关了就把回调丢掉。
    if details.size.is_none() {
        if let Some(size_label) = size_label {
            let weak = window.downgrade();
            glib::spawn_future_local(async move {
                let token = mojia_files_core::ops::transfer::TransferToken::new();
                let ok =
                    mojia_files_core::ops::inspect::folder_size(details.uri.clone(), token).await;
                let Some(_window) = weak.upgrade() else {
                    return;
                };
                let text = match ok {
                    Ok(size) => {
                        let mut text = size.describe();
                        if size.incomplete {
                            text.push_str("（不完整）");
                        }
                        text
                    }
                    Err(error) => format!("计算失败：{error}"),
                };
                size_label.set_text(&text);
            });
        }
    }

    window.present();
    Rc::new(window)
}

/// 批量重命名：模板 + 实时预览 + 应用。
pub fn batch_rename_window(
    parent: &impl IsA<gtk::Window>,
    dialogs: &Dialogs,
    sources: Vec<String>,
    on_apply: impl Fn(mojia_files_core::ops::batch_rename::RenamePlan) + 'static,
) -> Rc<gtk::Window> {
    use mojia_files_core::ops::batch_rename;

    let body = gtk::Box::new(gtk::Orientation::Vertical, 10);
    body.set_margin_top(12);
    body.set_margin_bottom(12);
    body.set_margin_start(12);
    body.set_margin_end(12);

    let hint = gtk::Label::new(Some("模板：`#` 序号，`{name}` 原名，`{ext}` 扩展名"));
    hint.set_xalign(0.0);
    hint.add_css_class("dim-label");
    let entry = gtk::Entry::new();
    entry.set_text("note-#");
    entry.set_hexpand(true);
    let preview = gtk::Label::new(None);
    preview.set_xalign(0.0);
    preview.set_wrap(true);
    preview.set_lines(8);
    preview.add_css_class("dim-label");
    body.append(&hint);
    body.append(&entry);
    body.append(&preview);

    let header = gtk::HeaderBar::new();
    let cancel = gtk::Button::with_label("取消");
    let apply = gtk::Button::with_label("重命名");
    apply.add_css_class("suggested-action");
    header.pack_start(&cancel);
    header.pack_end(&apply);
    let title = gtk::Label::new(Some("批量重命名"));
    title.add_css_class("title-4");
    header.set_title_widget(Some(&title));

    let window = gtk::Window::builder()
        .transient_for(parent)
        .modal(true)
        .default_width(520)
        .title("批量重命名")
        .child(&body)
        .build();
    window.set_titlebar(Some(&header));
    dialogs.borrow_mut().push(window.clone());
    {
        let dialogs = dialogs.clone();
        let weak = window.downgrade();
        window.connect_close_request(move |_| {
            if let Some(window) = weak.upgrade() {
                dialogs
                    .borrow_mut()
                    .retain(|candidate| candidate != &window);
            }
            glib::Propagation::Proceed
        });
    }

    let plan = std::rc::Rc::new(std::cell::RefCell::new(None));
    let refresh: std::rc::Rc<dyn Fn()> = {
        let entry = entry.clone();
        let preview = preview.clone();
        let apply = apply.clone();
        let sources = sources.clone();
        let plan_for_refresh = plan.clone();
        std::rc::Rc::new(move || {
            let template = entry.text().to_string();
            match batch_rename::plan(&sources, &template) {
                Ok(plan) => {
                    let lines: Vec<String> = plan
                        .preview()
                        .iter()
                        .take(8)
                        .map(|(from, to)| format!("{from}  →  {to}"))
                        .collect();
                    let extra = if plan.preview().len() > 8 { "…" } else { "" };
                    preview.set_text(&format!("{}\n{extra}", lines.join("\n")));
                    preview.remove_css_class("error");
                    apply.set_sensitive(true);
                    *plan_for_refresh.borrow_mut() = Some(plan);
                }
                Err(error) => {
                    preview.set_text(&error.message);
                    preview.add_css_class("error");
                    apply.set_sensitive(false);
                    *plan_for_refresh.borrow_mut() = None;
                }
            }
        })
    };
    {
        let refresh = refresh.clone();
        entry.connect_changed(move |_| refresh());
    }
    refresh();

    {
        let window = window.clone();
        cancel.connect_clicked(move |_| window.close());
    }
    {
        let window = window.clone();
        apply.connect_clicked(move |_| {
            let Some(plan) = plan.borrow_mut().take() else {
                return;
            };
            on_apply(plan);
            window.close();
        });
    }

    window.present();
    entry.grab_focus();
    entry.select_region(0, -1);
    Rc::new(window)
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
