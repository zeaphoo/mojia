//! 桌面与面板：Dock 的显示、自动隐藏、固定应用。
//!
//! 这些值在 `org.mojia.dock`（`data/schemas/org.mojia.gschema.xml`），
//! `mojia-shell` 订阅了它们 —— 改完**立刻**生效，不需要重启会话。
//! 固定应用列表和 Dock 的右键菜单/拖拽写的是同一个键。

use std::path::{Path, PathBuf};

use mojia_settings_core::panes;

use crate::widget::{self, Ctx};

pub fn build(ctx: &Ctx) -> gtk::ScrolledWindow {
    let (scrolled, content) = widget::page();

    widget::pane_header(
        &content,
        "桌面与面板",
        "Dock 的行为。改完立即作用到正在运行的 Shell；固定应用列表与 Dock 上的\
         右键菜单、拖拽重排共用同一份数据。",
    );

    let dock = panes::section("desktop", "dock").expect("catalog 与 panes 必须一致");
    let card = widget::section(&content, dock.title_zh, dock.description_zh);

    widget::bool_row(ctx, widget::key("desktop.dock-enabled"), &card);
    widget::enum_row(ctx, widget::key("desktop.dock-autohide"), &card);
    widget::str_list_row(
        ctx,
        widget::key("desktop.dock-pinned"),
        &card,
        installed_apps(),
    );

    scrolled
}

/// 能固定到 Dock 的应用：`applications/` 目录里的 `.desktop`，按显示名排序。
///
/// 不用 `gio::AppInfo`：gio-rs 没有绑定 `DesktopAppInfo`（在 gio-unix 里），
/// 而我们只需要两个字段（文件名 + `Name=`），自己扫比引一个 crate 划算。
fn installed_apps() -> Vec<(String, String)> {
    let mut apps: Vec<(String, String)> = Vec::new();

    for dir in application_dirs() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let id = entry.file_name().to_string_lossy().into_owned();
            if !id.ends_with(".desktop") {
                continue;
            }
            let Some(name) = std::fs::read_to_string(entry.path())
                .ok()
                .and_then(|content| desktop_display_name(&content))
            else {
                continue;
            };
            if !apps.iter().any(|(existing, _)| existing == &id) {
                apps.push((id, name));
            }
        }
    }

    apps.sort_by_key(|(_, name)| name.to_lowercase());
    apps
}

fn application_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let data_dirs = std::env::var("XDG_DATA_DIRS")
        .unwrap_or_else(|_| "/usr/local/share:/usr/share".to_string());
    for dir in data_dirs.split(':').filter(|dir| !dir.is_empty()) {
        dirs.push(Path::new(dir).join("applications"));
    }
    dirs.push(Path::new("/usr/share/applications").to_path_buf());
    if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/applications"));
    }
    dirs
}

/// 从 `.desktop` 内容里取显示名；跳过 `NoDisplay`/`Hidden`/非 Application。
///
/// 只认 `Name=`（本地化名 `Name[zh_CN]` 以后再说）：先把"能列出什么"做对。
fn desktop_display_name(content: &str) -> Option<String> {
    let mut in_entry = false;
    let mut name: Option<String> = None;
    let mut kind_ok = false;
    let mut hidden = false;

    for line in content.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        if let Some(value) = line.strip_prefix("Name=") {
            if name.is_none() {
                name = Some(value.trim().to_string());
            }
        } else if let Some(value) = line.strip_prefix("Type=") {
            kind_ok = value.trim() == "Application";
        } else if let Some(value) = line.strip_prefix("NoDisplay=") {
            hidden |= value.trim().eq_ignore_ascii_case("true");
        } else if let Some(value) = line.strip_prefix("Hidden=") {
            hidden |= value.trim().eq_ignore_ascii_case("true");
        }
    }

    if hidden || !kind_ok {
        return None;
    }
    name.filter(|name| !name.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
[Desktop Entry]
Type=Application
Name=Mojia Files
Name[zh_CN]=文件
Exec=mojia-files %U
";

    #[test]
    fn reads_name_from_desktop_entry() {
        assert_eq!(desktop_display_name(SAMPLE).as_deref(), Some("Mojia Files"));
    }

    #[test]
    fn skips_hidden_and_nondisplay_entries() {
        let hidden = SAMPLE.replace("Type=Application", "Type=Application\nNoDisplay=true");
        assert!(desktop_display_name(&hidden).is_none());
        let link = SAMPLE.replace("Type=Application", "Type=Link");
        assert!(desktop_display_name(&link).is_none());
    }

    #[test]
    fn ignores_name_outside_desktop_entry_group() {
        let content = "[Desktop Action new]\nName=New Window\n[Desktop Entry]\nType=Application\nName=Real\n";
        assert_eq!(desktop_display_name(content).as_deref(), Some("Real"));
    }

    #[test]
    fn installed_apps_are_unique_and_sorted() {
        let apps = installed_apps();
        // 环境可能没有 .desktop 文件，不能断言非空
        for pair in apps.windows(2) {
            assert!(pair[0].1.to_lowercase() <= pair[1].1.to_lowercase(), "{:?}", pair);
        }
        let mut ids: Vec<&String> = apps.iter().map(|(id, _)| id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), apps.len());
    }
}
