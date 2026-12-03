//! 应用：默认应用（`.desktop` + `mimeapps.list`）与自启动（`autostart/*.desktop`）。
//!
//! 这一页没有 dconf 键：默认应用由 xdg 的 `mimeapps.list` 决定，自启动由
//! `~/.config/autostart` 里的 `.desktop` 决定。写入都走 GLib/既有规范，
//! 不自己发明配置文件。

use std::path::PathBuf;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::gio;
use mojia_settings_core::panes;

use crate::widget::{self, Ctx};

/// 常见角色 → (MIME, 说明)。MIME 放在 tooltip 里，界面上给人看的是说明。
const ROLES: &[(&str, &str, &str)] = &[
    ("x-scheme-handler/http", "网页浏览器", "网页链接（http/https）"),
    ("x-scheme-handler/mailto", "邮件", "mailto: 链接"),
    ("text/calendar", "日历", "ics 日历文件"),
    ("audio/mpeg", "音乐", "mp3 等音频"),
    ("video/mp4", "视频", "mp4 等视频"),
    ("image/png", "图片查看器", "png 等图片"),
    ("text/plain", "文本编辑器", "txt 等纯文本"),
    ("application/pdf", "PDF 查看器", "pdf 文档"),
    ("inode/directory", "文件管理器", "文件夹"),
];

pub fn build(ctx: &Ctx) -> gtk::ScrolledWindow {
    let (scrolled, content) = widget::page();

    widget::pane_header(
        &content,
        "应用",
        "默认应用与开机自启动。默认应用写进 xdg 的 mimeapps.list，\
         对新启动的应用生效（已经开着的应用不会被换掉）。",
    );

    let defaults = panes::section("apps", "defaults").expect("catalog 与 panes 必须一致");
    let card = widget::section(&content, defaults.title_zh, defaults.description_zh);
    for (mime, label, hint) in ROLES {
        card.append(&default_app_row(ctx, mime, label, hint));
    }

    let autostart = panes::section("apps", "autostart").expect("catalog 与 panes 必须一致");
    let card = widget::section(&content, autostart.title_zh, autostart.description_zh);
    render_autostart(&card, ctx.toast.clone());

    scrolled
}

// ---- 默认应用 ------------------------------------------------------------

fn default_app_row(
    ctx: &Ctx,
    mime: &'static str,
    label: &'static str,
    hint: &'static str,
) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    row.add_css_class("prefs-row");

    let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
    text.set_hexpand(true);
    text.set_valign(gtk::Align::Center);
    let title = gtk::Label::builder().label(label).xalign(0.0).build();
    title.add_css_class("row-title");
    let subtitle = gtk::Label::builder()
        .label(hint)
        .xalign(0.0)
        .tooltip_text(mime)
        .build();
    subtitle.add_css_class("row-subtitle");
    subtitle.add_css_class("dim-label");
    text.append(&title);
    text.append(&subtitle);
    row.append(&text);

    let mut handlers = gio::AppInfo::all_for_type(mime);
    // 同一应用可能以多个 desktop id 出现：按 id 去重
    handlers.dedup_by(|a, b| a.id() == b.id());

    if handlers.is_empty() {
        let none = gtk::Label::new(Some("没有可用的应用"));
        none.add_css_class("dim-label");
        none.set_valign(gtk::Align::Center);
        row.append(&none);
        return row;
    }

    let current = gio::AppInfo::default_for_type(mime, false);
    let selected = current
        .as_ref()
        .and_then(|current| {
            handlers.iter().position(|handler| handler.id() == current.id())
        })
        .unwrap_or(0);

    let labels: Vec<String> = handlers.iter().map(|handler| handler.display_name().to_string()).collect();
    let labels_ref: Vec<&str> = labels.iter().map(String::as_str).collect();
    let dropdown = gtk::DropDown::from_strings(&labels_ref);
    dropdown.set_selected(selected as u32);
    dropdown.set_valign(gtk::Align::Center);

    {
        let toast = ctx.toast.clone();
        dropdown.connect_selected_notify(move |dropdown| {
            let Some(handler) = handlers.get(dropdown.selected() as usize) else { return };
            match handler.set_as_default_for_type(mime) {
                Ok(()) => toast(&format!("已把「{}」设为{label}的默认应用", handler.display_name())),
                Err(err) => toast(&format!("设置失败：{err}")),
            }
        });
    }

    row.append(&dropdown);
    row
}

// ---- 自启动 --------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
struct AutostartEntry {
    /// `.desktop` 文件名（用户目录里的覆盖用同名）
    id: String,
    name: String,
    enabled: bool,
    user_path: Option<PathBuf>,
}

