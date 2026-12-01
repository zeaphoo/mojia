//! 侧栏：主目录、XDG 目录、文件系统、回收站。
//!
//! 数据全部来自 `mojia_files_core::places`（XDG 名是本地化的，本机是"桌面/下载/…"），
//! 这里只负责画出来。回调放在 `Rc<RefCell<…>>` 里：窗口要等 `Rc<Window>` 建好之后
//! 才能接上真正的导航函数，所以行激活信号只捕获这个盒子。

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;
use mojia_files_core::location::Location;
use mojia_files_core::places::{places, Place};

type Activate = Rc<RefCell<Option<Box<dyn Fn(Location)>>>>;

/// 侧栏控件。
pub struct Sidebar {
    root: gtk::Box,
    list: gtk::ListBox,
    places: Vec<Place>,
    on_activate: Activate,
}

impl Sidebar {
    /// 建侧栏（此时还没有导航回调，见 [`Sidebar::connect`]）。
    pub fn new() -> Self {
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Single)
            .css_classes(["navigation-sidebar"])
            .build();

        let places = places();
        for place in &places {
            list.append(&row(place));
        }

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&list)
            .build();

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&scroller);
        root.set_width_request(190);

        list.select_row(None::<&gtk::ListBoxRow>);
        let on_activate: Activate = Rc::new(RefCell::new(None));
        let places_for_callback = places.clone();
        let activate = on_activate.clone();
        list.connect_row_activated(move |_, row| {
            #[allow(clippy::cast_sign_loss)]
            let index = row.index() as usize;
            let Some(place) = places_for_callback.get(index) else {
                return;
            };
            let callback = activate.borrow();
            if let Some(callback) = callback.as_ref() {
                callback(place.location.clone());
            }
        });

        Self {
            root,
            list,
            places,
            on_activate,
        }
    }

    /// 接上导航回调。
    pub fn connect(&self, callback: impl Fn(Location) + 'static) {
        *self.on_activate.borrow_mut() = Some(Box::new(callback));
    }

    /// 控件本体。
    pub fn widget(&self) -> &gtk::Box {
        &self.root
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
                if let Some(row) = self.list.row_at_index(index as i32) {
                    self.list.select_row(Some(&row));
                }
            }
            None => self.list.select_row(None::<&gtk::ListBoxRow>),
        }
    }
}

impl Default for Sidebar {
    fn default() -> Self {
        Self::new()
    }
}

/// 一行：图标 + 文字。
fn row(place: &Place) -> gtk::ListBoxRow {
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
