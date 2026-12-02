//! 侧栏：位置（XDG 目录 + 书签 + 回收站）与设备（已挂载/可见的卷）。
//!
//! 数据全部来自 `mojia_files_core`（`places` 与 `volume`），这里只负责画出来。
//! 回调放在 `Rc<RefCell<…>>` 里：窗口要等 `Rc<Window>` 建好之后才能接上真正的
//! 导航函数，所以行激活信号只捕获这个盒子。

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;
use mojia_files_core::location::Location;
use mojia_files_core::places::{places, Place};
use mojia_files_core::volume::{self, VolumeInfo};

type Activate = Rc<RefCell<Option<Box<dyn Fn(Location)>>>>;
type Eject = Rc<RefCell<Option<Box<dyn Fn(String)>>>>;

/// 侧栏控件。
pub struct Sidebar {
    root: gtk::Box,
    places_list: gtk::ListBox,
    devices_header: gtk::Label,
    devices_list: gtk::ListBox,
    places: Vec<Place>,
    devices: RefCell<Vec<VolumeInfo>>,
    on_activate: Activate,
    on_eject: Eject,
}

impl Sidebar {
    /// 建侧栏（此时还没有导航回调，见 [`Sidebar::connect`]）。
    pub fn new() -> Self {
        let places_list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Single)
            .css_classes(["navigation-sidebar"])
            .build();
        let places = places();
        for place in &places {
            places_list.append(&place_row(place));
        }

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&places_list)
            .build();

        let devices_header = gtk::Label::new(Some("设备"));
        devices_header.set_xalign(0.0);
        devices_header.add_css_class("dim-label");
        devices_header.set_margin_start(16);
        devices_header.set_margin_top(8);

        let devices_list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Single)
            .css_classes(["navigation-sidebar"])
            .build();

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&scroller);
        root.append(&devices_header);
        root.append(&devices_list);
        root.set_width_request(190);

        let sidebar = Self {
            root,
            places_list,
            devices_header,
            devices_list,
            places,
            devices: RefCell::new(Vec::new()),
            on_activate: Activate::default(),
            on_eject: Eject::default(),
        };

        {
            let places = sidebar.places.clone();
            let activate = sidebar.on_activate.clone();
            sidebar.places_list.connect_row_activated(move |_, row| {
                #[allow(clippy::cast_sign_loss)]
                let index = row.index() as usize;
                let Some(place) = places.get(index) else {
                    return;
                };
                let callback = activate.borrow();
                if let Some(callback) = callback.as_ref() {
                    callback(place.location.clone());
                }
            });
        }
        {
            let devices = sidebar.devices.clone();
            let activate = sidebar.on_activate.clone();
            sidebar.devices_list.connect_row_activated(move |_, row| {
                #[allow(clippy::cast_sign_loss)]
                let index = row.index() as usize;
                let volumes = devices.borrow();
                let Some(info) = volumes.get(index) else {
                    return;
                };
                if info.uri.is_empty() {
                    return;
                }
                if let Ok(location) = Location::parse(&info.uri) {
                    let callback = activate.borrow();
                    if let Some(callback) = callback.as_ref() {
                        callback(location);
                    }
                }
            });
        }

        sidebar.refresh_devices();
        sidebar
    }

    /// 接上导航回调。
    pub fn connect(&self, callback: impl Fn(Location) + 'static) {
        *self.on_activate.borrow_mut() = Some(Box::new(callback));
    }

    /// 接上"弹出/卸载"回调。
    pub fn connect_eject(&self, callback: impl Fn(String) + 'static) {
        *self.on_eject.borrow_mut() = Some(Box::new(callback));
    }

    /// 控件本体。
    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    /// 重新读一遍设备列表（卷插拔、挂载变化后调）。
    pub fn refresh_devices(&self) {
        while let Some(row) = self.devices_list.row_at_index(0) {
            self.devices_list.remove(&row);
        }
        let volumes = volume::volumes();
        self.devices_header.set_visible(!volumes.is_empty());
        self.devices_list.set_visible(!volumes.is_empty());
        for info in &volumes {
            self.devices_list.append(&device_row(info, &self.on_eject));
        }
        *self.devices.borrow_mut() = volumes;
    }

    /// 高亮与 `location` 相同的那一项（没有就清掉选择）。
    pub fn sync(&self, location: &Location) {
        let index = self
            .places
            .iter()
            .position(|place| place.location.uri() == location.uri());
        match index {
            Some(index) =>
            {
                #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
                if let Some(row) = self.places_list.row_at_index(index as i32) {
                    self.places_list.select_row(Some(&row));
                }
            }
            None => self.places_list.select_row(None::<&gtk::ListBoxRow>),
        }
    }
}

impl Default for Sidebar {
    fn default() -> Self {
        Self::new()
    }
}

/// 位置一行：图标 + 文字。
fn place_row(place: &Place) -> gtk::ListBoxRow {
    let icon = gtk::Image::from_icon_name(&place.icon);
    icon.set_pixel_size(16);
    let label = gtk::Label::new(Some(&place.label));
    label.set_xalign(0.0);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);

    let content = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    content.append(&icon);
    content.append(&label);

    let row = gtk::ListBoxRow::new();
    row.set_child(Some(&content));
    row.set_tooltip_text(Some(place.location.uri()));
    row
}

/// 设备一行：图标 + 名字 + （可卸载时的）弹出按钮。
fn device_row(info: &VolumeInfo, eject: &Eject) -> gtk::ListBoxRow {
    let icon = gtk::Image::from_icon_name(&info.icon);
    icon.set_pixel_size(16);
    let label = gtk::Label::new(Some(&info.name));
    label.set_xalign(0.0);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label.set_hexpand(true);

    let content = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    content.append(&icon);
    content.append(&label);

    if info.mounted && (info.can_unmount || info.can_eject) {
        let button = gtk::Button::from_icon_name("media-eject-symbolic");
        button.add_css_class("flat");
        button.set_tooltip_text(Some("弹出 / 卸载"));
        let uri = info.uri.clone();
        let callback = eject.clone();
        button.connect_clicked(move |_| {
            if let Some(callback) = callback.borrow().as_ref() {
                callback(uri.clone());
            }
        });
        content.append(&button);
    }

    let row = gtk::ListBoxRow::new();
    row.set_child(Some(&content));
    row.set_activatable(!info.uri.is_empty());
    row.set_tooltip_text(Some(if info.uri.is_empty() {
        "未挂载"
    } else {
        info.uri.as_str()
    }));
    row
}
