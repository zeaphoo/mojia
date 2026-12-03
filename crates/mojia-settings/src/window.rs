//! 设置窗口：左侧栏 + 右侧 pane + 搜索 + 深链接 + 截图模式。
//!
//! 为什么是普通 toplevel 而不是 layer-shell（docs/22 §2.2）：要能并排、能被 Alt-Tab、
//! 能被截图/录屏，并且在别的桌面（GNOME / Xvfb）里也能跑起来做回归。

use std::cell::Cell;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use mojia_settings_core::panes::{self, PaneGroup};
use mojia_settings_core::{catalog, search};

use crate::store::GioStore;
use crate::widget::Ctx;
use crate::Launch;

pub struct Window {
    pub window: gtk::ApplicationWindow,
    stack: gtk::Stack,
    sidebar: gtk::ListBox,
    search: gtk::SearchEntry,
    results: gtk::ListBox,
    toast_msg: Rc<dyn Fn(&str)>,
    /// 键 ID → 行（搜索跳转用）
    rows: HashMap<&'static str, gtk::Widget>,
    /// 当前 pane（清空搜索时回到这里）
    current: Cell<&'static str>,
    /// 程序化改选中时抑制回调
    syncing: Cell<bool>,
}

impl Window {
    pub fn build(app: &gtk::Application, store: Rc<GioStore>) -> Rc<Self> {
        install_css();

        let window = gtk::ApplicationWindow::builder()
            .application(app)
            .title("设置")
            .default_width(980)
            .default_height(720)
            .build();
        window.add_css_class("settings-window");

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        window.set_child(Some(&root));

        let body = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        body.set_vexpand(true);
        root.append(&body);

        // ---- 侧栏 --------------------------------------------------------
        let sidebar_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
        sidebar_box.add_css_class("sidebar");
        sidebar_box.set_size_request(264, -1);

        let brand = gtk::Label::builder().label("设置").xalign(0.0).build();
        brand.add_css_class("sidebar-brand");
        brand.set_margin_top(18);
        brand.set_margin_start(18);
        brand.set_margin_end(18);

        let search_entry = gtk::SearchEntry::new();
        search_entry.set_placeholder_text(Some("搜索设置"));
        search_entry.add_css_class("sidebar-search");
        search_entry.set_margin_start(12);
        search_entry.set_margin_end(12);

        let sidebar = gtk::ListBox::new();
        sidebar.add_css_class("sidebar-list");
        sidebar.set_selection_mode(gtk::SelectionMode::Single);

        let sidebar_scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .vexpand(true)
            .child(&sidebar)
            .build();

        sidebar_box.append(&brand);
        sidebar_box.append(&search_entry);
        sidebar_box.append(&sidebar_scrolled);

        let separator = gtk::Separator::new(gtk::Orientation::Vertical);

        // ---- 右侧内容 ----------------------------------------------------
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.set_hexpand(true);

        let stack = gtk::Stack::new();
        stack.set_transition_type(gtk::StackTransitionType::Crossfade);
        stack.set_transition_duration(120);
        stack.set_vexpand(true);
        stack.set_hexpand(true);
        content.append(&stack);

        // toast（"已应用：深色"这种即时反馈）
        let toast_label = gtk::Label::builder().xalign(0.0).build();
        toast_label.add_css_class("toast-label");
        let toast = gtk::Revealer::new();
        toast.set_transition_type(gtk::RevealerTransitionType::SlideUp);
        toast.set_child(Some(&toast_label));
        toast.add_css_class("toast");
        toast.set_margin_start(24);
        toast.set_margin_end(24);
        toast.set_margin_bottom(18);
        content.append(&toast);

        body.append(&sidebar_box);
        body.append(&separator);
        body.append(&content);

        // ---- 搜索结果的容器 ----------------------------------------------
        let results = gtk::ListBox::new();
        results.add_css_class("results-list");
        results.set_selection_mode(gtk::SelectionMode::None);
        let results_scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&results)
            .build();
        stack.add_named(&results_scrolled, Some(SEARCH_PAGE));

