//! 小弹窗：权限询问、证书错误、导入导出结果。
//!
//! 自己搭（不用 `GtkDialog`，它在 GTK4 里已废弃）：宿主窗口 + 一个模态子窗口 +
//! 两个按钮。带"记住"勾选框时返回用户的选择，回调里做真正的动作。

use gtk::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choice {
    pub accepted: bool,
    /// 只有 `remember = true` 时才有意义
    pub remember: bool,
}

/// 问一个"是/否"（可选"记住"）。`on_choice` 在窗口关闭后调用。
pub fn ask(
    parent: &impl IsA<gtk::Window>,
    title: &str,
    body: &str,
    accept_label: &str,
    cancel_label: Option<&str>,
    remember: Option<&str>,
    on_choice: impl Fn(Choice) + 'static,
) {
    let window = gtk::Window::builder()
        .title(title)
        .transient_for(parent)
        .modal(true)
        .resizable(false)
        .default_width(460)
        .build();
    window.add_css_class("prompt-window");

    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.set_margin_top(16);
    content.set_margin_bottom(16);
    content.set_margin_start(16);
    content.set_margin_end(16);

    let heading = gtk::Label::new(Some(title));
    heading.set_xalign(0.0);
    heading.add_css_class("prompt-title");
    content.append(&heading);

    let message = gtk::Label::new(Some(body));
    message.set_xalign(0.0);
    message.set_wrap(true);
    message.set_max_width_chars(60);
    message.add_css_class("prompt-body");
    content.append(&message);

    let remember_check = remember.map(|label| {
        let check = gtk::CheckButton::with_label(label);
        check.set_active(false);
        content.append(&check);
        check
    });

    let on_choice = std::rc::Rc::new(std::cell::RefCell::new(Some(on_choice)));

    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);
    if let Some(cancel_label) = cancel_label {
        let cancel = gtk::Button::with_label(cancel_label);
        {
            let window = window.clone();
            let on_choice = on_choice.clone();
            cancel.connect_clicked(move |_| {
                window.close();
                if let Some(callback) = on_choice.borrow_mut().take() {
                    callback(Choice {
                        accepted: false,
                        remember: false,
                    });
                }
            });
        }
        buttons.append(&cancel);
    }
    let accept = gtk::Button::with_label(accept_label);
    accept.add_css_class("suggested-action");
    {
        let window = window.clone();
        let remember_check = remember_check.clone();
        let on_choice = on_choice.clone();
        accept.connect_clicked(move |_| {
            let remember = remember_check
                .as_ref()
                .map(|check| check.is_active())
                .unwrap_or(false);
            window.close();
            if let Some(callback) = on_choice.borrow_mut().take() {
                callback(Choice {
                    accepted: true,
                    remember,
                });
            }
        });
    }
    buttons.append(&accept);
    content.append(&buttons);

    window.set_child(Some(&content));
    window.present();
}

/// 只显示一段信息（导入结果之类）
pub fn info(parent: &impl IsA<gtk::Window>, title: &str, body: &str) {
    ask(parent, title, body, "好", None, None, |_| {});
}
