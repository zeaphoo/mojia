//! 隐私：回收站与「最近使用的文件」。
//!
//! 这一页只做**我们真能删掉的东西**：本机 `$XDG_DATA_HOME/Trash` 和
//! `recently-used.xbel`。位置服务、剪贴板历史、相机/麦克风权限这些子系统还不存在，
//! 做成开关就是摆设（docs/22 §2.3），所以这一页不列它们。
//!
//! 两个动作都是**不可撤销**的，所以都走确认框，并且写到文件系统之前先算清楚
//! 会动到多少东西（文件管理器那边的回收站实现已有 9 个真实 IO 测试，这里只复用）。

use gtk::prelude::*;
use mojia_files_core::ops;
use mojia_settings_core::panes;
use mojia_settings_core::recent;

use crate::widget::{self, Ctx};

pub fn build(ctx: &Ctx) -> gtk::ScrolledWindow {
    let (scrolled, content) = widget::page();

    widget::pane_header(
        &content,
        "隐私",
        "回收站和最近使用记录。两个按钮都会真的删文件，所以都会先问一次；\
         位置、相机、剪贴板历史这些还没有对应子系统，这一页不摆空开关。",
    );

    let trash_section = panes::section("privacy", "trash").expect("catalog 与 panes 必须一致");
    let card = widget::section(&content, trash_section.title_zh, trash_section.description_zh);

    let trash_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    trash_row.add_css_class("prefs-row");
    let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
    text.set_hexpand(true);
    text.set_valign(gtk::Align::Center);
    let title = gtk::Label::builder().label("回收站").xalign(0.0).build();
    title.add_css_class("row-title");
    let subtitle = gtk::Label::builder().xalign(0.0).build();
    subtitle.add_css_class("row-subtitle");
    subtitle.add_css_class("dim-label");
    text.append(&title);
    text.append(&subtitle);
    trash_row.append(&text);

    let empty_trash = gtk::Button::with_label("清空回收站");
    empty_trash.add_css_class("destructive-action");
    trash_row.append(&empty_trash);
    card.append(&trash_row);

    // 数字是打开页面时算的：清空之后要就地刷新，不能只弹个 toast 就完事
    let refresh_trash = {
        let subtitle = subtitle.clone();
        let button = empty_trash.clone();
        move || {
            let stats = ops::trash::trash_stats_now();
            subtitle.set_label(&if stats.items == 0 {
                "空的".to_string()
            } else {
                format!("{} 项 · {}", stats.items, human_size(stats.bytes))
            });
            button.set_sensitive(stats.items > 0);
        }
    };
    refresh_trash();

    {
        let toast = ctx.toast.clone();
        let parent = ctx.window.clone();
        let refresh_trash = refresh_trash.clone();
        empty_trash.connect_clicked(move |_| {
            let toast = toast.clone();
            let refresh_trash = refresh_trash.clone();
            let parent = parent.clone();
            widget::confirm(
                Some(parent.upcast_ref()),
                "清空回收站",
                "回收站里的东西会被永久删除，不能撤销。",
                "永久删除",
                move || {
                    let report = ops::trash::empty_trash_now();
                    let message = if report.all_failed() {
                        "清空失败：回收站里的条目一个都没删掉".to_string()
                    } else if report.failed.is_empty() {
                        format!("已清空回收站（{} 项）", report.trashed.len())
                    } else {
                        format!("清空了 {} 项，{} 项失败", report.trashed.len(), report.failed.len())
                    };
                    toast(&message);
                    refresh_trash();
                },
            );
        });
    }

    let recent_section = panes::section("privacy", "recent").expect("catalog 与 panes 必须一致");
    let card = widget::section(&content, recent_section.title_zh, recent_section.description_zh);

    let (count, path) = match recent::recent_path() {
        Some(path) => {
            let count = std::fs::read_to_string(&path)
                .map(|text| recent::count_bookmarks(&text))
                .unwrap_or(0);
            (count, Some(path))
        }
        None => (0, None),
    };

    let recent_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    recent_row.add_css_class("prefs-row");
    let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
    text.set_hexpand(true);
    text.set_valign(gtk::Align::Center);
    let title = gtk::Label::builder().label("最近使用的文件").xalign(0.0).build();
    title.add_css_class("row-title");
    let subtitle = gtk::Label::builder().label(recent_label(&path, count)).xalign(0.0).wrap(true).build();
    subtitle.add_css_class("row-subtitle");
    subtitle.add_css_class("dim-label");
    text.append(&title);
    text.append(&subtitle);
    recent_row.append(&text);

    let clear_recent = gtk::Button::with_label("清空记录");
    clear_recent.add_css_class("destructive-action");
    clear_recent.set_sensitive(count > 0);
    {
        let toast = ctx.toast.clone();
        let parent = ctx.window.clone();
        let path = path.clone();
        let subtitle = subtitle.clone();
        let button = clear_recent.clone();
        clear_recent.connect_clicked(move |_| {
            let Some(path) = path.clone() else { return };
            let toast = toast.clone();
            let parent: Option<&gtk::Window> = Some(parent.upcast_ref());
            let subtitle = subtitle.clone();
            let button = button.clone();
            widget::confirm(
                parent,
                "清空最近使用记录",
                "只是删掉这份记录，文件本身不动。其他应用随后可能重新写进新的条目。",
                "清空",
                move || match std::fs::remove_file(&path) {
                    Ok(()) => {
                        subtitle.set_label(&recent_label(&Some(path.clone()), 0));
                        button.set_sensitive(false);
                        toast("最近使用记录已清空");
                    }
                    Err(err) => toast(&format!("清空失败：{err}")),
                },
            );
        });
    }
    recent_row.append(&clear_recent);
    card.append(&recent_row);

    let lock_section = panes::section("privacy", "lock").expect("catalog 与 panes 必须一致");
    let card = widget::section(&content, lock_section.title_zh, lock_section.description_zh);
    card.append(&widget::info_row(
        "自动锁屏",
        "在「电源 → 空白屏幕」里：写的是 org.gnome.desktop.session 的 idle-delay，\
         Shell 读到就下发给合成器，和 GNOME 同一套键。",
    ));

    scrolled
}

fn recent_label(path: &Option<std::path::PathBuf>, count: usize) -> String {
    match (path, count) {
        (None, _) => "找不到数据目录".to_string(),
        (Some(_), 0) => "没有记录".to_string(),
        (Some(path), count) => format!("{count} 条 · {}", path.display()),
    }
}

fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}