fn render_autostart(card: &gtk::Box, toast: Rc<dyn Fn(&str)>) {
    while let Some(child) = card.first_child() {
        card.remove(&child);
    }

    // 改完自启动要重扫（用户覆盖文件可能刚创建/删除）：用 Rc 回调递归回来
    let refresh: Rc<dyn Fn()> = {
        let card = card.clone();
        let toast = toast.clone();
        Rc::new(move || render_autostart(&card, toast.clone()))
    };

    let entries = scan_autostart();
    if entries.is_empty() {
        card.append(&widget::info_row(
            "没有自启动项",
            "~/.config/autostart 和 /etc/xdg/autostart 都是空的。",
        ));
        return;
    }

    for entry in entries {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 16);
        row.add_css_class("prefs-row");

        let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
        text.set_hexpand(true);
        text.set_valign(gtk::Align::Center);
        let title = gtk::Label::builder().label(&entry.name).xalign(0.0).build();
        title.add_css_class("row-title");
        let subtitle = gtk::Label::builder().label(&entry.id).xalign(0.0).build();
        subtitle.add_css_class("row-subtitle");
        subtitle.add_css_class("dim-label");
        text.append(&title);
        text.append(&subtitle);
        row.append(&text);

        let switch = gtk::Switch::new();
        switch.set_active(entry.enabled);
        switch.set_valign(gtk::Align::Center);
        {
            let toast = toast.clone();
            let refresh = refresh.clone();
            let entry = entry.clone();
            switch.connect_state_set(move |_, active| {
                match set_autostart_enabled(&entry, active) {
                    Ok(()) => {
                        toast(if active { "已启用自启动" } else { "已禁用自启动" });
                        refresh();
                    }
                    Err(err) => toast(&format!("改不了自启动：{err}")),
                }
                gtk::glib::Propagation::Proceed
            });
        }
        row.append(&switch);
        card.append(&row);
    }
}

fn scan_autostart() -> Vec<AutostartEntry> {
    let mut entries: Vec<AutostartEntry> = Vec::new();

    // 系统目录先进，用户目录后进（同名覆盖）
    for dir in autostart_dirs() {
        let user_dir = dir == user_autostart_dir();
        let Ok(list) = std::fs::read_dir(&dir) else { continue };
        for file in list.flatten() {
            let path = file.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("desktop") {
                continue;
            }
            let id = file.file_name().to_string_lossy().into_owned();
            let Ok(content) = std::fs::read_to_string(&path) else { continue };
            let Some(name) = desktop_name(&content) else { continue };
            let enabled = autostart_enabled(&content);

            if let Some(existing) = entries.iter_mut().find(|entry| entry.id == id) {
                existing.name = name;
                existing.enabled = enabled;
                if user_dir {
                    existing.user_path = Some(path);
                }
            } else {
                entries.push(AutostartEntry {
                    id,
                    name,
                    enabled,
                    user_path: user_dir.then_some(path),
                });
            }
        }
    }

    entries.sort_by_key(|entry| entry.name.to_lowercase());
    entries
}

fn autostart_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(xdg) = std::env::var("XDG_CONFIG_DIRS") {
        for dir in xdg.split(':').filter(|dir| !dir.is_empty()) {
            dirs.push(PathBuf::from(dir).join("autostart"));
        }
    } else {
        dirs.push(PathBuf::from("/etc/xdg/autostart"));
    }
    dirs.push(user_autostart_dir());
    dirs
}

fn user_autostart_dir() -> PathBuf {
    match std::env::var_os("XDG_CONFIG_HOME") {
        Some(dir) => PathBuf::from(dir).join("autostart"),
        None => {
            let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"));
            home.join(".config/autostart")
        }
    }
}

/// `.desktop` 里的显示名（`Name=`，只看 `[Desktop Entry]` 段）。
fn desktop_name(content: &str) -> Option<String> {
    let mut in_entry = false;
    for line in content.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if in_entry {
            if let Some(value) = line.strip_prefix("Name=") {
                let value = value.trim();
                if !value.is_empty() {
                    return Some(value.to_string());
                }
            }
        }
    }
    None
}

/// 按 XDG autostart 规范：`Hidden=true` 或 `X-GNOME-Autostart-enabled=false` 都算关闭。
fn autostart_enabled(content: &str) -> bool {
    if key_value(content, "Hidden").map(|value| value.eq_ignore_ascii_case("true")).unwrap_or(false) {
        return false;
    }
    !key_value(content, "X-GNOME-Autostart-enabled")
        .map(|value| value.eq_ignore_ascii_case("false"))
        .unwrap_or(false)
}

