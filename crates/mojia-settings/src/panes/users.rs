//! 用户：当前账户的信息 + 「更改密码」。
//!
//! 读的是 accountsservice（`org.freedesktop.Accounts`，系统总线，只读不需要授权），
//! 走 `gdbus` 子进程单取属性——`GetAll` 的输出是嵌套 GVariant，啃它不如每次取一个
//! （每个属性约 10ms，一页 6 个属性完全可接受）。
//!
//! **为什么不能在这里改姓名/头像/密码**：accountsservice 的写方法要 polkit 授权
//! （`org.freedesktop.accounts.change-own-user-data`），而 Mojia 还没有 polkit agent。
//! 与其放一个点了没反应的输入框，不如：
//! * 姓名/头像 → 只读显示，并写明需要授权；
//! * 密码 → 拉起 `passwd`（setuid，PAM 自己处理对话），我们一行凭据代码都不碰。

use std::process::Command;

use gtk::prelude::*;
use mojia_settings_core::accounts;
use mojia_settings_core::panes;

use crate::widget::{self, Ctx};

const ACCOUNTS: &str = "org.freedesktop.Accounts";
const USER_IFACE: &str = "org.freedesktop.Accounts.User";

pub fn build(ctx: &Ctx) -> gtk::ScrolledWindow {
    let (scrolled, content) = widget::page();

    widget::pane_header(
        &content,
        "用户",
        "当前账户。信息来自 accountsservice（只读）；改姓名/头像要 polkit 授权，\
         密码用系统的 passwd 改——凭据不经过我们。",
    );

    let account = current_account();

    let account_section = panes::section("users", "account").expect("catalog 与 panes 必须一致");
    let card =
        widget::section(&content, account_section.title_zh, account_section.description_zh);

    // 头像：accountsservice 的 IconFile 指向真实文件（通常是 ~/.face）
    let avatar = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    avatar.add_css_class("prefs-row");
    // IconFile 可能指向一个已经删掉的文件（accountsservice 只记路径），所以先看存在性
    let avatar_path = account
        .as_ref()
        .and_then(|account| account.icon_file.as_deref())
        .filter(|path| std::path::Path::new(path).is_file());
    match avatar_path {
        Some(path) => {
            let picture = gtk::Picture::for_filename(path);
            picture.set_size_request(56, 56);
            picture.set_content_fit(gtk::ContentFit::Cover);
            picture.set_can_shrink(true);
            avatar.append(&picture);
        }
        None => {
            let image = gtk::Image::from_icon_name("avatar-default-symbolic");
            image.set_pixel_size(56);
            image.set_size_request(56, 56);
            image.set_valign(gtk::Align::Center);
            avatar.append(&image);
        }
    }

    let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
    text.set_valign(gtk::Align::Center);
    let name = gtk::Label::builder()
        .label(account.as_ref().map(|account| account.real_name.as_str()).unwrap_or("未知用户"))
        .xalign(0.0)
        .build();
    name.add_css_class("row-title");
    let username = gtk::Label::builder()
        .label(
            account
                .as_ref()
                .map(|account| format!("@{}", account.user_name))
                .unwrap_or_default(),
        )
        .xalign(0.0)
        .build();
    username.add_css_class("row-subtitle");
    username.add_css_class("dim-label");
    text.append(&name);
    text.append(&username);
    avatar.append(&text);
    card.append(&avatar);

    match &account {
        Some(account) => {
            card.append(&widget::info_row("账户类型", accounts::account_type_zh(account.account_type)));
            if !account.email.is_empty() {
                card.append(&widget::info_row("邮箱", &account.email));
            }
            if let Some(time) = account.login_time.and_then(format_timestamp) {
                card.append(&widget::info_row("上次登录", &time));
            }
            card.append(&widget::info_row(
                "登录次数",
                &format!("{} 次", account.login_frequency),
            ));
        }
        None => card.append(&widget::info_row(
            "读不到账户信息",
            "accountsservice 没在系统总线上：检查 accounts-daemon 是否在运行。",
        )),
    }

    let password_section = panes::section("users", "password").expect("catalog 与 panes 必须一致");
    let card =
        widget::section(&content, password_section.title_zh, password_section.description_zh);

    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.add_css_class("prefs-row");
    let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
    text.set_hexpand(true);
    text.set_valign(gtk::Align::Center);
    let title = gtk::Label::builder().label("密码").xalign(0.0).build();
    title.add_css_class("row-title");
    let subtitle = gtk::Label::builder()
        .label("在终端里跑 passwd：旧密码校验、强度检查、pam_unix 全部由系统处理。")
        .xalign(0.0)
        .wrap(true)
        .build();
    subtitle.add_css_class("row-subtitle");
    subtitle.add_css_class("dim-label");
    text.append(&title);
    text.append(&subtitle);
    row.append(&text);

    let change = gtk::Button::with_label("更改密码…");
    {
        let toast = ctx.toast.clone();
        change.connect_clicked(move |_| {
            let result = Command::new("mojia-terminal")
                .arg("-t")
                .arg("更改密码")
                .arg("-e")
                .arg("passwd")
                .spawn();
            if let Err(err) = result {
                toast(&format!("拉不起终端：{err}（mojia-terminal 在 PATH 里吗？）"));
            }
        });
    }
    row.append(&change);
    card.append(&row);

    card.append(&widget::info_row(
        "为什么没有内嵌表单",
        "改密码要 PAM 对话（pam_unix 的 chauthtok）。在自家 UI 里重做一遍，\
         出错就是把用户锁在门外；passwd 已经把这些坑趟过了。",
    ));

    scrolled
}

