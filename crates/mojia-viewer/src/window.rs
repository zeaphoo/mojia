//! 主窗口：headerbar（翻页 / 缩放 / 胶片条 / 打开）+ 画布 + 胶片条 + 状态栏。
//!
//! 强引用纪律：控件回调只拿 `Weak`，`ApplicationWindow` 只存 `glib::WeakRef`，
//! 真正的 `Rc<Window>` 由 `main` 持有（V0 踩过的坑，见 `docs/24` §18.4 ①）。

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use mojia_image_core::doc::{Document, Edit};
use mojia_image_core::nav::{self, Siblings};
use mojia_image_core::view::{View, Zoom};

use crate::artwork::{Artwork, Painted};
use crate::canvas::{Canvas, Tool, ZOOM_STEP};
use crate::filmstrip::Filmstrip;
use crate::loader::{LoadEvent, Loader};
use crate::markbar::{MarkBar, MarkBarEvent};
use crate::surface;

/// 相邻预载的预览长边（翻页时先顶上；24MP 源约 11 MB）。
pub const PEEK_LONG_EDGE: u32 = 2048;
/// 胶片条缩略图长边。
pub const THUMB_LONG_EDGE: u32 = 128;
/// 胶片条预取半径（当前前后各几张）。
const THUMB_RADIUS: usize = 12;

/// 动作回调（拿 `&Rc<Window>`，避免在闭包里重复写 Weak 处理）。
type ActionHandler = fn(&Rc<Window>);

pub struct Window {
    window: glib::WeakRef<gtk::ApplicationWindow>,
    canvas: Canvas,
    spinner: gtk::Spinner,
    title: gtk::Label,
    subtitle: gtk::Label,
    status: gtk::Label,
    prev_button: gtk::Button,
    next_button: gtk::Button,
    filmstrip: Filmstrip,
    strip_button: gtk::ToggleButton,
    markbar: Rc<MarkBar>,
    text_popover: gtk::Popover,
    text_entry: gtk::Entry,
    annotate_action: gtk::gio::SimpleAction,
    /// 文字输入要落在哪个成片坐标
    text_point: RefCell<Option<mojia_image_core::Point>>,
    /// `--annotate` 在等图加载完（文档还没建，进不了标注模式）
    annotate_pending: Cell<bool>,
    siblings: RefCell<Siblings>,
    generation: Cell<u64>,
    loader: Loader,
    /// 相邻图的预览（`Artwork` 里是 cairo 布局的字节，翻到时才变成 surface）
    peeks: RefCell<Vec<(PathBuf, Artwork)>>,
    /// 当前文档（源文件 + 几何 + 标注 + 撤销栈）。几何/标注语义全在 core。
    /// 与画布共享同一个 `Rc`：画布要直接改标注（画/拖/删），窗口要读它刷新界面。
    doc: Rc<RefCell<Option<Document>>>,
    action_group: gtk::gio::SimpleActionGroup,
    undo_action: gtk::gio::SimpleAction,
    redo_action: gtk::gio::SimpleAction,
    crop_action: gtk::gio::SimpleAction,
    save_action: gtk::gio::SimpleAction,
    save_as_action: gtk::gio::SimpleAction,
    copy_action: gtk::gio::SimpleAction,
    /// 当前图对应的渲染结果（导出/复制时用；与画布共用同一份 levels）
    painted: RefCell<Option<Rc<Painted>>>,
    /// 状态栏临时消息的"代号"（过期的定时器不许把新消息清掉）
    toast: Cell<u64>,
}

impl Window {
    pub fn new(app: &gtk::Application) -> Rc<Self> {
        let window = gtk::ApplicationWindow::builder()
            .application(app)
            .title("图片查看器")
            .default_width(1100)
            .default_height(760)
            .build();
        window.add_css_class("viewer-window");

        // ---- headerbar ----
        let header = gtk::HeaderBar::new();
        let prev_button = icon_button("go-previous-symbolic", "上一张（←）");
        let next_button = icon_button("go-next-symbolic", "下一张（→）");
        let zoom_out = icon_button("zoom-out-symbolic", "缩小（-）");
        let zoom_in = icon_button("zoom-in-symbolic", "放大（+）");
        let fit_button = icon_button("zoom-fit-best-symbolic", "适应窗口 / 100%（双击画面）");
        let strip_button = toggle_button("view-grid-symbolic", "胶片条");
        strip_button.set_active(true);
        let open_button = icon_button("folder-open-symbolic", "打开（Ctrl+O）");
        let menu_button = gtk::MenuButton::new();
        menu_button.set_icon_name("open-menu-symbolic");
        menu_button.set_tooltip_text(Some("编辑"));
        menu_button.add_css_class("flat");

        let title = gtk::Label::new(Some("mojia-viewer"));
        title.add_css_class("viewer-title");
        title.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        let subtitle = gtk::Label::new(None);
        subtitle.add_css_class("viewer-subtitle");
        subtitle.set_visible(false);
        let title_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        title_box.set_valign(gtk::Align::Center);
        title_box.append(&title);
        title_box.append(&subtitle);

        header.pack_start(&prev_button);
        header.pack_start(&next_button);
        header.set_title_widget(Some(&title_box));
        header.pack_end(&menu_button);
        header.pack_end(&open_button);
        header.pack_end(&strip_button);
        header.pack_end(&fit_button);
        header.pack_end(&zoom_in);
        header.pack_end(&zoom_out);

        // ---- 画布 + 标注工具条 + 解码中 ----
        let canvas = Canvas::new();
        let doc_handle: Rc<RefCell<Option<Document>>> = Rc::new(RefCell::new(None));
        canvas.set_document(Rc::clone(&doc_handle));
        let markbar = MarkBar::new();
        let spinner = gtk::Spinner::new();
        spinner.set_visible(false);
        spinner.set_halign(gtk::Align::Center);
        spinner.set_valign(gtk::Align::Center);
        spinner.set_size_request(36, 36);
        spinner.add_css_class("viewer-spinner");
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(canvas.widget()));
        overlay.add_overlay(&spinner);
        overlay.add_overlay(markbar.widget());
        overlay.set_vexpand(true);

