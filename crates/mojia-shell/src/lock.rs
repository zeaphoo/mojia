//! 锁屏界面（头像 + 用户名 + 密码框 + PAM 校验）。
//!
//! ## 职责划分
//!
//! **合成器是锁定的权威**（`Mojia.locked`）：锁定后它只渲染这一个组件，
//! 并且屏蔽所有合成器快捷键和"点哪聚焦哪"。这里只负责画界面、收密码、
//! 调 PAM，认证通过后通过控制面请求解锁。锁屏进程挂了 → 合成器保持锁定 +
//! 黑屏，不会露出下面的窗口。
//!
//! ## 为什么 UI 只在收到 `Lock { locked }` 时显隐
//!
//! 认证成功 ≠ 解锁成功。PAM 通过后我们发 `Request::Unlock`，等合成器回
//! `Lock { locked: false }` 才收起界面 —— 这样"界面还在但实际已解锁"或
//! 反过来的错位窗口都只有一帧。

use std::rc::Rc;

use gtk::prelude::*;
use tracing::{info, warn};

use crate::client::{Client, Request};

pub struct LockScreen {
    window: gtk::Window,
    clock: gtk::Label,
    prompt: gtk::PasswordEntry,
    status: gtk::Label,
    unlock_button: gtk::Button,
    client: Client,
    busy: std::cell::Cell<bool>,
    user: String,
}

impl LockScreen {
    pub fn new(app: &gtk::Application, client: Client) -> Rc<Self> {
        let window = crate::surface::role_window(app, crate::surface::Role::Lock, "mojia-lock");

        let user = std::env::var("USER")
            .unwrap_or_else(|_| glib::user_name().to_string_lossy().into_owned());

        // ---- 布局：垂直居中 ----
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.set_valign(gtk::Align::Center);
        root.set_halign(gtk::Align::Center);

        let panel = gtk::Box::new(gtk::Orientation::Vertical, 14);
        panel.add_css_class("lock-panel");
        panel.set_halign(gtk::Align::Center);

        // 头像：圆形底色 + 符号图标。
        // 用一个固定 104x104 的 Box 当底色、圆角用 px（不是 50%）——
        // 直接在 Image 上用 `border-radius: 50%` 会跟着内边距变成**椭圆**。
        let avatar = gtk::Image::from_icon_name("avatar-default-symbolic");
        avatar.set_pixel_size(72);
        avatar.set_halign(gtk::Align::Center);
        avatar.set_valign(gtk::Align::Center);
        let avatar_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        avatar_box.add_css_class("lock-avatar");
        avatar_box.set_size_request(104, 104);
        avatar_box.set_halign(gtk::Align::Center);
        avatar_box.append(&avatar);
        panel.append(&avatar_box);

        // 时间（GNOME 的锁屏是大号时钟，这里先给个够用的）
        let clock = gtk::Label::new(None);
        clock.add_css_class("lock-clock");
        panel.append(&clock);

        let name = gtk::Label::new(Some(&user));
        name.add_css_class("lock-user");
        panel.append(&name);

        let prompt = gtk::PasswordEntry::builder()
            .placeholder_text("密码")
            .show_peek_icon(true)
            .width_chars(24)
            .build();
        prompt.add_css_class("lock-prompt");
        panel.append(&prompt);

        let status = gtk::Label::new(None);
        status.add_css_class("lock-status");
        status.set_visible(false);
        panel.append(&status);

        let unlock_button = gtk::Button::with_label("解锁");
        unlock_button.add_css_class("lock-unlock");
        panel.append(&unlock_button);

        root.append(&panel);
        window.set_child(Some(&root));

        let screen = Rc::new(LockScreen {
            window,
            clock,
            prompt,
            status,
            unlock_button,
            client,
            busy: std::cell::Cell::new(false),
            user,
        });

        // 窗口真正映射出来之后再抓焦点：
        // `present()` 是异步的，立刻 grab_focus 可能作用在还没映射的控件上而失效。
        {
            let prompt = screen.prompt.clone();
            screen.window.connect_map(move |_| {
                prompt.grab_focus();
            });
        }

        // 回车 = 解锁（PasswordEntry 的 activate 信号）
        let submit = Rc::clone(&screen);
        screen.prompt.connect_activate(move |_| submit.try_unlock());

        let submit = Rc::clone(&screen);
        screen
            .unlock_button
            .connect_clicked(move |_| submit.try_unlock());

        // 时钟每秒走一次（锁屏起来时才需要，但一直挂着也无所谓：不可见时不重绘）
        let tick = Rc::clone(&screen);
        crate::timers::forever(std::time::Duration::from_secs(1), move || {
            if tick.window.is_visible() {
                tick.update_clock();
            }
            glib::ControlFlow::Continue
        });

        screen
    }

    /// 合成器通知的锁定状态变化
    pub fn set_locked(&self, locked: bool) {
        info!(locked, "锁屏界面切换");
        if locked {
            self.busy.set(false);
            self.prompt.set_text("");
            self.prompt.set_sensitive(true);
            self.unlock_button.set_sensitive(true);
            self.status.set_visible(false);
            self.update_clock();
            self.window.present();
            // 焦点必须落在密码框：锁屏期间焦点由合成器转给这个表面
            self.prompt.grab_focus();
        } else {
            self.window.set_visible(false);
        }
    }

    fn update_clock(&self) {
        let now = glib::DateTime::now_local().ok();
        let text = now
            .and_then(|dt| dt.format("%H:%M").ok())
            .map(|s| s.to_string())
            .unwrap_or_default();
        self.clock.set_text(&text);
    }

    /// 提交密码：PAM 在独立线程里跑，结果回抛主线程
    fn try_unlock(self: &Rc<Self>) {
        if self.busy.get() {
            return;
        }
        let password = self.prompt.text().to_string();
        if password.is_empty() {
            self.set_status("请输入密码", true);
            return;
        }

        self.busy.set(true);
        self.prompt.set_sensitive(false);
        self.unlock_button.set_sensitive(false);
        self.set_status("验证中…", false);

        let user = self.user.clone();
        let (sender, receiver) = async_channel::bounded(1);
        std::thread::Builder::new()
            .name("mojia-pam".into())
            .spawn(move || {
                let result = crate::pam::authenticate(&user, &password);
                let _ = sender.send_blocking(result);
            })
            .ok();

        let this = Rc::clone(self);
        glib::spawn_future_local(async move {
            let Ok(result) = receiver.recv().await else {
                return;
            };
            this.busy.set(false);
            match result {
                Ok(()) => {
                    info!("PAM 认证通过，请求解锁");
                    this.set_status("", false);
                    // 真正的解锁由合成器完成：它会回 Lock{locked:false}，界面那时才收起
                    this.client.request(&Request::Unlock);
                    this.prompt.set_text("");
                }
                Err(err) => {
                    warn!(code = err.code, message = %err.message, "PAM 认证失败");
                    let text = if err.is_wrong_password() {
                        "密码错误，请再试一次".to_string()
                    } else {
                        err.message
                    };
                    this.prompt.set_text("");
                    this.set_status(&text, true);
                    this.prompt.set_sensitive(true);
                    this.unlock_button.set_sensitive(true);
                    this.prompt.grab_focus();
                }
            }
        });
    }

    fn set_status(&self, text: &str, is_error: bool) {
        if text.is_empty() {
            self.status.set_visible(false);
            return;
        }
        self.status.set_text(text);
        self.status.set_visible(true);
        if is_error {
            self.status.add_css_class("error");
        } else {
            self.status.remove_css_class("error");
        }
    }
}