/// 当前账户（`FindUserById(getuid())` → `Properties.Get` 几个属性）。
struct Account {
    user_name: String,
    real_name: String,
    account_type: i64,
    email: String,
    icon_file: Option<String>,
    login_time: Option<i64>,
    login_frequency: i64,
}

fn current_account() -> Option<Account> {
    let uid = current_uid();
    let path = find_user_path(uid)?;
    Some(Account {
        user_name: get_string(&path, "UserName").unwrap_or_default(),
        real_name: get_string(&path, "RealName").unwrap_or_else(|| "未命名".to_string()),
        account_type: get_int(&path, "AccountType").unwrap_or(0),
        email: get_string(&path, "Email").unwrap_or_default(),
        icon_file: get_string(&path, "IconFile"),
        login_time: get_int(&path, "LoginTime").filter(|time| *time > 0),
        login_frequency: get_int(&path, "LoginFrequency").unwrap_or(0),
    })
}

fn current_uid() -> u32 {
    // 不引 libc：`id -u` 一行就够
    Command::new("id")
        .arg("-u")
        .output()
        .ok()
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(1000)
}

fn find_user_path(uid: u32) -> Option<String> {
    let output = Command::new("gdbus")
        .args([
            "call",
            "--system",
            "--dest",
            ACCOUNTS,
            "--object-path",
            "/org/freedesktop/Accounts",
            "--method",
            "org.freedesktop.Accounts.FindUserById",
            &uid.to_string(),
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        tracing::debug!(uid, "FindUserById 失败");
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    // (objectpath '/org/freedesktop/Accounts/User1000',)
    let start = text.find("'/org/freedesktop/Accounts/")? + 1;
    let rest = &text[start..];
    let end = rest.find('\'')?;
    Some(rest[..end].to_string())
}

fn get_string(path: &str, property: &str) -> Option<String> {
    accounts::parse_gdbus_string(&get(path, property)?)
}

fn get_int(path: &str, property: &str) -> Option<i64> {
    accounts::parse_gdbus_int(&get(path, property)?)
}

fn get(path: &str, property: &str) -> Option<String> {
    let output = Command::new("gdbus")
        .args([
            "call",
            "--system",
            "--dest",
            ACCOUNTS,
            "--object-path",
            path,
            "--method",
            "org.freedesktop.DBus.Properties.Get",
            USER_IFACE,
            property,
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).to_string())
}

/// Unix 时间戳 → 本地时间。用 glib 而不是自己算时区。
fn format_timestamp(seconds: i64) -> Option<String> {
    let datetime = gtk::glib::DateTime::from_unix_local(seconds).ok()?;
    Some(format!(
        "{} {}",
        datetime.format("%Y-%m-%d").ok()?.as_str(),
        datetime.format("%H:%M").ok()?.as_str()
    ))
}