        // ---- 文字/序号输入（点一下就弹出的 popover）----
        let text_entry = gtk::Entry::new();
        text_entry.set_placeholder_text(Some("输入文字，回车确认"));
        text_entry.set_width_chars(18);
        let text_popover = gtk::Popover::new();
        text_popover.set_autohide(true);
        text_popover.set_has_arrow(true);
        text_popover.set_child(Some(&text_entry));
        text_popover.set_parent(canvas.widget());

        // ---- 胶片条 + 状态栏 ----
        let filmstrip = Filmstrip::new();
        let status = gtk::Label::new(None);
        status.add_css_class("viewer-status");
        status.set_xalign(0.0);
        status.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        let status_bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        status_bar.add_css_class("viewer-statusbar");
        status_bar.append(&status);

        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&overlay);
        content.append(filmstrip.widget());
        content.append(&status_bar);
        window.set_titlebar(Some(&header));
        window.set_child(Some(&content));

        let (
            action_group,
            undo_action,
            redo_action,
            crop_action,
            annotate_action,
            save_action,
            save_as_action,
            copy_action,
        ) = install_actions(&window);

        // 动作（菜单项）的回调只有 GObject 指针，拿不到 Rust 的 `Rc<Window>`；
        // 把弱引用挂到窗口上，`window_of()` 取回来。
        let this = Rc::new(Self {
            window: window.downgrade(),
            canvas,
            spinner,
            title,
            subtitle,
            status,
            prev_button,
            next_button,
            filmstrip,
            strip_button,
            markbar,
            text_popover,
            text_entry,
            annotate_action,
            save_action,
            save_as_action,
            copy_action,
            painted: RefCell::new(None),
            toast: Cell::new(0),
            text_point: RefCell::new(None),
            annotate_pending: Cell::new(false),
            siblings: RefCell::new(Siblings::default()),
            generation: Cell::new(0),
            loader: Loader::new(),
            peeks: RefCell::new(Vec::new()),
            doc: Rc::clone(&doc_handle),
            action_group,
            undo_action,
            redo_action,
            crop_action,
        });
        menu_button.set_menu_model(Some(&build_edit_menu()));
        this.wire_actions();
        this.wire_markbar();

        this.clone()
            .connect_signals(&window, &open_button, &zoom_in, &zoom_out, &fit_button);
        // 视图变化（缩放/平移）→ 刷新状态栏
        let weak = Rc::downgrade(&this);
        this.canvas.set_on_change(move |view| {
            if let Some(this) = weak.upgrade() {
                this.refresh_status(*view);
            }
        });
        this.canvas
            .show_message("把图片拖进来，或点左上角的「打开」");
        this.update_nav();
        this
    }

    /// 把菜单/动作连到本窗口（在 `Rc<Self>` 建好之后调用，闭包只拿 Weak）。
    fn wire_actions(self: &Rc<Self>) {
        let group = &self.action_group;
        let bind = |name: &str, handler: ActionHandler| {
            let Some(action) = group
                .lookup_action(name)
                .and_then(|action| action.downcast::<gtk::gio::SimpleAction>().ok())
            else {
                tracing::warn!(name, "找不到动作");
                return;
            };
            let weak = Rc::downgrade(self);
            action.connect_activate(move |_, _| {
                if let Some(this) = weak.upgrade() {
                    handler(&this);
                }
            });
        };
        bind("rotate-cw", |this| this.apply_edit(Edit::RotateCw));
        bind("rotate-ccw", |this| this.apply_edit(Edit::RotateCcw));
        bind("flip-h", |this| this.apply_edit(Edit::FlipH));
        bind("flip-v", |this| this.apply_edit(Edit::FlipV));
        bind("crop", |this| this.toggle_crop());
        bind("undo", |this| this.undo());
        bind("redo", |this| this.redo());
        bind("annotate", |this| this.toggle_annotate());
        bind("save-copy", |this| this.save_copy());
        bind("save-as", |this| this.choose_save_path());
        bind("copy", |this| this.copy_to_clipboard());
    }

    /// 标注工具条 → 画布。
    fn wire_markbar(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.markbar.connect(move |event| {
            let Some(this) = weak.upgrade() else { return };
            match event {
                MarkBarEvent::Tool(tool) => {
                    this.canvas.set_tool(tool);
                    if !this.canvas.is_annotating() {
                        this.toggle_annotate();
                    }
                }
                MarkBarEvent::Style(style) => {
                    this.canvas.set_style(style);
                    this.canvas
                        .restyle_selected(Some(style.color), Some(style.width));
                }
                MarkBarEvent::Close => {
                    if this.canvas.is_annotating() {
                        this.toggle_annotate();
                    }
                }
            }
        });

        // 画布上的标注变化 → 刷新状态栏/标题；顺带看有没有"要输入文字"的请求
        let weak = Rc::downgrade(self);
        self.canvas.set_on_marks_change(move || {
            if let Some(this) = weak.upgrade() {
                this.refresh_status(this.canvas.view());
                this.update_edit_actions();
                this.poll_text_request();
            }
        });

        // 文字输入提交
        let weak = Rc::downgrade(self);
        self.text_entry.connect_activate(move |entry| {
            let Some(this) = weak.upgrade() else { return };
            let text = entry.text().to_string();
            entry.set_text("");
            this.text_popover.popdown();
            let point = this.text_point.borrow_mut().take();
            if let Some(point) = point {
                this.canvas.add_text_at(point, text);
            }
        });
    }

    fn connect_signals(
        self: Rc<Self>,
        window: &gtk::ApplicationWindow,
        open_button: &gtk::Button,
        zoom_in: &gtk::Button,
        zoom_out: &gtk::Button,
        fit_button: &gtk::Button,
    ) {
        let weak = Rc::downgrade(&self);
        self.prev_button.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.step(-1);
            }
        });
        let weak = Rc::downgrade(&self);
        self.next_button.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.step(1);
            }
        });

        let weak = Rc::downgrade(&self);
        zoom_in.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.canvas.zoom_step(ZOOM_STEP);
            }
        });
        let weak = Rc::downgrade(&self);
        zoom_out.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.canvas.zoom_step(1.0 / ZOOM_STEP);
            }
        });
        let weak = Rc::downgrade(&self);
        fit_button.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.canvas.toggle_fit_actual();
            }
        });
        let weak = Rc::downgrade(&self);
        open_button.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.choose_file();
            }
        });

        // 胶片条显示/隐藏
        let weak = Rc::downgrade(&self);
        self.strip_button.connect_toggled(move |button| {
            if let Some(this) = weak.upgrade() {
                this.filmstrip.widget().set_visible(button.is_active());
            }
        });

        // 胶片条点选
        let weak = Rc::downgrade(&self);
        self.filmstrip.connect_activate(move |index| {
            if let Some(this) = weak.upgrade() {
                this.jump_to(index);
            }
        });

        // 键盘
        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(&self);
        keys.connect_key_pressed(move |_, key, _, state| {
            let Some(this) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            use gtk::gdk::Key;
            let ctrl = state.contains(gtk::gdk::ModifierType::CONTROL_MASK);
            let handled = match key {
                Key::Left | Key::Page_Up => {
                    this.step(-1);
                    true
                }
                Key::Right | Key::Page_Down | Key::space => {
                    this.step(1);
                    true
                }
                Key::Up => {
                    this.canvas.pan_screen(0.0, 0.15);
                    true
                }
                Key::Down => {
                    this.canvas.pan_screen(0.0, -0.15);
                    true
                }
                Key::Home => {
                    this.jump_to(0);
                    true
                }
                Key::End => {
                    let last = this.siblings.borrow().len().saturating_sub(1);
                    this.jump_to(last);
                    true
                }
                Key::plus | Key::equal | Key::KP_Add => {
                    this.canvas.zoom_step(ZOOM_STEP);
                    true
                }
                Key::minus | Key::KP_Subtract => {
                    this.canvas.zoom_step(1.0 / ZOOM_STEP);
                    true
                }
                Key::_1 | Key::KP_1 => {
                    this.canvas.set_zoom(Zoom::Actual);
                    true
                }
                Key::_2 | Key::KP_2 | Key::f | Key::t => {
                    this.canvas.set_zoom(Zoom::Fit);
                    true
                }
                Key::r => {
                    let edit = if state.contains(gtk::gdk::ModifierType::SHIFT_MASK) {
                        Edit::RotateCcw
                    } else {
                        Edit::RotateCw
                    };
                    this.apply_edit(edit);
                    true
                }
                Key::h => {
                    this.apply_edit(Edit::FlipH);
                    true
                }
                Key::v => {
                    this.apply_edit(Edit::FlipV);
                    true
                }
                Key::c | Key::C if !ctrl => {
                    this.toggle_crop();
                    true
                }
                Key::a | Key::A if !ctrl => {
                    this.toggle_annotate();
                    true
                }
                Key::Delete | Key::BackSpace => {
                    this.canvas.is_annotating() && this.canvas.delete_selected()
                }
                Key::Return | Key::KP_Enter => {
                    if this.canvas.is_cropping() {
                        this.commit_crop();
                        true
                    } else {
                        false
                    }
                }
                Key::z | Key::Z if ctrl => {
                    if state.contains(gtk::gdk::ModifierType::SHIFT_MASK) {
                        this.redo();
                    } else {
                        this.undo();
                    }
                    true
                }
                Key::F11 => {
                    this.toggle_fullscreen();
                    true
                }
                Key::Escape => {
                    if this.canvas.is_cropping() {
                        this.cancel_crop();
                        return glib::Propagation::Stop;
                    }
                    if this.canvas.is_annotating() {
                        // 先退回"选择"工具，再按一次才退出标注模式
                        if this.canvas.tool() != Tool::Select {
                            this.canvas.set_tool(Tool::Select);
                            this.markbar.set_tool(Tool::Select);
                            this.canvas.select(None);
                        } else {
                            this.toggle_annotate();
                        }
                        return glib::Propagation::Stop;
                    }
                    if let Some(window) = this.window.upgrade() {
                        if window.is_fullscreen() {
                            window.unfullscreen();
                            return glib::Propagation::Stop;
                        }
                    }
                    false
                }
                Key::o | Key::O if ctrl => {
                    this.choose_file();
                    true
                }
                Key::s | Key::S if ctrl => {
                    if state.contains(gtk::gdk::ModifierType::SHIFT_MASK) {
                        this.choose_save_path();
                    } else {
                        this.save_copy();
                    }
                    true
                }
                Key::c | Key::C if ctrl => {
                    this.copy_to_clipboard();
                    true
                }
                _ => false,
            };
            if handled {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        window.add_controller(keys);

        // 拖放
        let drop = gtk::DropTarget::new(
            gtk::gdk::FileList::static_type(),
            gtk::gdk::DragAction::COPY,
        );
        let weak = Rc::downgrade(&self);
        drop.connect_drop(move |_, value, _, _| {
            let Some(this) = weak.upgrade() else {
                return false;
            };
            let Ok(files) = value.get::<gtk::gdk::FileList>() else {
                return false;
            };
            let Some(path) = files.files().first().and_then(|f| f.path()) else {
                return false;
            };
            this.open(&path);
            true
        });
        window.add_controller(drop);

        // 后台结果
        let weak = Rc::downgrade(&self);
        let events = self.loader.events();
        glib::spawn_future_local(async move {
            while let Ok(event) = events.recv().await {
                let Some(this) = weak.upgrade() else { break };
                this.on_event(event);
            }
        });
    }

    pub fn window(&self) -> Option<gtk::ApplicationWindow> {
        self.window.upgrade()
    }

    pub fn present(&self) {
        if let Some(window) = self.window.upgrade() {
            window.present();
        }
    }

    /// 打开一张图（重算同目录列表；有相邻预览就先顶上）。
    pub fn open(self: &Rc<Self>, path: &Path) {
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        self.present();

        self.title.set_text(&file_name(path));
        self.subtitle.set_visible(false);
        self.status.set_text(&path.to_string_lossy());
        self.doc.replace(None);
        self.painted.replace(None);
        self.canvas.cancel_crop();
        self.update_edit_actions();

        let siblings = match nav::siblings_of(path) {
            Ok(siblings) => siblings,
            Err(err) => {
                tracing::debug!(%err, "列目录失败，退化成单张翻页");
                Siblings::single(path)
            }
        };
        let index = siblings.index;
        let entries = siblings.entries.clone();
        self.siblings.replace(siblings);
        self.filmstrip.sync(&entries, index);
        self.update_nav();

        // 相邻预览命中：立刻显示（翻页零等待），同时仍然请求全分辨率
        let peeked = self.take_peek(path);
        match peeked {
            Some(artwork) => {
                if let Some(painted) = Painted::new(artwork) {
                    self.spinner.stop();
                    self.spinner.set_visible(false);
                    self.canvas.open_painted(Rc::new(painted));
                    tracing::info!(path = %path.display(), "用预载预览顶上");
                }
            }
            None => {
                self.spinner.set_visible(true);
                self.spinner.start();
                self.canvas.show_message("解码中…");
            }
        }

        let min_long_edge = self.min_long_edge();
        self.loader
            .open(generation, path.to_path_buf(), min_long_edge);
    }

    fn on_event(self: &Rc<Self>, event: LoadEvent) {
        match event {
            LoadEvent::Opened {
                generation,
                artwork,
            } => {
                if generation != self.generation.get() {
                    return;
                }
                let Some(painted) = Painted::new(*artwork) else {
                    self.canvas
                        .show_message("这张图转成显示面失败（内存不够？）");
                    return;
                };
                self.spinner.stop();
                self.spinner.set_visible(false);
                let painted = Rc::new(painted);
                // 导出/复制要用同一份像素（全分辨率那一级在里面）
                self.painted.replace(Some(Rc::clone(&painted)));
                // 显示的是预览就"升级"（别把用户已经拖开/放大的视图重置掉）
                let upgrading = self.canvas.image_size().is_some();
                if upgrading {
                    self.canvas.upgrade_painted(Rc::clone(&painted));
                } else {
                    self.canvas.open_painted(Rc::clone(&painted));
                }
                // 建文档（换图才重建；预览升级时几何与历史必须保住）。
                // 注意：`set_frame` 会触发 `refresh_status`，所以先把 doc 的借用放掉。
                let fresh_frame = {
                    let mut doc = self.doc.borrow_mut();
                    match doc.as_ref() {
                        Some(existing) if existing.source() == painted.media.path.as_path() => None,
                        _ => {
                            *doc = Some(Document::new(
                                painted.media.path.clone(),
                                painted.media.clone(),
                            ));
                            doc.as_ref().map(Document::frame)
                        }
                    }
                };
                if let Some(frame) = fresh_frame {
                    self.canvas.cancel_crop();
                    self.canvas.set_frame(frame);
                }
                self.update_edit_actions();
                if let Some(window) = self.window.upgrade() {
                    window.set_title(Some(&format!(
                        "{} — 图片查看器",
                        file_name(&painted.media.path)
                    )));
                }
                self.refresh_status(self.canvas.view());
                if self.annotate_pending.replace(false) && !self.canvas.is_annotating() {
                    self.toggle_annotate();
                }
                self.schedule_prefetch();
                self.schedule_thumbs();
                tracing::debug!(
                    path = %painted.media.path.display(),
                    levels = painted.level_count(),
                    longs = ?painted.level_longs(),
                    "打开完成"
                );
            }
            LoadEvent::OpenFailed {
                generation,
                path,
                message,
            } => {
                if generation != self.generation.get() {
                    return;
                }
                self.spinner.stop();
                self.spinner.set_visible(false);
                self.canvas
                    .show_message(format!("{}\n{message}", file_name(&path)));
                self.status
                    .set_text(&format!("打不开：{}", path.to_string_lossy()));
                self.update_nav();
            }
            LoadEvent::Peeked { path, artwork } => {
                // 只留当前图的邻居，最多两张
                let neighbors = self.neighbor_paths();
                if !neighbors.contains(&path) {
                    return;
                }
                let mut peeks = self.peeks.borrow_mut();
                peeks.retain(|(peeked, _)| *peeked != path);
                if peeks.len() >= 2 {
                    peeks.remove(0);
                }
                peeks.push((path, *artwork));
            }
            LoadEvent::Thumbed { path, raster } => {
                if let Some(texture) = surface::to_texture(&raster) {
                    self.filmstrip.set_thumb(&path, texture.upcast_ref());
                }
            }
            LoadEvent::BackgroundFailed { path, message } => {
                tracing::debug!(path = %path.display(), %message, "后台任务失败（不影响使用）");
            }
        }
    }

    /// 相邻图的小尺寸预览（只做小尺寸；翻页时先顶上）。
    fn schedule_prefetch(self: &Rc<Self>) {
        let current = self.siblings.borrow().current().map(Path::to_path_buf);
        for path in self.neighbor_paths() {
            if Some(&path) == current.as_ref() {
                continue;
            }
            if self
                .peeks
                .borrow()
                .iter()
                .any(|(peeked, _)| *peeked == path)
            {
                continue;
            }
            self.loader.peek(path, PEEK_LONG_EDGE);
        }
    }

    fn schedule_thumbs(self: &Rc<Self>) {
        let index = self.siblings.borrow().index;
        for (_, path) in self.filmstrip.wanted(index, THUMB_RADIUS) {
            self.loader.thumb(path, THUMB_LONG_EDGE);
        }
    }

    fn neighbor_paths(&self) -> Vec<PathBuf> {
        let siblings = self.siblings.borrow();
        let mut paths = Vec::new();
        if let Some(prev) = siblings.peek(-1) {
            paths.push(prev.to_path_buf());
        }
        if let Some(next) = siblings.peek(1) {
            paths.push(next.to_path_buf());
        }
        paths
    }

    fn take_peek(&self, path: &Path) -> Option<Artwork> {
        let mut peeks = self.peeks.borrow_mut();
        let index = peeks.iter().position(|(peeked, _)| peeked == path)?;
        let (_, artwork) = peeks.remove(index);
        Some(artwork)
    }

    /// LOD 生成门槛：视口设备长边（不放大时够用），至少 1024。
    fn min_long_edge(&self) -> u32 {
        let viewport = self.canvas.viewport();
        (viewport.long_edge_device().ceil() as u32).max(1024)
    }

    pub(crate) fn step(self: &Rc<Self>, delta: isize) {
        let target = {
            let mut siblings = self.siblings.borrow_mut();
            siblings.step(delta).map(Path::to_path_buf)
        };
        match target {
            Some(path) => self.open(&path),
            None => self.update_nav(),
        }
    }

    fn jump_to(self: &Rc<Self>, index: usize) {
        let target = {
            let siblings = self.siblings.borrow();
            siblings.entries.get(index).cloned()
        };
        if let Some(path) = target {
            self.open(&path);
        }
    }

    fn update_nav(&self) {
        let siblings = self.siblings.borrow();
        self.prev_button.set_sensitive(siblings.peek(-1).is_some());
        self.next_button.set_sensitive(siblings.peek(1).is_some());
        let multiple = siblings.len() > 1;
        if multiple {
            self.subtitle.set_text(&siblings.position_text());
        }
        self.subtitle.set_visible(multiple);
        self.filmstrip
            .widget()
            .set_visible(multiple && self.strip_button.is_active());
    }

    fn refresh_status(&self, view: View) {
        let zoom = Self::zoom_text(view);
        let doc = self.doc.borrow();
        let text = match doc.as_ref() {
            Some(doc) => {
                let (w, h) = doc.size();
                let media = doc.media();
                let mut text = format!(
                    "{w}×{h} · {} · {}",
                    media.format.label(),
                    mojia_image_core::decode::human_size(media.file_size)
                );
                if doc.frame().crop.is_some() {
                    text.push_str(" · 已裁切");
                }
                let marks = self.canvas.mark_count();
                if marks > 0 {
                    text.push_str(&format!(" · 标注 {marks}"));
                }
                text.push_str(" · ");
                text.push_str(&zoom);
                text
            }
            None => zoom,
        };
        drop(doc);
        if self.canvas.is_annotating() {
            let hint = if self.canvas.tool() == Tool::Select {
                "选中/拖动标注 · Delete 删除 · Esc 退出".to_string()
            } else {
                format!("{} · 拖动绘制 · Esc 退回选择", self.canvas.tool().label())
            };
            self.status.set_text(&format!("{text} · {hint}"));
        } else {
            self.status.set_text(&text);
        }
    }

    /// 应用一个几何编辑（界面上的一次动作）。
    pub(crate) fn apply_edit(self: &Rc<Self>, edit: Edit) {
        let frame = {
            let mut doc = self.doc.borrow_mut();
            let Some(doc) = doc.as_mut() else { return };
            match doc.apply(edit) {
                Ok(true) => doc.frame(),
                Ok(false) => doc.frame(),
                Err(err) => {
                    tracing::debug!(%err, "编辑被拒绝");
                    return;
                }
            }
        };
        self.canvas.set_frame(frame);
        self.refresh_status(self.canvas.view());
        self.update_edit_actions();
    }

    pub(crate) fn undo(self: &Rc<Self>) {
        let frame = {
            let mut doc = self.doc.borrow_mut();
            let Some(doc) = doc.as_mut() else { return };
            if !doc.undo() {
                return;
            }
            doc.frame()
        };
        self.canvas.set_frame(frame);
        self.refresh_status(self.canvas.view());
        self.update_edit_actions();
    }

    pub(crate) fn redo(self: &Rc<Self>) {
        let frame = {
            let mut doc = self.doc.borrow_mut();
            let Some(doc) = doc.as_mut() else { return };
            if !doc.redo() {
                return;
            }
            doc.frame()
        };
        self.canvas.set_frame(frame);
        self.refresh_status(self.canvas.view());
        self.update_edit_actions();
    }

    /// 进入/退出裁切模式；提交时把选区交给 core。
    pub(crate) fn toggle_crop(self: &Rc<Self>) {
        if self.canvas.is_cropping() {
            self.cancel_crop();
        } else if self.doc.borrow().is_some() {
            self.canvas.enter_crop();
            self.status.set_text("拖动选择区域 · Enter 应用 · Esc 取消");
        }
        self.update_edit_actions();
    }

    pub(crate) fn commit_crop(self: &Rc<Self>) {
        if !self.canvas.is_cropping() {
            return;
        }
        if let Some(selection) = self.canvas.take_crop() {
            self.apply_edit(Edit::Crop(selection));
        }
        self.refresh_status(self.canvas.view());
        self.update_edit_actions();
    }

    pub(crate) fn cancel_crop(self: &Rc<Self>) {
        if self.canvas.is_cropping() {
            self.canvas.cancel_crop();
            self.refresh_status(self.canvas.view());
            self.update_edit_actions();
        }
    }

    /// 打开后直接进标注模式（`--annotate`；V5 的截图衔接会用它）。
    ///
    /// 注意时机：这时图还在解码，`Document` 还没建，所以先记一笔，
    /// 等 `Opened` 之后再把标注模式打开。
    pub fn start_annotating(self: &Rc<Self>) {
        if self.doc.borrow().is_some() {
            if !self.canvas.is_annotating() {
                self.toggle_annotate();
            }
        } else {
            self.annotate_pending.set(true);
        }
    }

    /// 另存副本：不覆盖原图，冲突自动加序号，原子写。返回落盘路径（自检也要用）。
    pub(crate) fn save_copy_path(self: &Rc<Self>) -> Option<PathBuf> {
        let painted = self.painted.borrow().clone()?;
        let doc = self.doc.borrow();
        let doc = doc.as_ref()?;
        match crate::export::save_copy(&painted, doc, doc.media()) {
            Ok(path) => Some(path),
            Err(err) => {
                tracing::warn!(%err, "另存副本失败");
                None
            }
        }
    }

    pub(crate) fn save_copy(self: &Rc<Self>) {
        match self.save_copy_path() {
            Some(path) => self.toast(&format!("已另存：{}", file_name(&path))),
            None => self.toast("另存失败（这张图还没加载完？）"),
        }
    }

    /// 导出一张位图（自检用它跟屏幕上画的对账）。
    pub(crate) fn export_raster(&self) -> Option<mojia_image_core::Raster> {
        let painted = self.painted.borrow().clone()?;
        let doc = self.doc.borrow();
        let doc = doc.as_ref()?;
        crate::export::render(&painted, doc).ok()
    }

    /// 复制到剪贴板（自检用返回值判断）。
    pub(crate) fn copy_for_test(&self) -> bool {
        let Some(painted) = self.painted.borrow().clone() else {
            return false;
        };
        let Some(window) = self.window.upgrade() else {
            return false;
        };
        let doc = self.doc.borrow();
        let Some(doc) = doc.as_ref() else {
            return false;
        };
        crate::export::copy_to_clipboard(&painted, doc, &window.clipboard()).is_ok()
    }

    /// 另存为…（自己选路径）。
    pub(crate) fn choose_save_path(self: &Rc<Self>) {
        let Some(painted) = self.painted.borrow().clone() else {
            return;
        };
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("图片"));
        filter.add_mime_type("image/*");
        let filters = gtk::gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        let dialog = gtk::FileDialog::new();
        dialog.set_title("另存为");
        dialog.set_modal(true);
        dialog.set_filters(Some(&filters));
        dialog.set_default_filter(Some(&filter));
        if let Some(media) = self.doc.borrow().as_ref().map(|doc| doc.media().clone()) {
            let stem = media
                .path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_else(|| "image".into());
            let extension = crate::export::save_as_extension(&media);
            dialog.set_initial_name(Some(&format!("{stem}-标注.{extension}")));
        }
        let weak = Rc::downgrade(self);
        dialog.save(
            self.window.upgrade().as_ref(),
            None::<&gtk::gio::Cancellable>,
            move |result| {
                let (Ok(file), Some(this)) = (result, weak.upgrade()) else {
                    return;
                };
                let Some(target) = file.path() else { return };
                let doc = this.doc.borrow();
                let Some(doc) = doc.as_ref() else { return };
                match crate::export::save_as(&painted, doc, doc.media(), &target) {
                    Ok(path) => this.toast(&format!("已保存：{}", file_name(&path))),
                    Err(err) => this.toast(&format!("保存失败：{err}")),
                }
            },
        );
    }

    /// 复制到剪贴板（PNG + texture）。
    pub(crate) fn copy_to_clipboard(self: &Rc<Self>) {
        let Some(painted) = self.painted.borrow().clone() else {
            return;
        };
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let doc = self.doc.borrow();
        let Some(doc) = doc.as_ref() else { return };
        match crate::export::copy_to_clipboard(&painted, doc, &window.clipboard()) {
            Ok(()) => self.toast("已复制到剪贴板"),
            Err(err) => self.toast(&format!("复制失败：{err}")),
        }
    }

    /// 状态栏临时消息（2.5 秒后恢复成正常状态）。
    fn toast(self: &Rc<Self>, message: &str) {
        let generation = self.toast.get() + 1;
        self.toast.set(generation);
        self.status.set_text(message);
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(2500), move || {
            let Some(this) = weak.upgrade() else { return };
            // 期间又弹了新的消息就不要覆盖它
            if this.toast.get() == generation {
                this.refresh_status(this.canvas.view());
            }
        });
    }

    /// 进/出标注模式（A 键或菜单）。
    pub(crate) fn toggle_annotate(self: &Rc<Self>) {
        if self.doc.borrow().is_none() {
            return;
        }
        let next = !self.canvas.is_annotating();
        self.canvas.set_annotate(next);
        self.markbar.set_visible(next);
        if next {
            self.canvas.set_tool(self.markbar.tool());
            self.canvas.cancel_crop();
        }
        self.refresh_status(self.canvas.view());
        self.update_edit_actions();
    }

    /// 画布点了"文字/序号"工具 → 在点击位置弹出输入框。
    fn poll_text_request(self: &Rc<Self>) {
        let Some(point) = self.canvas.take_text_request() else {
            return;
        };
        let Some((vx, vy)) = self.canvas.final_to_view(point) else {
            return;
        };
        self.text_point.replace(Some(point));
        let rect = gtk::gdk::Rectangle::new(vx.round() as i32, vy.round() as i32, 1, 1);
        self.text_popover.set_pointing_to(Some(&rect));
        self.text_popover.popup();
        self.text_entry.grab_focus();
    }

    /// 撤销/重做/裁切/标注菜单项的敏感度 + 标题上的"有改动"标记。
    fn update_edit_actions(&self) {
        if let Some(window) = self.window.upgrade() {
            if let Some(doc) = self.doc.borrow().as_ref() {
                let name = file_name(doc.source());
                let mark = if doc.is_modified() { " ●" } else { "" };
                window.set_title(Some(&format!("{name}{mark} — 图片查看器")));
            }
        }
        let doc = self.doc.borrow();
        match doc.as_ref() {
            Some(doc) => {
                self.undo_action.set_enabled(doc.can_undo());
                self.redo_action.set_enabled(doc.can_redo());
                self.crop_action.set_enabled(!self.canvas.is_cropping());
                self.annotate_action.set_enabled(true);
                self.save_action.set_enabled(true);
                self.save_as_action.set_enabled(true);
                self.copy_action.set_enabled(true);
            }
            None => {
                self.undo_action.set_enabled(false);
                self.redo_action.set_enabled(false);
                self.crop_action.set_enabled(false);
                self.annotate_action.set_enabled(false);
                self.save_action.set_enabled(false);
                self.save_as_action.set_enabled(false);
                self.copy_action.set_enabled(false);
            }
        }
    }

    fn zoom_text(view: View) -> String {
        match view.zoom {
            Zoom::Fit => "适应窗口".to_string(),
            Zoom::Actual => "100%".to_string(),
            Zoom::Custom(_) => format!("{}%", view.percent()),
        }
    }

    fn toggle_fullscreen(self: &Rc<Self>) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        if window.is_fullscreen() {
            window.unfullscreen();
        } else {
            window.fullscreen();
        }
    }

    fn choose_file(self: &Rc<Self>) {
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("图片"));
        filter.add_mime_type("image/*");
        let filters = gtk::gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);

        let dialog = gtk::FileDialog::new();
        dialog.set_title("打开图片");
        dialog.set_modal(true);
        dialog.set_filters(Some(&filters));
        dialog.set_default_filter(Some(&filter));

        let weak = Rc::downgrade(self);
        dialog.open(
            self.window.upgrade().as_ref(),
            None::<&gtk::gio::Cancellable>,
            move |result| {
                let (Ok(file), Some(this)) = (result, weak.upgrade()) else {
                    return;
                };
                if let Some(path) = file.path() {
                    this.open(&path);
                }
            },
        );
    }

    // ---- 自检/实验用的读取口（都是只读的，不改变行为） ----

    pub(crate) fn nav_text(&self) -> String {
        self.subtitle.text().to_string()
    }

    pub(crate) fn status_text(&self) -> String {
        self.status.text().to_string()
    }

    pub(crate) fn title_text(&self) -> String {
        self.title.text().to_string()
    }

    pub(crate) fn nav_buttons(&self) -> (bool, bool) {
        (
            self.prev_button.is_sensitive(),
            self.next_button.is_sensitive(),
        )
    }

    pub(crate) fn canvas(&self) -> &Canvas {
        &self.canvas
    }

    /// 成片尺寸（几何编辑后与媒体尺寸不同）。
    pub(crate) fn document_size(&self) -> Option<(u32, u32)> {
        self.doc.borrow().as_ref().map(Document::size)
    }

    pub(crate) fn undo_depth(&self) -> (usize, usize) {
        self.doc
            .borrow()
            .as_ref()
            .map(Document::undo_depth)
            .unwrap_or((0, 0))
    }

    pub(crate) fn is_annotating(&self) -> bool {
        self.canvas.is_annotating()
    }

    pub(crate) fn markbar_visible(&self) -> bool {
        self.markbar.widget().is_visible()
    }

    pub(crate) fn mark_count(&self) -> usize {
        self.canvas.mark_count()
    }

    /// 当前选中的标注（自检用）。
    pub(crate) fn selected_mark(&self) -> Option<mojia_image_core::Mark> {
        let id = self.canvas.selected()?;
        let doc = self.doc.borrow();
        doc.as_ref()?.mark(id).cloned()
    }

    pub(crate) fn is_modified(&self) -> bool {
        self.doc
            .borrow()
            .as_ref()
            .map(Document::is_modified)
            .unwrap_or(false)
    }

    pub(crate) fn has_peek(&self) -> bool {
        !self.peeks.borrow().is_empty()
    }

    pub(crate) fn filmstrip_visible(&self) -> bool {
        self.filmstrip.widget().is_visible()
    }

    pub(crate) fn filmstrip_current(&self) -> usize {
        self.filmstrip.current_index()
    }

    pub(crate) fn filmstrip_len(&self) -> usize {
        self.filmstrip.len()
    }

    pub(crate) fn filmstrip_has_thumb(&self, index: usize) -> bool {
        self.filmstrip.has_thumb(index)
    }

    pub(crate) fn dump_canvas(&self, path: &Path) -> Result<(), String> {
        self.canvas.dump_ppm(path)
    }
}

