//! Overview 的应用网格 + 搜索。
//!
//! 这是 GNOME Overview 里最常用的那一半：全屏 overlay 上显示所有应用图标，
//! 顶部搜索框支持模糊过滤，回车/点击直接启动。
//!
//! 另一半（工作区缩放 + 窗口缩略图 + 拖拽窗口）需要合成器做自定义场景渲染，
//! 还没做——这里先把"能启动应用"这一半落地。
//!
//! 开关由合成器决定（`Mod+A`），键盘焦点由合成器交给这个 overlay（layer-shell
//! 的 `KeyboardMode::Exclusive`），所以搜索框能直接打字。

use std::{cell::RefCell, rc::Rc};

use gtk::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::client::{Client, Request};
use crate::desktop_entry::{self, DesktopEntry};

pub struct Overview {
    window: gtk::Window,
    search: gtk::SearchEntry,
    grid: gtk::FlowBox,
    apps: Rc<RefCell<Vec<DesktopEntry>>>,
    client: Client,
}

impl Overview {
    pub fn new(app: &gtk::Application, client: Client) -> Rc<Self> {
        let window = gtk::Window::builder()
            .application(app)
            .decorated(false)
            .build();
        window.add_css_class("mojia-overview");

        window.init_layer_shell();
        window.set_namespace(Some("mojia-overview"));
        window.set_layer(Layer::Overlay);
        // 打字需要键盘，所以必须是 Exclusive
        window.set_keyboard_mode(KeyboardMode::Exclusive);
        window.set_exclusive_zone(0);
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            window.set_anchor(edge, true);
        }

        // 上半屏留给合成器画的窗口缩略图（我们不画背景）
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("overview-root");
        root.set_margin_bottom(24);
        root.set_margin_start(60);
        root.set_margin_end(60);

        let spacer = gtk::Box::new(gtk::Orientation::Vertical, 0);
        spacer.set_vexpand(true);
        root.append(&spacer);

        let panel = gtk::Box::new(gtk::Orientation::Vertical, 12);
        panel.add_css_class("overview-grid-panel");

        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some("搜索应用…"));
        search.add_css_class("overview-search");
        search.set_width_request(420);
        search.set_halign(gtk::Align::Center);
        panel.append(&search);

        let grid = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .homogeneous(true)
            .row_spacing(12)
            .column_spacing(12)
            .valign(gtk::Align::Start)
            .halign(gtk::Align::Center)
            .margin_top(12)
            .margin_bottom(12)
            .build();

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .min_content_height(230)
            .max_content_height(230)
            .child(&grid)
            .build();
        panel.append(&scroller);
        root.append(&panel);

        window.set_child(Some(&root));

        let overview = Rc::new(Overview {
            window,
            search,
            grid,
            apps: Rc::new(RefCell::new(Vec::new())),
            client,
        });

        Overview::install_handlers(&overview);
        overview
    }

    fn install_handlers(this: &Rc<Self>) {
        // 搜索框内容变化 → 重新过滤
        let weak = Rc::downgrade(this);
        this.search.connect_search_changed(move |_| {
            if let Some(overview) = weak.upgrade() {
                overview.rebuild_grid();
            }
        });

        // 回车启动第一个匹配项
        let weak = Rc::downgrade(this);
        this.search.connect_activate(move |_| {
            if let Some(overview) = weak.upgrade() {
                overview.launch_first_match();
            }
        });

        // Esc 关闭
        let controller = gtk::EventControllerKey::new();
        let client = this.client.clone();
        let weak = Rc::downgrade(this);
        controller.connect_key_pressed(move |_, key, _, _| {
            match key {
                gtk::gdk::Key::Escape => {
                    client.request(&Request::CloseOverview);
                    if let Some(overview) = weak.upgrade() {
                        overview.window.set_visible(false);
                    }
                    glib::Propagation::Stop
                }
                gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter => {
                    if let Some(overview) = weak.upgrade() {
                        overview.launch_first_match();
                    }
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        });
        this.window.add_controller(controller);
    }

    pub fn set_open(&self, open: bool) {
        if open {
            // 每次打开都重新扫描（应用可能刚装上）
            *self.apps.borrow_mut() = desktop_entry::scan_all();
            tracing::debug!(apps = self.apps.borrow().len(), "打开 Overview");
            self.search.set_text("");
            self.rebuild_grid();
            self.window.present();
            self.search.grab_focus();
        } else {
            self.window.set_visible(false);
        }
    }

    fn matches(&self) -> Vec<DesktopEntry> {
        let query = self.search.text().to_string().to_lowercase();
        self.apps
            .borrow()
            .iter()
            .filter(|app| {
                if query.is_empty() {
                    return true;
                }
                app.name.to_lowercase().contains(&query)
                    || app.id.to_lowercase().contains(&query)
            })
            .cloned()
            .collect()
    }

    fn rebuild_grid(&self) {
        while let Some(child) = self.grid.first_child() {
            self.grid.remove(&child);
        }

        let matches = self.matches();
        if matches.is_empty() {
            let empty = gtk::Label::new(Some("没有匹配的应用"));
            empty.add_css_class("overview-empty");
            self.grid.append(&empty);
            return;
        }

        let display = gtk::prelude::WidgetExt::display(&self.window);
        let icon_theme = gtk::IconTheme::for_display(&display);

        for app in matches {
            let button = gtk::Button::new();
            button.add_css_class("overview-app");

            let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
            let icon_name = app
                .icon
                .clone()
                .filter(|icon| icon_theme.has_icon(icon))
                .unwrap_or_else(|| "application-x-executable-symbolic".to_string());
            let image = gtk::Image::from_icon_name(&icon_name);
            image.set_pixel_size(56);
            content.append(&image);

            let label = gtk::Label::new(Some(&app.name));
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            label.set_max_width_chars(14);
            label.add_css_class("overview-app-name");
            content.append(&label);

            button.set_child(Some(&content));
            button.set_tooltip_text(Some(&app.id));

            let client = self.client.clone();
            let id = app.id.clone();
            button.connect_clicked(move |_| {
                if let Some(entry) = desktop_entry::find(&id) {
                    if let Err(err) = entry.launch() {
                        tracing::warn!(%err, %id, "启动失败");
                    }
                }
                client.request(&Request::CloseOverview);
            });

            self.grid.append(&button);
        }
    }

    fn launch_first_match(&self) {
        let query = self.search.text().to_string();
        let Some(app) = self.matches().into_iter().next() else {
            return;
        };
        tracing::debug!(app = %app.name, %query, "从 Overview 启动应用");
        if let Err(err) = app.launch() {
            tracing::warn!(%err, "启动失败");
        }
        self.client.request(&Request::CloseOverview);
        self.window.set_visible(false);
    }
}
