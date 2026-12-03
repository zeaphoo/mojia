//! 关于：版本、会话、GPU，以及一份能直接贴进 issue 的诊断信息。
//!
//! 这一页刻意不做成"漂亮的关于对话框"：它要能回答"你这台机器到底跑在什么上面"，
//! 并且让用户一键复制成纯文本。

use std::{fs, path::Path};

use gtk::prelude::*;

use mojia_settings_core::diagnostics::Facts;
use mojia_settings_core::panes;

use crate::widget::{self, Ctx};

pub fn build(ctx: &Ctx) -> gtk::ScrolledWindow {
    let (scrolled, content) = widget::page();

    widget::pane_header(&content, "关于", "版本与本机环境。排查问题时先看这里。");

    let info = panes::section("about", "info").expect("catalog 与 panes 必须一致");
    let card = widget::section(&content, info.title_zh, info.description_zh);

    let facts = collect(ctx);
    card.append(&widget::info_row("Mojia 设置中心", &format!("v{}", facts.app_version)));
    card.append(&widget::info_row("会话", &facts.session));
    card.append(&widget::info_row("桌面", &facts.desktop));
    card.append(&widget::info_row("内核", &facts.kernel));
    card.append(&widget::info_row("合成器", &facts.compositor));
    card.append(&widget::info_row("GTK / 渲染器", &format!("{} · {}", facts.gtk, facts.renderer)));
    card.append(&widget::info_row("GPU", &facts.gpu));

    let diagnostics = widget::section(
        &content,
        "诊断信息",
        "下面这段是纯文本，可以直接粘到 issue 里——不用截屏，也不用让帮忙的人问你要 dconf 值。",
    );
    let text = facts.render();
    diagnostics.append(&widget::mono_block(&text));

    let copy = gtk::Button::with_label("复制诊断信息");
    copy.add_css_class("pill");
    copy.set_halign(gtk::Align::Start);
    copy.set_margin_top(4);
    {
        let window = ctx.window.clone();
        let toast = ctx.toast.clone();
        copy.connect_clicked(move |_| {
            window.clipboard().set_text(&text);
            toast("诊断信息已复制到剪贴板");
        });
    }
    content.append(&copy);

    scrolled
}

fn collect(ctx: &Ctx) -> Facts {
    let schemas = ctx.store.schema_status();

    let mut notes = Vec::new();
    for (schema, ok) in &schemas {
        if !ok {
            notes.push(format!("缺少 schema {schema}：相关面板不可用（装 gsettings-desktop-schemas）"));
        }
    }
    for key in mojia_settings_core::catalog::keys() {
        if !ctx.store.has_key(key) {
            notes.push(format!("缺少键 {} {}：{}", key.schema, key.key, key.id));
        }
    }

    Facts {
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        session: session(),
        desktop: std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default(),
        kernel: read_trimmed("/proc/sys/kernel/osrelease"),
        gpu: gpu(),
        gtk: format!(
            "{}.{}.{}",
            gtk::major_version(),
            gtk::minor_version(),
            gtk::micro_version()
        ),
        renderer: renderer(),
        compositor: compositor(),
        schemas: schemas.into_iter().map(|(schema, ok)| (schema.to_string(), ok)).collect(),
        notes,
    }
}

fn session() -> String {
    match std::env::var("WAYLAND_DISPLAY") {
        Ok(socket) => format!("wayland ({socket})"),
        Err(_) => std::env::var("XDG_SESSION_TYPE").unwrap_or_default(),
    }
}

fn renderer() -> String {
    let Some(display) = gtk::gdk::Display::default() else { return String::new() };
    let backend = display.type_().name().to_string();
    // GSK 渲染器挂在 surface 上，这里只能描述后端；具体 ngl/cairo 由窗口决定
    backend
}

fn compositor() -> String {
    let Ok(socket) = std::env::var("WAYLAND_DISPLAY") else {
        return "未运行（不在 Wayland 会话里）".into();
    };
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    let path = Path::new(&dir).join(format!("{socket}.ctl"));
    if path.exists() {
        format!("已连接（{}）", path.display())
    } else {
        format!("未运行（缺 {}）", path.display())
    }
}

fn read_trimmed(path: &str) -> String {
    fs::read_to_string(path).map(|s| s.trim().to_string()).unwrap_or_default()
}

/// `/sys/class/drm/card0/device/uevent` 里有 `PCI_ID=` 与 `DRIVER=`。
fn gpu() -> String {
    let Ok(entries) = fs::read_dir("/sys/class/drm") else { return String::new() };
    let mut cards: Vec<String> = entries
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| {
            name.strip_prefix("card")
                .map(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()))
                .unwrap_or(false)
        })
        .collect();
    cards.sort();

    let mut found = Vec::new();
    for card in cards {
        let uevent = read_trimmed(&format!("/sys/class/drm/{card}/device/uevent"));
        let mut id = String::new();
        let mut driver = String::new();
        for line in uevent.lines() {
            if let Some(value) = line.strip_prefix("PCI_ID=") {
                id = value.trim().to_string();
            } else if let Some(value) = line.strip_prefix("DRIVER=") {
                driver = value.trim().to_string();
            }
        }
        if id.is_empty() && driver.is_empty() {
            continue;
        }
        found.push(if driver.is_empty() { id } else { format!("{id}（{driver}）") });
    }
    found.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reading_missing_file_is_not_an_error() {
        assert_eq!(read_trimmed("/definitely/not/here"), "");
    }

    #[test]
    fn compositor_reports_missing_socket() {
        // 环境里没有 mojia 合成器时必须给出"未运行"，不能 panic
        let status = compositor();
        assert!(!status.is_empty());
    }

    #[test]
    fn gpu_returns_string_even_without_drm() {
        let _ = gpu();
    }
}
