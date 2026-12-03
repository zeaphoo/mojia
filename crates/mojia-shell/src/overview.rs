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

use crate::client::{Client, Request};
use crate::desktop_entry::{self, DesktopEntry};
use crate::search::{self, SearchSettings};
use mojia_settings_core::search::Hit;

pub struct Overview {
    window: gtk::Window,
    search: gtk::SearchEntry,
    /// 应用结果（FlowBox）+ 设置结果（ListBox），两段各自有标题
    apps_header: gtk::Label,
    grid: gtk::FlowBox,
    settings_header: gtk::Label,
    settings_list: gtk::ListBox,
    apps: Rc<RefCell<Vec<DesktopEntry>>>,
    /// 预览/调试用：`MOJIA_OVERVIEW_QUERY` 让概览一打开就带着查询词。
    /// 只给 `scripts/overview-preview.sh` 用（无合成器截图回归），正式会话里为空。
    preview_query: Option<String>,
    /// 每次打开概览时重新读：改完设置不用重启 Shell
    search_settings: Rc<RefCell<SearchSettings>>,
    client: Client,
}

impl Overview {
    pub fn new(app: &gtk::Application, client: Client) -> Rc<Self> {
        // Overview = 全屏覆盖层；合成器会把键盘焦点交给它（搜索框要打字）
        let window = crate::surface::role_window(app, crate::surface::Role::Overview, "mojia-overview");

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
        search.set_placeholder_text(Some("搜索应用与设置…"));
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

        let apps_header = section_header("应用");
        let settings_header = section_header("设置");

        let settings_list = gtk::ListBox::new();
        settings_list.add_css_class("overview-settings");
        settings_list.set_selection_mode(gtk::SelectionMode::None);
        settings_list.set_show_separators(true);

        let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
        content.append(&apps_header);
        content.append(&grid);
        content.append(&settings_header);
        content.append(&settings_list);
        apps_header.set_visible(false);
        settings_header.set_visible(false);

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .min_content_height(230)
            .max_content_height(430)
            .child(&content)
            .build();
        panel.append(&scroller);
        root.append(&panel);

        window.set_child(Some(&root));

        let overview = Rc::new(Overview {
            window,
            search,
            apps_header,
            grid,
            settings_header,
            settings_list,
            apps: Rc::new(RefCell::new(Vec::new())),
            search_settings: Rc::new(RefCell::new(SearchSettings::load())),
            preview_query: std::env::var("MOJIA_OVERVIEW_QUERY").ok().filter(|q| !q.is_empty()),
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

        // Esc 关闭 / 回车启动。
        //
        // **捕获阶段**：气泡阶段轮不到我们 —— GtkSearchEntry 自己会把 Esc（清空搜索框）
        // 和回车消费掉，控制器的回调永远不来（同一个坑在锁屏的按键日志上也踩过）。
        let controller = gtk::EventControllerKey::new();
        controller.set_propagation_phase(gtk::PropagationPhase::Capture);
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
            *self.search_settings.borrow_mut() = SearchSettings::load();
            tracing::debug!(apps = self.apps.borrow().len(), "打开 Overview");
            self.search.set_text(self.preview_query.as_deref().unwrap_or(""));
            self.rebuild_grid();
            self.window.present();
            self.search.grab_focus();
        } else {
            self.window.set_visible(false);
        }
    }

    fn matches(&self) -> Vec<DesktopEntry> {
        let query = self.search.text().trim().to_lowercase();
        let settings = *self.search_settings.borrow();
        if !settings.apps {
            return Vec::new();
        }
        self.apps
            .borrow()
            .iter()
            .filter(|app| {
                search::matches(&app.name, &query, settings.mode)
                    || search::matches(&app.id, &query, settings.mode)
            })
            .cloned()
            .collect()
    }

    /// 设置项命中（空查询不显示设置——否则一打开概览就是一堆设置行）。
    fn settings_matches(&self) -> Vec<Hit> {
        let query = self.search.text().trim().to_string();
        let settings = *self.search_settings.borrow();
        if !settings.settings || query.is_empty() {
            return Vec::new();
        }
        search::settings_hits(&query, settings.limit)
    }

    fn rebuild_grid(&self) {
        while let Some(child) = self.grid.first_child() {
            self.grid.remove(&child);
        }
        while let Some(child) = self.settings_list.first_child() {
            self.settings_list.remove(&child);
        }

        let matches = self.matches();
        let hits = self.settings_matches();

        self.apps_header.set_visible(!matches.is_empty() && !hits.is_empty());
        self.settings_header.set_visible(!hits.is_empty());
        self.grid.set_visible(!matches.is_empty());

        if matches.is_empty() && hits.is_empty() {
            let empty = gtk::Label::new(Some("没有匹配的结果"));
            empty.add_css_class("overview-empty");
            self.grid.append(&empty);
            self.grid.set_visible(true);
            return;
        }

        self.render_apps(matches);
        self.render_settings(hits);
    }

    fn render_apps(&self, matches: Vec<DesktopEntry>) {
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

    /// 设置结果：一行标题（键名或面板名）+ 一行面包屑（面板 › 分组）。
    fn render_settings(&self, hits: Vec<Hit>) {
        for hit in hits {
            let row = gtk::ListBoxRow::new();
            row.add_css_class("overview-setting");

            let content = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            content.set_margin_top(6);
            content.set_margin_bottom(6);
            content.set_margin_start(10);
            content.set_margin_end(10);

            let image = gtk::Image::from_icon_name("preferences-system-symbolic");
            image.set_pixel_size(20);
            image.set_valign(gtk::Align::Center);
            content.append(&image);

            let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
            text.set_hexpand(true);
            let title = gtk::Label::builder().label(hit.title).xalign(0.0).build();
            title.add_css_class("overview-setting-title");
            let crumb = match hit.key {
                Some(key) => {
                    let section = mojia_settings_core::panes::section(hit.pane.id, key.section)
                        .map(|section| section.title_zh)
                        .unwrap_or_default();
                    if section.is_empty() || section == hit.pane.title_zh {
                        hit.pane.title_zh.to_string()
                    } else {
                        format!("{} › {section}", hit.pane.title_zh)
                    }
                }
                None => hit.pane.title_zh.to_string(),
            };
            text.append(&title);
            // 整页命中（蓝牙这种没有键的面板）时标题和面包屑一样，重复一遍没意义
            if crumb != hit.title {
                let subtitle = gtk::Label::builder().label(crumb).xalign(0.0).build();
                subtitle.add_css_class("overview-setting-crumb");
                text.append(&subtitle);
            }
            content.append(&text);

            let open = gtk::Label::new(Some("打开"));
            open.add_css_class("overview-setting-open");
            open.set_valign(gtk::Align::Center);
            content.append(&open);

            row.set_child(Some(&content));

            let client = self.client.clone();
            let pane = hit.pane.id;
            let key = hit.key_id();
            row.connect_activate(move |_| {
                if let Err(err) = search::open_pane(pane, key) {
                    tracing::warn!(%err, pane, "打开设置失败");
                }
                client.request(&Request::CloseOverview);
            });

            self.settings_list.append(&row);
        }
    }

    /// 回车：先应用，没应用就打开第一条设置结果。
    fn launch_first_match(&self) {
        let query = self.search.text().to_string();

        if let Some(app) = self.matches().into_iter().next() {
            tracing::debug!(app = %app.name, %query, "从 Overview 启动应用");
            if let Err(err) = app.launch() {
                tracing::warn!(%err, "启动失败");
            }
            self.client.request(&Request::CloseOverview);
            self.window.set_visible(false);
            return;
        }

        if let Some(hit) = self.settings_matches().into_iter().next() {
            tracing::debug!(pane = hit.pane.id, key = ?hit.key_id(), %query, "从 Overview 打开设置");
            if let Err(err) = search::open_pane(hit.pane.id, hit.key_id()) {
                tracing::warn!(%err, "打开设置失败");
            }
            self.client.request(&Request::CloseOverview);
            self.window.set_visible(false);
        }
    }
}

/// 段标题（只在两段都有结果时显示，避免"应用"下面空着）。
fn section_header(text: &str) -> gtk::Label {
    let label = gtk::Label::builder().label(text).xalign(0.0).build();
    label.add_css_class("overview-section-title");
    label.set_margin_start(6);
    label.set_margin_top(4);
    label
}
