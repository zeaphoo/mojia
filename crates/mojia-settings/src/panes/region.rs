//! 区域与语言：会话语言 / 时区（下次登录生效）+ 系统当前值（只读）。
//!
//! 为什么不直接 `localectl set-locale`：那需要 polkit 授权、而且改的是**整台机器**
//! 的语言。桌面设置中心更该管"我这个会话里应用看到什么"——所以写
//! `org.mojia.session` 的两个键，由会话启动器导出成 `LANG` / `TZ`。
//! 想改系统级的值，`localectl` / `timedatectl` 仍然是正道（页面上写着当前值）。

use std::process::Command;

use gtk::prelude::*;
use mojia_settings_core::panes;
use mojia_settings_core::region;

use crate::widget::{self, Ctx};

pub fn build(ctx: &Ctx) -> gtk::ScrolledWindow {
    let (scrolled, content) = widget::page();

    widget::pane_header(
        &content,
        "区域与语言",
        "选语言和时区，下次登录生效（会话启动器把它们写进 LANG / TZ）。\
         下面「系统当前值」是从 localectl / timedatectl 读的真实值，只读。",
    );

    let locale_section = panes::section("region", "locale").expect("catalog 与 panes 必须一致");
    let card = widget::section(&content, locale_section.title_zh, locale_section.description_zh);

    let mut languages: Vec<(String, String)> = vec![("auto".into(), "跟随系统".into())];
    languages.extend(
        run_lines("localectl", &["list-locales"])
            .into_iter()
            .map(|id| (id.clone(), region::locale_label(&id))),
    );
    widget::str_options_labeled_row(ctx, widget::key("region.language"), &card, languages);

    let mut zones: Vec<(String, String)> = vec![("auto".into(), "跟随系统".into())];
    zones.extend(
        run_lines("timedatectl", &["list-timezones"]).into_iter().map(|id| (id.clone(), id)),
    );
    widget::str_options_labeled_row(ctx, widget::key("region.timezone"), &card, zones);

    // 下面两段共享同一个"跳回系统当前值"的说明
    let system_section = panes::section("region", "system").expect("catalog 与 panes 必须一致");
    let card = widget::section(&content, system_section.title_zh, system_section.description_zh);

    let locale_text = run_text("localectl", &["status"]);
    let status = region::parse_localectl_status(&locale_text);
    card.append(&widget::info_row(
        "系统语言",
        status.locale.as_deref().unwrap_or("未知（localectl 没有报告 System Locale）"),
    ));
    if let Some(layout) = status.x11_layout.as_deref() {
        card.append(&widget::info_row("X11 键盘布局", layout));
    }

    let timezone = region::parse_timezone_show(&run_text("timedatectl", &["show", "-p", "Timezone"]))
        .or_else(|| region::parse_timezone_human(&run_text("timedatectl", &["status"])));
    card.append(&widget::info_row(
        "系统时区",
        timezone.as_deref().unwrap_or("未知（timedatectl 没有报告时区）"),
    ));

    let note = gtk::Label::builder()
        .label("这里只读：改系统级的值需要 polkit 授权，而且会影响这台机器上的所有用户。")
        .xalign(0.0)
        .wrap(true)
        .build();
    note.add_css_class("dim-label");
    note.set_margin_start(14);
    note.set_margin_end(14);
    note.set_margin_bottom(12);
    card.append(&note);

    scrolled
}

fn run_lines(command: &str, args: &[&str]) -> Vec<String> {
    region::parse_locale_list(&run_text(command, args))
}

fn run_text(command: &str, args: &[&str]) -> String {
    match Command::new(command).args(args).output() {
        Ok(output) if output.status.success() => String::from_utf8_lossy(&output.stdout).to_string(),
        Ok(_) => String::new(),
        Err(err) => {
            tracing::debug!(%err, command, "命令不可用");
            String::new()
        }
    }
}