/// 编辑菜单（几何 + 撤销）。加速键只写在文字里，由键盘控制器统一处理，
/// 免得 `set_accels_for_action` 与控制器两条路径把同一个动作触发两次。
fn build_edit_menu() -> gtk::gio::Menu {
    let menu = gtk::gio::Menu::new();
    for (label, action) in [
        ("顺时针旋转（R）", "win.rotate-cw"),
        ("逆时针旋转（Shift+R）", "win.rotate-ccw"),
    ] {
        menu.append(Some(label), Some(action));
    }
    let flips = gtk::gio::Menu::new();
    flips.append(Some("水平翻转（H）"), Some("win.flip-h"));
    flips.append(Some("垂直翻转（V）"), Some("win.flip-v"));
    menu.append_section(None, &flips);
    menu.append(Some("裁切（C）"), Some("win.crop"));
    menu.append(Some("标注（A）"), Some("win.annotate"));
    let export = gtk::gio::Menu::new();
    export.append(Some("另存副本（Ctrl+S）"), Some("win.save-copy"));
    export.append(Some("另存为…（Ctrl+Shift+S）"), Some("win.save-as"));
    export.append(Some("复制到剪贴板（Ctrl+C）"), Some("win.copy"));
    menu.append_section(None, &export);
    let history = gtk::gio::Menu::new();
    history.append(Some("撤销（Ctrl+Z）"), Some("win.undo"));
    history.append(Some("重做（Ctrl+Shift+Z）"), Some("win.redo"));
    menu.append_section(None, &history);
    menu
}

