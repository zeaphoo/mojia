//! 磁盘菜单：可移动卷的**快捷入口**（挂载/卸载）。
//!
//! 对应 GNOME 的 "Removable Drive Menu" 扩展。数据与操作都在
//! `mojia-udisks` 里（设置中心的「存储」面板用同一份实现），这里只做 UI。
//! 完整视图（占用、打开、全部卷）在 设置 › 存储。

use std::rc::Rc;

use gtk::prelude::*;
use gtk::gio;
use mojia_udisks::{self as udisks, Volume};
use tracing::debug;

pub struct Drives {
    button: gtk::MenuButton,
    list: gtk::Box,
    connection: Option<gio::DBusConnection>,
    popover: gtk::Popover,
}

impl Drives {
    pub fn new() -> Rc<Self> {
        let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
        list.set_margin_start(6);
        list.set_margin_end(6);
        list.set_margin_top(6);
        list.set_margin_bottom(6);

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .max_content_height(420)
            .propagate_natural_height(true)
            .child(&list)
            .build();

        let popover = gtk::Popover::new();
        popover.set_child(Some(&scroller));

        let button = gtk::MenuButton::builder()
            .icon_name("drive-harddisk-symbolic")
            .tooltip_text("磁盘")
            .popover(&popover)
            .build();
        button.add_css_class("panel-button");
        button.set_valign(gtk::Align::Center);

        let drives = Rc::new(Drives {
            button,
            list,
            connection: gio::bus_get_sync(gio::BusType::System, None::<&gio::Cancellable>).ok(),
            popover,
        });

        // 只在打开时才枚举（同步 D-Bus 调用不该出现在启动路径上）
        let weak = Rc::downgrade(&drives);
        drives.popover.connect_show(move |_| {
            if let Some(drives) = weak.upgrade() {
                drives.refresh();
            }
        });

        drives
    }

    pub fn widget(&self) -> &gtk::MenuButton {
        &self.button
    }

    fn refresh(&self) {
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }

        let Some(connection) = self.connection.as_ref() else {
            let label = gtk::Label::new(Some("系统总线不可用"));
            label.add_css_class("dim-label");
            self.list.append(&label);
            return;
        };

        let volumes = udisks::list(connection);
        debug!(count = volumes.len(), "刷新磁盘菜单");

        if volumes.is_empty() {
            let label = gtk::Label::new(Some("没有可挂载的卷"));
            label.add_css_class("dim-label");
            self.list.append(&label);
            return;
        }

        for volume in volumes {
            self.list.append(&Self::build_row(connection, volume));
        }
    }

    fn build_row(connection: &gio::DBusConnection, volume: Volume) -> gtk::Box {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.add_css_class("volume-row");

        let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
        text.set_hexpand(true);

        let title = gtk::Label::new(Some(&volume.name));
        title.set_xalign(0.0);
        title.add_css_class("volume-name");
        text.append(&title);

        let subtitle = gtk::Label::new(Some(&volume.summary()));
        subtitle.set_xalign(0.0);
        subtitle.add_css_class("volume-detail");
        text.append(&subtitle);

        row.append(&text);

        let mounted = volume.is_mounted();
        let action = gtk::Button::builder()
            .label(if mounted { "卸载" } else { "挂载" })
            .css_classes(["flat", "small-button"])
            .build();

        let object_path = volume.object_path.clone();
        let connection = connection.clone();
        let popover = row
            .ancestor(gtk::Popover::static_type())
            .and_then(|widget| widget.downcast::<gtk::Popover>().ok());
        action.connect_clicked(move |_| {
            let result = if mounted {
                udisks::unmount(&connection, &object_path)
            } else {
                udisks::mount(&connection, &object_path).map(|_| ())
            };
            match result {
                Ok(()) => debug!(mounted, "卷操作成功"),
                Err(err) => tracing::warn!(mounted, %err, "卷操作失败（可能需要 polkit 授权）"),
            }
            if let Some(popover) = popover.as_ref() {
                popover.popdown();
            }
        });

        row.append(&action);
        row
    }
}

