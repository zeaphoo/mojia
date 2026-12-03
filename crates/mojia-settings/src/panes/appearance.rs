//! 外观：配色方案 + 主题 + 字体。
//!
//! 这些键都落在 `org.gnome.desktop.interface`（DR-4：与 GNOME 共用真源），
//! 应用通过 `org.freedesktop.portal.Settings` 读到它们——我们的 Shell 就实现了这个 portal
//! （`crates/mojia-shell/src/portal.rs`），所以改完所有 GTK 应用立刻跟着变。

use std::path::{Path, PathBuf};

use mojia_settings_core::panes;

use crate::widget::{self, Ctx};

pub fn build(ctx: &Ctx) -> gtk::ScrolledWindow {
    let (scrolled, content) = widget::page();

    widget::pane_header(
        &content,
        "外观",
        "主题与字体。这里的值写进 org.gnome.desktop.interface，\
         经 portal Settings 广播给所有 GTK 应用（与 GNOME 共用同一套键）。",
    );

    let theme = panes::section("appearance", "theme").expect("catalog 与 panes 必须一致");
    let card = widget::section(&content, theme.title_zh, theme.description_zh);
    widget::enum_row(ctx, widget::key("appearance.color-scheme"), &card);
    widget::str_options_row(ctx, widget::key("appearance.gtk-theme"), &card, theme_names());
    widget::str_options_row(ctx, widget::key("appearance.icon-theme"), &card, icon_theme_names());

    let fonts = panes::section("appearance", "fonts").expect("catalog 与 panes 必须一致");
    let card = widget::section(&content, fonts.title_zh, fonts.description_zh);
    widget::font_row(ctx, widget::key("appearance.font-name"), &card);
    widget::font_row(ctx, widget::key("appearance.monospace-font-name"), &card);
    widget::double_presets_row(
        ctx,
        widget::key("appearance.text-scaling-factor"),
        &card,
        &[1.0, 1.25, 1.5, 1.75, 2.0],
    );

    scrolled
}

/// 磁盘上装了的 GTK4 主题（没有 `gtk-4.0/` 的目录选了也不会生效，别列出来）。
fn theme_names() -> Vec<String> {
    let mut roots = vec![
        PathBuf::from("/usr/share/themes"),
        PathBuf::from("/usr/local/share/themes"),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        roots.push(PathBuf::from(home).join(".themes"));
    }
    roots.extend(xdg_data_dirs().into_iter().map(|dir| dir.join("themes")));

    let mut names = Vec::new();
    for root in roots {
        for name in subdirs(&root) {
            if root.join(&name).join("gtk-4.0").is_dir() && !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names.sort();
    names
}

/// 装了 `index.theme` 的图标主题。
fn icon_theme_names() -> Vec<String> {
    let mut roots =
        vec![PathBuf::from("/usr/share/icons"), PathBuf::from("/usr/local/share/icons")];
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        roots.push(home.join(".icons"));
        roots.push(home.join(".local/share/icons"));
    }
    roots.extend(xdg_data_dirs().into_iter().map(|dir| dir.join("icons")));

    let mut names = Vec::new();
    for root in roots {
        for name in subdirs(&root) {
            if root.join(&name).join("index.theme").is_file() && !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names.sort();
    names
}

fn xdg_data_dirs() -> Vec<PathBuf> {
    let raw = std::env::var("XDG_DATA_DIRS")
        .unwrap_or_else(|_| "/usr/local/share:/usr/share".to_string());
    raw.split(':').filter(|s| !s.is_empty()).map(PathBuf::from).collect()
}

fn subdirs(root: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(root) else { return Vec::new() };
    entries
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xdg_data_dirs_handles_relative_entries() {
        // 只是确认不 panic；真实目录内容取决于机器
        let _ = xdg_data_dirs();
        let _ = subdirs(Path::new("/definitely/not/here"));
        assert!(subdirs(Path::new("/definitely/not/here")).is_empty());
    }
}