/// 把编辑动作挂到窗口的 `win` 动作组（返回需要改敏感度的三个）。
///
/// 这里**只创建不连接**：信号要等到 `Rc<Window>` 建好之后才能连
/// （见 `Window::wire_actions`）。动作本身由窗口的动作组持有生命周期。
fn install_actions(
    window: &gtk::ApplicationWindow,
) -> (
    gtk::gio::SimpleActionGroup,
    gtk::gio::SimpleAction,
    gtk::gio::SimpleAction,
    gtk::gio::SimpleAction,
    gtk::gio::SimpleAction,
    gtk::gio::SimpleAction,
    gtk::gio::SimpleAction,
    gtk::gio::SimpleAction,
) {
    let group = gtk::gio::SimpleActionGroup::new();
    window.insert_action_group("win", Some(&group));
    let add = |name: &str| -> gtk::gio::SimpleAction {
        let action = gtk::gio::SimpleAction::new(name, None);
        group.add_action(&action);
        action
    };
    let undo = add("undo");
    let redo = add("redo");
    let crop = add("crop");
    let annotate = add("annotate");
    let save_copy = add("save-copy");
    let save_as = add("save-as");
    let copy = add("copy");
    for name in ["rotate-cw", "rotate-ccw", "flip-h", "flip-v"] {
        add(name);
    }
    (group, undo, redo, crop, annotate, save_copy, save_as, copy)
}

fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.set_tooltip_text(Some(tooltip));
    button.add_css_class("flat");
    button
}

fn toggle_button(icon: &str, tooltip: &str) -> gtk::ToggleButton {
    let button = gtk::ToggleButton::new();
    button.set_icon_name(icon);
    button.set_tooltip_text(Some(tooltip));
    button.add_css_class("flat");
    button
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}
