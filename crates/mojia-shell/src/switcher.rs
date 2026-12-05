//! 窗口切换器（Alt-Tab）的 UI。
//!
//! 键位由合成器独占：它先打开切换器、按 Tab 推进选择、松开修饰键时提交，
//! 并通过控制面把「当前候选列表 + 选中项」推给我们。我们只负责画。
//! 这样做的原因：切换器必须是覆盖层，而"什么时候开/关"完全由合成器的键盘状态决定
//! （客户端拿不到）。
//!
//! 缩略图：选中项会异步抓一张截图（复用 `thumbnail.rs` 的 worker），
//! 抓到之前先显示应用图标，抓到的结果按窗口 id 缓存 —— 在一个 app 的
//! 多个窗口之间来回切换时不会重复截图。

use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::mpsc};

use gtk::prelude::*;
use tracing::debug;

use crate::{
    client::WindowInfo,
    thumbnail::{CapturedImage, CaptureRequest},
};

/// 缩略图最大尺寸（逻辑像素）
const THUMB_W: i32 = 320;
const THUMB_H: i32 = 200;

pub struct Switcher {
    window: gtk::Window,
    items: gtk::Box,
    capture: mpsc::Sender<CaptureRequest>,
    /// 抓过的缩略图（窗口 id → 纹理）
    cache: RefCell<HashMap<u64, gtk::gdk::Texture>>,
    /// 当前选中的窗口 id + 代次，用来丢弃过期的截图结果
    selected: RefCell<Option<u64>>,
    generation: std::cell::Cell<u64>,
}

impl Switcher {
    pub fn new(app: &gtk::Application, capture: mpsc::Sender<CaptureRequest>) -> Rc<Self> {
        let window = crate::surface::role_window(
            app,
            crate::surface::Role::Switcher,
            "mojia-switcher",
        );

        let items = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        items.add_css_class("switcher-items");
        window.set_child(Some(&items));

        Rc::new(Switcher {
            window,
            items,
            capture,
            cache: RefCell::new(HashMap::new()),
            selected: RefCell::new(None),
            generation: std::cell::Cell::new(0),
        })
    }

    /// 更新并显示/隐藏切换器。`windows` 为空表示收起。
    pub fn update(self: &Rc<Self>, windows: &[WindowInfo], selected: Option<usize>) {
        while let Some(child) = self.items.first_child() {
            self.items.remove(&child);
        }

        if windows.is_empty() {
            self.window.set_visible(false);
            *self.selected.borrow_mut() = None;
            self.generation.set(self.generation.get() + 1);
            return;
        }

        let display = gtk::prelude::WidgetExt::display(&self.window);
        let icon_theme = gtk::IconTheme::for_display(&display);

        let selected_id = selected.and_then(|index| windows.get(index)).map(|w| w.id);
        *self.selected.borrow_mut() = selected_id;

        for (index, window) in windows.iter().enumerate() {
            let card = gtk::Box::new(gtk::Orientation::Vertical, 6);
            card.add_css_class("switcher-item");
            let is_selected = Some(index) == selected;
            if is_selected {
                card.add_css_class("selected");
            }

            // 选中项优先显示缩略图；没抓到就先放图标
            let thumbnail = is_selected
                .then(|| self.cache.borrow().get(&window.id).cloned())
                .flatten();
            if let Some(texture) = thumbnail {
                let picture = gtk::Picture::for_paintable(&texture);
                picture.add_css_class("switcher-thumb");
                picture.set_size_request(THUMB_W, THUMB_H);
                card.append(&picture);
            } else {
                let icon_name = if !window.app_id.is_empty() && icon_theme.has_icon(&window.app_id)
                {
                    window.app_id.clone()
                } else {
                    "application-x-executable-symbolic".to_string()
                };
                let image = gtk::Image::from_icon_name(&icon_name);
                image.set_pixel_size(if is_selected { 96 } else { 48 });
                card.append(&image);
            }

            let title = if window.title.is_empty() {
                window.app_id.clone()
            } else {
                window.title.clone()
            };
            let label = gtk::Label::new(Some(&title));
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            label.set_max_width_chars(24);
            label.add_css_class("switcher-title");
            card.append(&label);

            self.items.append(&card);
        }

        self.window.present();

        // 选中项没有缓存就抓一张（异步）
        if let Some(id) = selected_id {
            if !self.cache.borrow().contains_key(&id) {
                if let Some(window) = windows.iter().find(|window| window.id == id) {
                    self.request_thumbnail(window.clone());
                }
            }
        }
    }

    fn request_thumbnail(self: &Rc<Self>, window: WindowInfo) {
        if window.width <= 0 || window.height <= 0 {
            return;
        }

        let generation = self.generation.get() + 1;
        self.generation.set(generation);

        let (reply_tx, reply_rx) = async_channel::bounded(1);
        // 按窗口要：合成器只渲染这个窗口自己，别的窗口和 Shell 组件都不进图
        let request = CaptureRequest {
            identifier: window.foreign_identifier.clone(),
            max_width: 480,
            max_height: 300,
            reply: reply_tx,
        };
        if self.capture.send(request).is_err() {
            return;
        }

        let this = Rc::clone(self);
        let id = window.id;
        glib::spawn_future_local(async move {
            let Ok(image) = reply_rx.recv().await else {
                return;
            };
            // 结果过期（已经切到别的窗口 / 切换器已关闭）就丢掉
            if this.generation.get() != generation || *this.selected.borrow() != Some(id) {
                debug!("切换器缩略图结果已过期，丢弃");
                return;
            }
            let texture = memory_texture(&image);
            this.cache.borrow_mut().insert(id, texture);
            // 缓存后重画一次（此时选中项还是它）
            this.repaint_selected();
        });
    }

    /// 只重画（拿到缩略图后调用）：复用 update 的逻辑但不需要新的列表
    fn repaint_selected(self: &Rc<Self>) {
        let Some(id) = *self.selected.borrow() else {
            return;
        };
        let Some(cached) = self.cache.borrow().get(&id).cloned() else {
            return;
        };

        // 选中的卡片是唯一带 .selected 的，把它的图标换成缩略图
        let mut child = self.items.first_child();
        while let Some(widget) = child {
            child = widget.next_sibling();
            if !widget.has_css_class("selected") {
                continue;
            }
            let Ok(card) = widget.downcast::<gtk::Box>() else {
                continue;
            };
            // 第一孩子是图标或图片
            if let Some(first) = card.first_child() {
                if first.is::<gtk::Image>() {
                    let picture = gtk::Picture::for_paintable(&cached);
                    picture.add_css_class("switcher-thumb");
                    picture.set_size_request(THUMB_W, THUMB_H);
                    card.remove(&first);
                    card.insert_child_after(&picture, None::<&gtk::Widget>);
                }
            }
        }
    }
}

fn memory_texture(image: &CapturedImage) -> gtk::gdk::Texture {
    gtk::gdk::MemoryTexture::new(
        image.width,
        image.height,
        gtk::gdk::MemoryFormat::R8g8b8a8,
        &glib::Bytes::from_owned(image.pixels.clone()),
        (image.width * 4) as usize,
    )
    .upcast()
}