fn key_value(content: &str, key: &str) -> Option<String> {
    let mut in_entry = false;
    for line in content.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        if let Some(rest) = line.strip_prefix(key) {
            if let Some(value) = rest.strip_prefix('=') {
                return Some(value.trim().to_string());
            }
        }
    }
    None
}

/// 在用户目录里写一个覆盖：禁用 = `Hidden=true`；启用 = 去掉这两个键。
///
/// 保留其余内容（用户自己的项可能是完整文件），只动这两个键。
fn rewrite_autostart(content: &str, enable: bool) -> String {
    let mut out = String::new();
    let mut in_entry = false;
    let mut inserted = false;

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            // 进入下一个组之前把标记补上
            if in_entry && !inserted {
                out.push_str(if enable { "X-GNOME-Autostart-enabled=true\n" } else { "Hidden=true\n" });
                inserted = true;
            }
            in_entry = trimmed == "[Desktop Entry]";
            out.push_str(line);
            out.push('\n');
            continue;
        }
        if in_entry {
            let key = trimmed.split('=').next().unwrap_or("").trim();
            if key == "Hidden" || key == "X-GNOME-Autostart-enabled" {
                continue;
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    if in_entry && !inserted {
        out.push_str(if enable { "X-GNOME-Autostart-enabled=true\n" } else { "Hidden=true\n" });
    }
    out
}

fn set_autostart_enabled(entry: &AutostartEntry, enable: bool) -> Result<(), String> {
    let dir = user_autostart_dir();
    std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
    let path = dir.join(&entry.id);

    if let Some(existing) = entry.user_path.as_ref().filter(|path| path.exists()) {
        let content = std::fs::read_to_string(existing).map_err(|err| err.to_string())?;
        std::fs::write(existing, rewrite_autostart(&content, enable))
            .map_err(|err| err.to_string())?;
        return Ok(());
    }

    if enable {
        // 系统项默认就是启用的，没有用户覆盖就等于启用
        let _ = std::fs::remove_file(&path);
        return Ok(());
    }
    // 最小覆盖：XDG 规范里 Hidden=true 就是"忽略我"
    std::fs::write(
        &path,
        format!("[Desktop Entry]\nType=Application\nName={}\nHidden=true\n", entry.name),
    )
    .map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENTRY: &str = "[Desktop Entry]\nType=Application\nName=Mojia Agent\nExec=agent\n";

    #[test]
    fn enabled_by_default() {
        assert!(autostart_enabled(ENTRY));
    }

    #[test]
    fn hidden_or_flag_disables() {
        assert!(!autostart_enabled(&format!("{ENTRY}Hidden=true\n")));
        assert!(!autostart_enabled(&format!("{ENTRY}X-GNOME-Autostart-enabled=false\n")));
    }

    #[test]
    fn rewrite_adds_and_removes_flags() {
        let disabled = rewrite_autostart(ENTRY, false);
        assert!(disabled.contains("Hidden=true"));
        assert!(!autostart_enabled(&disabled));

        let enabled = rewrite_autostart(&disabled, true);
        assert!(enabled.contains("X-GNOME-Autostart-enabled=true"));
        assert!(!enabled.contains("Hidden=true"));
        assert!(autostart_enabled(&enabled));
        assert!(enabled.contains("Exec=agent"), "不能把别的内容弄丢");
    }

    #[test]
    fn rewrite_keeps_other_groups() {
        let content = "[Desktop Entry]\nName=X\n\n[Desktop Action a]\nName=A\nHidden=true\n";
        let out = rewrite_autostart(content, false);
        // 第二个组里的 Hidden 不该被动
        assert!(out.contains("[Desktop Action a]"));
        assert!(out.ends_with("Hidden=true\n") || out.contains("Hidden=true"));
        assert!(out.contains("Name=A"));
    }

    #[test]
    fn name_only_from_desktop_entry() {
        assert_eq!(desktop_name(ENTRY).as_deref(), Some("Mojia Agent"));
        assert_eq!(desktop_name("[Desktop Action x]\nName=nope\n"), None);
    }

    #[test]
    fn roles_cover_the_usual_suspects() {
        assert!(ROLES.iter().any(|(mime, _, _)| *mime == "x-scheme-handler/http"));
        assert!(ROLES.iter().any(|(mime, _, _)| *mime == "inode/directory"));
        for (mime, label, hint) in ROLES {
            assert!(!label.is_empty() && !hint.is_empty(), "{mime} 缺文案");
        }
    }
}