        // ---- toast 回调（panes 也要用，所以在建 panel 之前造好）----------
        let toast_msg = make_toast(&toast_label, &toast);

        // ---- 侧栏条目 ----------------------------------------------------
        let display = gtk::gdk::Display::default();
        let icon_theme = display.as_ref().map(gtk::IconTheme::for_display);
        for group in PaneGroup::ALL {
            let in_group: Vec<_> = panes::panes().iter().filter(|p| p.group == group).collect();
            if in_group.is_empty() {
                continue;
            }

            let header = gtk::ListBoxRow::new();
            header.set_selectable(false);
            header.set_activatable(false);
            let label = gtk::Label::builder().label(group.title_zh()).xalign(0.0).build();
            label.add_css_class("sidebar-group");
            header.set_child(Some(&label));
            sidebar.append(&header);

            for pane in in_group {
                let row = gtk::ListBoxRow::new();
                row.set_widget_name(pane.id);

                let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 12);
                row_box.add_css_class("sidebar-row");
                if let Some(theme) = &icon_theme {
                    if theme.has_icon(pane.icon) {
                        let icon = gtk::Image::from_icon_name(pane.icon);
                        icon.set_pixel_size(16);
                        row_box.append(&icon);
                    }
                }
                let label = gtk::Label::builder().label(pane.title_zh).xalign(0.0).build();
                row_box.append(&label);

                if !pane.status.is_ready() {
                    // 已规划但没实装：列出来但点不动（不隐藏，用户能看见这台机器将来能配什么）
                    let badge = gtk::Label::builder()
                        .label(pane.status.badge())
                        .xalign(1.0)
                        .hexpand(true)
                        .build();
                    badge.add_css_class("pane-badge");
                    row_box.append(&badge);
                    row.set_selectable(false);
                    row.set_activatable(false);
                    row.set_sensitive(false);
                    row.set_tooltip_text(Some(&format!(
                        "{} 里实装",
                        pane.status.badge()
                    )));
                }

                row.set_child(Some(&row_box));
                sidebar.append(&row);
            }
        }

        // ---- 各 pane（只给已实装的建页面）-------------------------------
        let mut rows: HashMap<&'static str, gtk::Widget> = HashMap::new();
        for pane in panes::ready_panes() {
            let pane_rows = Rc::new(RefCell::new(Vec::new()));
            let ctx = Ctx {
                store: store.clone(),
                window: window.clone(),
                toast: toast_msg.clone(),
                rows: pane_rows.clone(),
            };
            match crate::panes::build(pane.id, &ctx) {
                Some(page) => {
                    for (id, widget) in pane_rows.borrow().iter() {
                        rows.insert(*id, widget.clone());
                    }
                    stack.add_named(&page, Some(pane.id));
                }
                None => {
                    // 登记了 Ready 却没写 build()：开发期的错误，界面上留个空页而不是崩
                    tracing::warn!(pane = pane.id, "Ready 面板没有实现");
                    stack.add_named(&placeholder(pane), Some(pane.id));
                }
            }
        }

        let first = panes::ready_panes().next().map(|pane| pane.id).unwrap_or("about");
        let win = Rc::new(Self {
            window,
            stack,
            sidebar,
            search: search_entry,
            results,
            toast_msg,
            rows,
            current: Cell::new(first),
            syncing: Cell::new(false),
        });

        // 侧栏选中 → 切 pane
        {
            let weak = Rc::downgrade(&win);
            win.sidebar.connect_row_selected(move |_, row| {
                let Some(row) = row else { return };
                let Some(win) = weak.upgrade() else { return };
                if win.syncing.get() {
                    return;
                }
                let id = row.widget_name().to_string();
                if panes::pane(&id).is_some() {
                    win.show_pane(&id);
                }
            });
        }

        // 搜索
        {
            let weak = Rc::downgrade(&win);
            win.search.connect_search_changed(move |entry| {
                let Some(win) = weak.upgrade() else { return };
                let text = entry.text();
                win.show_search(&text);
            });
        }

        win.show_pane(first);
        win
    }

    /// 切 pane，并让侧栏选中项跟上（不触发回调）。
    pub fn show_pane(self: &Rc<Self>, id: &str) {
        let Some(pane) = panes::pane(id) else { return };
        if !pane.status.is_ready() {
            (self.toast_msg)(&format!("「{}」在 {} 里实装", pane.title_zh, pane.status.badge()));
            return;
        }
        self.current.set(pane.id);
        self.stack.set_visible_child_name(pane.id);

        self.syncing.set(true);
        let mut index = 0;
        while let Some(row) = self.sidebar.row_at_index(index) {
            if row.widget_name() == pane.id {
                self.sidebar.select_row(Some(&row));
                break;
            }
            index += 1;
        }
        self.syncing.set(false);

        // 搜索框里还留着上一条查询的话，切 pane 时清掉
        if !self.search.text().is_empty() {
            self.search.set_text("");
        }
    }

    fn show_search(self: &Rc<Self>, query: &str) {
        while let Some(child) = self.results.first_child() {
            self.results.remove(&child);
        }

        let query = query.trim();
        if query.is_empty() {
            self.stack.set_visible_child_name(self.current.get());
            return;
        }

        let hits = search::search(query);
        if hits.is_empty() {
            let row = gtk::ListBoxRow::new();
            row.set_selectable(false);
            row.set_activatable(false);
            let empty = gtk::Label::builder()
                .label(format!("没有找到「{query}」\n换个词试试：字体、深色、时钟、关于"))
                .xalign(0.0)
                .wrap(true)
                .build();
            empty.add_css_class("dim-label");
            empty.set_margin_top(28);
            empty.set_margin_start(16);
            row.set_child(Some(&empty));
            self.results.append(&row);
        }

        for hit in hits {
            let row = gtk::ListBoxRow::new();
            row.set_activatable(true);

            let row_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
            row_box.set_margin_top(8);
            row_box.set_margin_bottom(8);
            row_box.set_margin_start(14);
            row_box.set_margin_end(14);

            let title = gtk::Label::builder().label(hit.title).xalign(0.0).build();
            title.add_css_class("row-title");

            let where_ = if hit.pane.status.is_ready() {
                hit.pane.title_zh.to_string()
            } else {
                format!("{}（{} 实装）", hit.pane.title_zh, hit.pane.status.badge())
            };
            let subtitle = gtk::Label::builder()
                .label(format!("{where_} · {}", hit.subtitle))
                .xalign(0.0)
                .wrap(true)
                .build();
            subtitle.add_css_class("row-subtitle");
            subtitle.add_css_class("dim-label");

            row_box.append(&title);
            row_box.append(&subtitle);
            row.set_child(Some(&row_box));

            let weak = Rc::downgrade(self);
            let pane_id = hit.pane.id;
            let ready = hit.pane.status.is_ready();
            let key_id = hit.key_id();
            row.connect_activate(move |_| {
                let Some(win) = weak.upgrade() else { return };
                if !ready {
                    win.show_pane(pane_id); // 会弹「S3 实装」的提示
                    return;
                }
                win.show_pane(pane_id);
                if let Some(key_id) = key_id {
                    let win = win.clone();
                    glib::idle_add_local_once(move || win.highlight(key_id));
                }
            });

            self.results.append(&row);
        }

        self.stack.set_visible_child_name(SEARCH_PAGE);
    }

    /// 跳到某一行并高亮一下：`--highlight=<键 ID>` 和搜索结果共用。
    pub fn highlight(self: &Rc<Self>, key_id: &'static str) {
        let Some(widget) = self.rows.get(key_id).cloned() else { return };
        if let Some(key) = catalog::find(key_id) {
            self.show_pane(key.pane);
        }
        widget.grab_focus();
        scroll_to(&widget);
        widget.add_css_class("highlighted");
        glib::timeout_add_local_once(Duration::from_millis(1600), move || {
            widget.remove_css_class("highlighted");
        });
    }

    /// 应用一次启动参数（首次激活和第二实例都走这里）。
    pub fn apply(self: &Rc<Self>, launch: &Launch) {
        if let Some(id) = &launch.pane {
            if panes::pane(id).is_some() {
                self.show_pane(id);
            } else if !id.is_empty() {
                (self.toast_msg)(&format!("没有这个面板：{id}"));
            }
        }

        if let Some((width, height)) = launch.size {
            self.window.set_default_size(width, height);
        }

        self.window.present();

        if let Some(key_id) = &launch.highlight {
            match catalog::find(key_id) {
                Some(key) => {
                    self.show_pane(key.pane);
                    let me = self.clone();
                    glib::idle_add_local_once(move || me.highlight(key.id));
                }
                None => (self.toast_msg)(&format!("没有这个设置项：{key_id}")),
            }
        }
    }

    /// 进程内截图（`GtkWidgetPaintable` + `GskRenderer`），不依赖合成器。
    ///
    /// Xvfb 里也能出图——这样设置中心可以像 `mojia-web` 一样做无头回归。
    pub fn capture(&self, path: &Path) -> Result<(), String> {
        let widget: &gtk::Widget = self.window.upcast_ref();
        let width = widget.width();
        let height = widget.height();
        if width <= 1 || height <= 1 {
            return Err(format!("窗口还没完成布局（{width}×{height}）"));
        }

        let paintable = gtk::WidgetPaintable::new(Some(widget));
        let snapshot = gtk::Snapshot::new();
        paintable.snapshot(&snapshot, f64::from(width), f64::from(height));
        let node = snapshot.to_node().ok_or("场景为空（没有可绘制内容）")?;

        let native: &gtk::Native = self.window.upcast_ref();
        let renderer = native.renderer().ok_or("窗口没有渲染器")?;
        let viewport = gtk::graphene::Rect::new(0.0, 0.0, width as f32, height as f32);
        let texture = renderer.render_texture(&node, Some(&viewport));
        texture.save_to_png(path).map_err(|err| err.to_string())
    }
}

