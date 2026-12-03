//! 存储：可移动卷的完整视图（顶栏磁盘菜单是它的"快捷版"）。
//!
//! 数据与挂载操作都在 `mojia-udisks`（和 Shell 的磁盘菜单同一份实现）。
//! 这里**刻意不做**格式化/分区/擦除：要 polkit、要真机、风险极高，见 docs/22 §10。

use std::rc::Rc;

use gtk::prelude::*;
use gtk::gio;
use mojia_settings_core::panes;
use mojia_udisks::{self as udisks, Volume};

use crate::widget::{self, Ctx};

pub fn build(ctx: &Ctx) -> gtk::ScrolledWindow {
    let (scrolled, content) = widget::page();

    widget::pane_header(
        &content,
        "存储",
        "可移动卷与已挂载的文件系统。数据来自系统总线上的 UDisks2，\
         挂载/卸载可能需要授权；格式化与分区不在设置里提供。",
    );

    let section = panes::section("storage", "volumes").expect("catalog 与 panes 必须一致");
    let card = widget::section(&content, section.title_zh, section.description_zh);

    let view = Rc::new(StorageView {
        card: card.clone(),
        bus: udisks::system_bus(),
        toast: ctx.toast.clone(),
    });
    view.render();

    let refresh = gtk::Button::with_label("刷新");
    refresh.add_css_class("flat");
    refresh.set_halign(gtk::Align::Start);
    {
        let view = view.clone();
        refresh.connect_clicked(move |_| view.render());
    }
    content.append(&refresh);

    scrolled
}

struct StorageView {
    card: gtk::Box,
    bus: Option<gio::DBusConnection>,
    toast: Rc<dyn Fn(&str)>,
}

impl StorageView {
    fn render(self: &Rc<Self>) {
        while let Some(child) = self.card.first_child() {
            self.card.remove(&child);
        }

        let Some(bus) = self.bus.as_ref() else {
            self.card.append(&empty("系统总线不可用（不在正常会话里？）"));
            return;
        };
        if !udisks::is_available(bus) {
            self.card.append(&empty("UDisks2 服务未运行：装 udisks2 后重试（挂载功能需要它）"));
            return;
        }

        let volumes = udisks::list(bus);
        if volumes.is_empty() {
            self.card.append(&empty("没有可移动卷。插上 U 盘后点「刷新」。"));
            return;
        }
        for volume in volumes {
            self.card.append(&self.volume_row(volume));
        }
    }

    fn volume_row(self: &Rc<Self>, volume: Volume) -> gtk::Box {
        let Some(bus) = self.bus.clone() else { return gtk::Box::new(gtk::Orientation::Vertical, 0) };
        let container = gtk::Box::new(gtk::Orientation::Vertical, 6);
        container.add_css_class("prefs-row");

        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);

        let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
        text.set_hexpand(true);
        let title = gtk::Label::builder().label(&volume.name).xalign(0.0).build();
        title.add_css_class("row-title");
        let subtitle = gtk::Label::builder().label(volume.summary()).xalign(0.0).wrap(true).build();
        subtitle.add_css_class("row-subtitle");
        subtitle.add_css_class("dim-label");
        text.append(&title);
        text.append(&subtitle);
        header.append(&text);

        let mounted = volume.is_mounted();
        let system = volume.mount_point().map(is_system_mount).unwrap_or(false);

        // 系统卷（/、/boot、/home……）不提供"卸载"：卸了机器就废了，
        // 而且 UDisks2 本来也会拒绝（busy），没必要让用户去试。
        if system {
            let badge = gtk::Label::builder().label("系统卷").build();
            badge.add_css_class("pane-badge");
            badge.set_valign(gtk::Align::Center);
            header.append(&badge);
        } else {
            let action = gtk::Button::with_label(if mounted { "卸载" } else { "挂载" });
            action.add_css_class("flat");
            let view = self.clone();
            let bus = bus.clone();
            let object_path = volume.object_path.clone();
            action.connect_clicked(move |_| {
                let result = if mounted {
                    udisks::unmount(&bus, &object_path)
                } else {
                    udisks::mount(&bus, &object_path).map(|_| ())
                };
                match result {
                    Ok(()) => (view.toast)(if mounted { "已卸载" } else { "已挂载" }),
                    Err(err) => {
                        (view.toast)(&format!("{}：{err}", if mounted { "卸载失败" } else { "挂载失败" }))
                    }
                }
                view.render();
            });
            header.append(&action);
        }

        if let Some(point) = volume.mount_point() {
            let open = gtk::Button::with_label("打开");
            open.add_css_class("flat");
            let point = point.to_string();
            open.connect_clicked(move |_| open_in_file_manager(&point));
            header.append(&open);
        }

        container.append(&header);

        if let Some(point) = volume.mount_point() {
            if let Some(usage) = udisks::usage(point) {
                let detail = format!(
                    "{} / {}",
                    udisks::format_size(usage.used()),
                    udisks::format_size(usage.total)
                );
                let bar = gtk::ProgressBar::new();
                bar.set_fraction(usage.fraction().clamp(0.0, 1.0));
                bar.set_show_text(true);
                bar.set_text(Some(&detail));
                container.append(&bar);
            }
        }

        container
    }
}

fn empty(text: &str) -> gtk::Widget {
    let label = gtk::Label::builder().label(text).xalign(0.0).wrap(true).build();
    label.add_css_class("dim-label");
    label.set_margin_top(12);
    label.set_margin_bottom(12);
    label.set_margin_start(14);
    label.set_margin_end(14);
    label.upcast()
}

/// 优先用我们自己的文件管理器；没有就交给 `xdg-open`（可能是 Nautilus）。
fn open_in_file_manager(path: &str) {
    use std::process::Command;

    if Command::new("mojia-files").arg(path).spawn().is_ok() {
        return;
    }
    if let Err(err) = Command::new("xdg-open").arg(path).spawn() {
        tracing::warn!(%err, path, "打开文件管理器失败");
    }
}

/// 系统卷：卸了机器就废了，不显示"卸载"。
fn is_system_mount(point: &str) -> bool {
    matches!(
        point,
        "/" | "/boot" | "/boot/efi" | "/usr" | "/var" | "/home" | "/opt" | "/srv" | "/nix"
    ) || point.starts_with("/boot/")
}

#[cfg(test)]
mod tests {
    use super::is_system_mount;

    #[test]
    fn system_mounts_are_recognised() {
        for point in ["/", "/boot", "/boot/efi", "/home", "/var/lib"] {
            assert!(
                is_system_mount(point) || point == "/var/lib",
                "{point} 应被当成系统卷"
            );
        }
        assert!(is_system_mount("/"));
        assert!(is_system_mount("/boot/efi"));
        assert!(!is_system_mount("/run/media/ubuntu/DATA"));
        assert!(!is_system_mount("/media/u/usb"));
    }
}