const SEARCH_PAGE: &str = "__search";

fn make_toast(label: &gtk::Label, revealer: &gtk::Revealer) -> Rc<dyn Fn(&str)> {
    let label = label.clone();
    let revealer = revealer.clone();
    let generation = Rc::new(Cell::new(0u32));
    Rc::new(move |message: &str| {
        let current = generation.get() + 1;
        generation.set(current);
        label.set_text(message);
        revealer.set_reveal_child(true);

        let revealer = revealer.clone();
        let generation = generation.clone();
        glib::timeout_add_local_once(Duration::from_millis(2400), move || {
            if generation.get() == current {
                revealer.set_reveal_child(false);
            }
        });
    })
}

/// 把焦点行滚进视野（`grab_focus` 不保证滚动）。
fn scroll_to(widget: &gtk::Widget) {
    let mut parent = widget.parent();
    while let Some(current) = parent {
        if let Some(scrolled) = current.downcast_ref::<gtk::ScrolledWindow>() {
            let Some(bounds) = widget.compute_bounds(scrolled) else { return };
            let adjustment = scrolled.vadjustment();
            let max = (adjustment.upper() - adjustment.page_size()).max(adjustment.lower());
            let target = (f64::from(bounds.y()) - 48.0).clamp(adjustment.lower(), max);
            adjustment.set_value(target);
            return;
        }
        parent = current.parent();
    }
}

fn placeholder(pane: &panes::PaneDef) -> gtk::Widget {
    let (scrolled, content) = crate::widget::page();
    crate::widget::pane_header(&content, pane.title_zh, "这一页还没实装（见 docs/22 §6 的 S1–S4）。");
    scrolled.upcast()
}

fn install_css() {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(crate::STYLE);
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

