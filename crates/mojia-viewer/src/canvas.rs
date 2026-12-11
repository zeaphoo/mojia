//! 画布：`GtkDrawingArea` + cairo + 缩放/平移 + **按视口选 LOD** 绘制。
//!
//! ## 为什么还是 `GtkDrawingArea`（而不是自绘 `GtkWidget`）
//!
//! V0 的验证型实验① 给了答案：`draw_func` 拿到的上下文是
//! `append_cairo(bounds = 控件分配矩形)` 的产物 —— 栅格化区域天然被限制在视口内，
//! 所以"100MP 图放大 400% 不会尝试分配巨纹理"这件事是免费的。
//!
//! 自绘 `GtkWidget` 换来的能力是"把上一次绘制缓存成 texture，平移只改 `GskTransform`"。
//! 但 V1 的实测（`docs/24` §18.2 ②）说明**选对 LOD 之后一帧只要 0.3–0.8 ms**，
//! 远低于 8 ms 预算 —— 所以先不做那个优化，把复杂度留给 V2 的裁切/标注。
//! 何时该升级：`--experiment canvas-perf` 的 p99 超过 8 ms，或者 4K 视口下拖不动。
//!
//! ## 绘制与"视图"的分工
//!
//! 缩放/平移只改 [`View`]（纯逻辑、有单测），绘制只读它。**图的像素永远不动**，
//! 所以"放大的效果"与"导出的效果"结构上一致（V4 导出会复用同一套坐标）。

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use gtk::cairo;
use gtk::prelude::*;
use mojia_image_core::doc::Document;
use mojia_image_core::frame::{Frame, RectI};
use mojia_image_core::lod;
use mojia_image_core::mark::{Color, Mark, MarkBody, MarkId, Point, RectF};
use mojia_image_core::view::{View, Viewport, Zoom};

use crate::artwork::Painted;

/// 滚轮/键盘每档的缩放倍数（1.25 ≈ 每四档翻倍，手感接近 eog）。
pub const ZOOM_STEP: f64 = 1.25;

/// 视图变化回调（窗口用它刷新状态栏）。起个名字，免得 clippy 嫌类型太长。
type ViewCallback = Rc<dyn Fn(&View)>;

/// 标注变化回调（无参数：窗口自己去看 `Document`）。
type MarksCallback = Rc<dyn Fn()>;

#[derive(Default)]
struct State {
    painted: Option<Rc<Painted>>,
    /// 几何（朝向 + 裁切）。绘制时当仿射变换用，不重算像素。
    frame: Frame,
    /// 裁切模式（`None` = 普通浏览）
    crop: Option<CropState>,
    view: View,
    message: Option<String>,
    /// 指针位置（缩放锚点）
    pointer: (f64, f64),
    /// 拖动累计（`GtkGestureDrag` 给的是相对起点，这里自己差分）
    drag_applied: (f64, f64),
    /// 捏合开始时的比例（`GestureZoom` 给的是相对倍数）
    pinch_base: Option<f64>,
    /// 上一帧的绘制耗时（毫秒）与选中的 LOD 下标
    last_frame_ms: f64,
    last_level: usize,
    /// 视图变化（窗口用它刷新状态栏）
    on_change: Option<ViewCallback>,
    /// 标注变化（窗口用它刷新状态栏/标题）
    on_marks_change: Option<MarksCallback>,
    /// 文档（与窗口共享同一个 `Rc`：标注与几何都在里面）
    doc: Option<Rc<RefCell<Option<Document>>>>,
    /// 标注模式（工具条出现、可以选中/拖动/新建）
    annotate: bool,
    tool: Tool,
    style: MarkStyle,
    selected: Option<MarkId>,
    /// 正在画的新标注
    draft: Option<Draft>,
    /// 正在拖动的已有标注
    dragging: Option<(MarkId, Point)>,
    /// 需要弹文字输入（成片坐标）——窗口收到后弹 popover
    wanted_text: Option<Point>,
    /// 遮挡预览的缓存：键里含 mark id / 区域 / 样式 / 朝向，值是一小块已抹掉像素的 surface
    redactions: std::collections::HashMap<RedactKey, Rc<cairo::ImageSurface>>,
}

/// 遮挡缓存的键（几何一变就换键，不用手动失效）。
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct RedactKey {
    mark: MarkId,
    rect: (i32, i32, i32, i32),
    amount: u32,
    blur: bool,
    rot: u8,
    flip: bool,
}

/// 标注工具。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Tool {
    /// 选中/拖动（标注模式的默认）
    #[default]
    Select,
    Line,
    Arrow,
    Rect,
    Ellipse,
    Badge,
    Text,
    Pen,
    Highlight,
    /// 遮挡：马赛克
    Mosaic,
    /// 遮挡：模糊
    Blur,
}

impl Tool {
    /// 是不是"框选"类工具（拖动出矩形）。
    pub const fn is_box(self) -> bool {
        matches!(self, Tool::Rect | Tool::Ellipse | Tool::Mosaic | Tool::Blur)
    }

    /// 是不是"折线"类工具（拖动收集点）。
    pub const fn is_stroke(self) -> bool {
        matches!(self, Tool::Pen | Tool::Highlight)
    }

    /// 是不是遮挡类（安全功能）。
    pub const fn is_redaction(self) -> bool {
        matches!(self, Tool::Mosaic | Tool::Blur)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Tool::Select => "选择",
            Tool::Line => "直线",
            Tool::Arrow => "箭头",
            Tool::Rect => "矩形",
            Tool::Ellipse => "椭圆",
            Tool::Badge => "序号",
            Tool::Text => "文字",
            Tool::Pen => "画笔",
            Tool::Highlight => "荧光笔",
            Tool::Mosaic => "马赛克",
            Tool::Blur => "模糊",
        }
    }

    /// 点一下就能放（不需要拖）的工具。
    pub const fn is_click_tool(self) -> bool {
        matches!(self, Tool::Badge | Tool::Text)
    }
}

/// 新标注的样式（工具条上的色板与粗细）。
#[derive(Clone, Copy, Debug)]
pub struct MarkStyle {
    pub color: Color,
    pub width: f64,
}

impl Default for MarkStyle {
    fn default() -> Self {
        Self {
            color: Color::rgb(0xe5, 0x39, 0x35),
            width: 4.0,
        }
    }
}

/// 正在拖出来的新标注。
#[derive(Clone, Debug)]
enum Draft {
    Line {
        from: Point,
        to: Point,
        arrow: bool,
    },
    Box {
        from: Point,
        to: Point,
        ellipse: bool,
    },
    Pen {
        points: Vec<Point>,
    },
}

/// 裁切交互状态。
pub struct CropState {
    /// 选区（**成片坐标**）
    pub rect: RectI,
    drag: Option<Drag>,
}

#[derive(Clone, Copy)]
enum Drag {
    /// 从空白处拖出一个新框
    New { start: (f64, f64) },
    /// 拖动整个框
    Move { original: RectI },
    /// 抓某个手柄
    Handle {
        handle: Handle,
        start: (f64, f64),
        original: RectI,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Handle {
    N,
    S,
    E,
    W,
    Ne,
    Nw,
    Se,
    Sw,
}

pub struct Canvas {
    area: gtk::DrawingArea,
    state: Rc<RefCell<State>>,
}

impl Canvas {
    pub fn new() -> Self {
        let area = gtk::DrawingArea::new();
        area.set_hexpand(true);
        area.set_vexpand(true);
        area.set_content_width(640);
        area.set_content_height(420);
        area.add_css_class("canvas");

        let state: Rc<RefCell<State>> = Rc::new(RefCell::new(State {
            view: View::default(),
            ..Default::default()
        }));
        let checker = checker_pattern();

        {
            let state = Rc::clone(&state);
            area.set_draw_func(move |area, cr, width, height| {
                let device_scale = f64::from(area.scale_factor());
                let mut state = state.borrow_mut();
                draw(cr, width, height, device_scale, &mut state, &checker);
            });
        }

        let canvas = Self { area, state };
        canvas.connect_gestures();
        canvas
    }

    pub fn widget(&self) -> &gtk::DrawingArea {
        &self.area
    }

    // ---- 内容 ----

    /// 打开一张新图：视图重置为"适应窗口"。
    pub fn open_painted(&self, painted: Rc<Painted>) {
        {
            let mut state = self.state.borrow_mut();
            state.painted = Some(painted);
            state.frame = Frame::IDENTITY;
            state.crop = None;
            state.view = View::default();
            state.message = None;
        }
        self.area.queue_draw();
        self.notify();
    }

    /// 预览 → 全分辨率升级：**保持当前视图**（用户可能已经放大/拖开了）。
    pub fn upgrade_painted(&self, painted: Rc<Painted>) {
        self.state.borrow_mut().painted = Some(painted);
        self.area.queue_draw();
    }

    pub fn show_message(&self, message: impl Into<String>) {
        {
            let mut state = self.state.borrow_mut();
            state.painted = None;
            state.message = Some(message.into());
        }
        self.area.queue_draw();
    }

    /// 成片尺寸（= 用户看到的尺寸；视图数学全用它）。
    pub fn image_size(&self) -> Option<(u32, u32)> {
        let state = self.state.borrow();
        let base = state.painted.as_ref()?.size;
        Some(state.frame.size(base))
    }

    /// base 空间尺寸（解码出来的像素尺寸）。
    pub fn base_size(&self) -> Option<(u32, u32)> {
        self.state.borrow().painted.as_ref().map(|p| p.size)
    }

    /// 挂上文档（与窗口共享）。
    pub fn set_document(&self, doc: Rc<RefCell<Option<Document>>>) {
        self.state.borrow_mut().doc = Some(doc);
        self.area.queue_draw();
    }

    pub fn set_annotate(&self, annotate: bool) {
        {
            let mut state = self.state.borrow_mut();
            state.annotate = annotate;
            if !annotate {
                state.selected = None;
                state.draft = None;
                state.dragging = None;
                state.wanted_text = None;
            } else if state.tool == Tool::Select {
                state.tool = Tool::Select;
            }
        }
        self.area.queue_draw();
    }

    pub fn is_annotating(&self) -> bool {
        self.state.borrow().annotate
    }

    pub fn set_tool(&self, tool: Tool) {
        let selected = {
            let mut state = self.state.borrow_mut();
            state.tool = tool;
            state.draft = None;
            if tool != Tool::Select {
                state.selected = None;
            }
            state.selected
        };
        let _ = selected;
        self.area.queue_draw();
    }

    pub fn tool(&self) -> Tool {
        self.state.borrow().tool
    }

    pub fn set_style(&self, style: MarkStyle) {
        self.state.borrow_mut().style = style;
        self.area.queue_draw();
    }

    pub fn style(&self) -> MarkStyle {
        self.state.borrow().style
    }

    pub fn selected(&self) -> Option<MarkId> {
        self.state.borrow().selected
    }

    pub fn select(&self, id: Option<MarkId>) {
        self.state.borrow_mut().selected = id;
        self.area.queue_draw();
    }

    /// 取走"要弹文字输入"的请求（成片坐标）。
    pub fn take_text_request(&self) -> Option<Point> {
        self.state.borrow_mut().wanted_text.take()
    }

    /// 在成片坐标 `at` 处放一个文字/序号标注（窗口的 popover 提交时调）。
    pub fn add_text_at(&self, at: Point, text: String) {
        if text.trim().is_empty() {
            return;
        }
        let (tool, style) = {
            let state = self.state.borrow();
            (state.tool, state.style)
        };
        let body = match tool {
            Tool::Badge => {
                // 序号：数字就显示数字，非数字就显示第一个字符
                let label: String = text.trim().chars().take(3).collect();
                MarkBody::Badge {
                    at,
                    radius: (style.width * 2.5).max(12.0),
                    text: label,
                    bg: style.color,
                }
            }
            _ => MarkBody::Text {
                at,
                text: text.trim().to_string(),
                size: (style.width * 4.0).max(16.0),
                color: style.color,
            },
        };
        let Some(doc) = self.state.borrow().doc.clone() else {
            return;
        };
        let id = match doc.borrow_mut().as_mut() {
            Some(doc) => doc.add_mark(body),
            None => return,
        };
        {
            let mut state = self.state.borrow_mut();
            state.selected = Some(id);
        }
        self.area.queue_draw();
        self.notify_marks(true);
    }

    /// 直接加一个标注（自检/将来的"复制标注"用；真人走拖动那条路）。
    pub fn add_mark(&self, body: MarkBody) -> Option<MarkId> {
        let doc = self.state.borrow().doc.clone()?;
        let id = doc.borrow_mut().as_mut()?.add_mark(body);
        self.state.borrow_mut().selected = Some(id);
        self.area.queue_draw();
        self.notify_marks(true);
        Some(id)
    }

    /// 删掉选中的标注。
    pub fn delete_selected(&self) -> bool {
        let selected = self.state.borrow().selected;
        let Some(id) = selected else { return false };
        let Some(doc) = self.state.borrow().doc.clone() else {
            return false;
        };
        let removed = match doc.borrow_mut().as_mut() {
            Some(doc) => doc.remove_mark(id),
            None => false,
        };
        if removed {
            self.state.borrow_mut().selected = None;
            self.area.queue_draw();
            self.notify_marks(true);
        }
        removed
    }

    /// 改选中标注的颜色/粗细。
    pub fn restyle_selected(&self, color: Option<Color>, width: Option<f64>) -> bool {
        let selected = self.state.borrow().selected;
        let Some(id) = selected else { return false };
        let Some(doc) = self.state.borrow().doc.clone() else {
            return false;
        };
        let mut borrowed = doc.borrow_mut();
        let Some(doc) = borrowed.as_mut() else {
            return false;
        };
        let Some(mark) = doc.mark(id).cloned() else {
            return false;
        };
        let mut body = mark.body;
        if let Some(color) = color {
            let mut mark = Mark { id, body };
            mark.set_color(color);
            body = mark.body;
        }
        if let Some(width) = width {
            let mut mark = Mark { id, body };
            mark.set_width(width);
            body = mark.body;
        }
        let changed = doc.update_mark(id, body);
        drop(borrowed);
        if changed {
            self.area.queue_draw();
            self.notify_marks(true);
        }
        changed
    }

    /// 标注数量（状态栏/自检用）。
    pub fn mark_count(&self) -> usize {
        self.state
            .borrow()
            .doc
            .as_ref()
            .and_then(|doc| doc.borrow().as_ref().map(|doc| doc.marks().len()))
            .unwrap_or(0)
    }

    fn notify_marks(&self, _changed: bool) {
        // 窗口要在标注变化后刷新状态栏与"有改动"标记
        let callback = self.state.borrow().on_marks_change.clone();
        if let Some(callback) = callback {
            callback();
        }
    }

    /// 成片坐标 → 视口坐标（弹出文字输入框时定位用）。
    pub fn final_to_view(&self, point: Point) -> Option<(f64, f64)> {
        let state = self.state.borrow();
        let base = state.painted.as_ref()?.size;
        let size = state.frame.size(base);
        let viewport = self.viewport();
        Some(state.view.to_view((point.x, point.y), size, &viewport))
    }

    /// 重设几何（旋转/翻转/裁切/撤销之后调用）。
    pub fn set_frame(&self, frame: Frame) {
        self.state.borrow_mut().frame = frame;
        self.area.queue_draw();
        self.notify();
    }

    // ---- 裁切模式 ----

    /// 进入裁切模式（选区初始 = 整张成片）。
    pub fn enter_crop(&self) {
        let Some(size) = self.image_size() else {
            return;
        };
        let mut state = self.state.borrow_mut();
        let rect = state
            .crop
            .as_ref()
            .map(|crop| crop.rect)
            .unwrap_or_else(|| RectI::full(size));
        state.crop = Some(CropState { rect, drag: None });
        drop(state);
        self.area.queue_draw();
    }

    /// 退出裁切模式（放弃选区）。
    pub fn cancel_crop(&self) {
        if self.state.borrow_mut().crop.take().is_some() {
            self.area.queue_draw();
        }
    }

    pub fn is_cropping(&self) -> bool {
        self.state.borrow().crop.is_some()
    }

    /// 提交裁切：退出模式并返回选区（成片坐标）。
    pub fn take_crop(&self) -> Option<RectI> {
        let mut state = self.state.borrow_mut();
        let crop = state.crop.take()?;
        let size = {
            let base = state.painted.as_ref()?.size;
            state.frame.size(base)
        };
        let rect = crop.rect.clamp_to(size);
        drop(state);
        self.area.queue_draw();
        if rect.is_empty() {
            None
        } else {
            Some(rect)
        }
    }

    /// 直接设选区（自检用；真人拖的是 `GestureDrag` 那条路径）。
    pub fn set_crop_selection(&self, rect: RectI) {
        let Some(size) = self.image_size() else {
            return;
        };
        let mut state = self.state.borrow_mut();
        if let Some(crop) = state.crop.as_mut() {
            crop.rect = rect.clamp_to(size);
        }
        drop(state);
        self.area.queue_draw();
    }

    /// 当前视口（窗口用它算 LOD 门槛与预载尺寸）。
    pub fn viewport(&self) -> Viewport {
        Viewport::new(
            f64::from(self.area.width().max(1)),
            f64::from(self.area.height().max(1)),
            f64::from(self.area.scale_factor()),
        )
    }

    // ---- 视图 ----

    pub fn view(&self) -> View {
        self.state.borrow().view
    }

    /// 直接设视图（窗口不直接用它；实验/自检要精确控制缩放时用）。
    pub fn set_view(&self, view: View) {
        let Some(image) = self.image_size() else {
            return;
        };
        let viewport = self.viewport();
        {
            let mut state = self.state.borrow_mut();
            let mut view = view;
            view.clamp_pan(image, &viewport);
            state.view = view;
        }
        self.area.queue_draw();
        self.notify();
    }

    pub fn set_zoom(&self, zoom: Zoom) {
        let Some(image) = self.image_size() else {
            return;
        };
        let viewport = self.viewport();
        {
            let mut state = self.state.borrow_mut();
            let mut view = state.view;
            view.set_zoom(zoom, image, &viewport);
            state.view = view;
        }
        self.area.queue_draw();
        self.notify();
    }

    /// 按倍数缩放，锚点 = 指针（不在图上就用视口中心）。
    pub fn zoom_step(&self, factor: f64) {
        let Some(image) = self.image_size() else {
            return;
        };
        let viewport = self.viewport();
        let anchor = self.anchor();
        {
            let mut state = self.state.borrow_mut();
            let mut view = state.view;
            view.zoom_by(factor, anchor, image, &viewport);
            state.view = view;
        }
        self.area.queue_draw();
        self.notify();
    }

    fn pan_by(&self, dx: f64, dy: f64) {
        let Some(image) = self.image_size() else {
            return;
        };
        let viewport = self.viewport();
        {
            let mut state = self.state.borrow_mut();
            let mut view = state.view;
            view.pan_by(dx, dy, image, &viewport);
            state.view = view;
        }
        self.area.queue_draw();
    }

    /// 平移一屏的 `fraction`（键盘方向键用）。
    pub fn pan_screen(&self, fx: f64, fy: f64) {
        let viewport = self.viewport();
        self.pan_by(viewport.width * fx, viewport.height * fy);
    }

    /// 双击：适应窗口 ↔ 100%。
    pub fn toggle_fit_actual(&self) {
        if self.view().is_fit() {
            self.set_zoom(Zoom::Actual);
        } else {
            self.set_zoom(Zoom::Fit);
        }
    }

    pub fn set_on_change(&self, callback: impl Fn(&View) + 'static) {
        self.state.borrow_mut().on_change = Some(Rc::new(callback));
    }

    pub fn set_on_marks_change(&self, callback: impl Fn() + 'static) {
        self.state.borrow_mut().on_marks_change = Some(Rc::new(callback));
    }

    /// 上一帧的绘制耗时（毫秒）与选中的 LOD 下标（日志/自检用）。
    pub fn last_frame(&self) -> (f64, usize) {
        let state = self.state.borrow();
        (state.last_frame_ms, state.last_level)
    }

    // ---- 自检/实验 ----

    /// 往给定 surface 上画一帧，返回（耗时毫秒，选中的 LOD 下标，LOD 级数）。
    ///
    /// 走的是**同一个** [`draw`]，所以量到的就是屏幕上那条路径的 cairo 侧成本；
    /// surface 由调用方复用（不然每帧的分配与首次触碰会污染测量）。
    pub fn bench_frame(
        &self,
        target: &cairo::ImageSurface,
        device_scale: f64,
    ) -> (f64, usize, usize) {
        let (width, height) = (target.width(), target.height());
        let started = Instant::now();
        let mut state = self.state.borrow_mut();
        let index = draw(
            &cairo::Context::new(target).expect("离屏上下文"),
            width,
            height,
            device_scale,
            &mut state,
            &checker_pattern(),
        );
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        (
            ms,
            index,
            state.painted.as_ref().map(|p| p.level_count()).unwrap_or(1),
        )
    }

    /// 把当前画布内容 dump 成 PPM（自检用：`--experiment selfcheck`）。
    ///
    /// 为什么是 PPM：cairo-rs 的 `write_to_png` 要开 `png` feature，为一个自检
    /// 加 feature 不值得；PPM 只有 15 字节头，ImageMagick/`ffmpeg` 都能看。
    pub fn dump_ppm(&self, path: &std::path::Path) -> Result<(), String> {
        let (width, height) = (self.area.width().max(1), self.area.height().max(1));
        let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, width, height)
            .map_err(|e| e.to_string())?;
        {
            let cr = cairo::Context::new(&surface).map_err(|e| e.to_string())?;
            let mut state = self.state.borrow_mut();
            draw(
                &cr,
                width,
                height,
                f64::from(self.area.scale_factor()),
                &mut state,
                &checker_pattern(),
            );
        }
        let stride = surface.stride() as usize;
        let data = surface.data().map_err(|e| e.to_string())?;
        let mut out = format!("P6\n{width} {height}\n255\n").into_bytes();
        for row in 0..height as usize {
            for col in 0..width as usize {
                let i = row * stride + col * 4;
                out.extend_from_slice(&[data[i + 2], data[i + 1], data[i]]);
            }
        }
        std::fs::write(path, out).map_err(|e| e.to_string())
    }

    // ---- 内部 ----

    fn notify(&self) {
        // 先把回调拿出来再调：回调里可能又去读状态（避免 RefCell 重入借用）
        let callback = self.state.borrow().on_change.clone();
        if let Some(callback) = callback {
            let view = self.state.borrow().view;
            callback(&view);
        }
    }

    /// 缩放锚点：指针在视口内就用指针，否则用中心。
    fn anchor(&self) -> (f64, f64) {
        let viewport = self.viewport();
        let (x, y) = self.state.borrow().pointer;
        if x > 0.0 && y > 0.0 && x < viewport.width && y < viewport.height {
            (x, y)
        } else {
            (viewport.width / 2.0, viewport.height / 2.0)
        }
    }

    fn connect_gestures(&self) {
        // 指针位置（缩放锚点）
        let motion = gtk::EventControllerMotion::new();
        {
            let state = Rc::clone(&self.state);
            motion.connect_motion(move |_, x, y| {
                state.borrow_mut().pointer = (x, y);
            });
        }
        self.area.add_controller(motion);

        // 滚轮：以光标为锚点缩放
        let scroll = gtk::EventControllerScroll::new(
            gtk::EventControllerScrollFlags::VERTICAL | gtk::EventControllerScrollFlags::DISCRETE,
        );
        {
            let this = CanvasHandle::new(&self.area, Rc::clone(&self.state));
            scroll.connect_scroll(move |_, _dx, dy| {
                if dy.abs() < 1e-9 {
                    return glib::Propagation::Proceed;
                }
                // 平滑滚动可能一次只有 0.1 —— 用连续倍数，天然跟手
                this.zoom_by(if dy < 0.0 { ZOOM_STEP } else { 1.0 / ZOOM_STEP });
                glib::Propagation::Stop
            });
        }
        self.area.add_controller(scroll);

        // 触摸板捏合：以视口中心为锚点
        let pinch = gtk::GestureZoom::new();
        {
            let state = Rc::clone(&self.state);
            pinch.connect_begin(move |_, _| {
                state.borrow_mut().pinch_base = None;
            });
        }
        {
            let this = CanvasHandle::new(&self.area, Rc::clone(&self.state));
            pinch.connect_scale_changed(move |_, scale| {
                let base = {
                    let mut state = this.state.borrow_mut();
                    *state.pinch_base.get_or_insert(this.view().scale)
                };
                this.zoom_to(base * scale);
            });
        }
        self.area.add_controller(pinch);

        // 拖动平移
        let drag = gtk::GestureDrag::new();
        {
            let this = CanvasHandle::new(&self.area, Rc::clone(&self.state));
            drag.connect_drag_begin(move |_, x, y| {
                {
                    let mut state = this.state.borrow_mut();
                    state.drag_applied = (0.0, 0.0);
                    state.pointer = (x, y);
                }
                let (cropping, annotating) = {
                    let state = this.state.borrow();
                    (state.crop.is_some(), state.annotate)
                };
                if cropping {
                    this.crop_drag_begin((x, y));
                } else if annotating {
                    this.mark_drag_begin((x, y));
                }
            });
        }
        {
            let this = CanvasHandle::new(&self.area, Rc::clone(&self.state));
            drag.connect_drag_update(move |_, dx, dy| {
                let (cropping, annotating, previous) = {
                    let state = this.state.borrow();
                    (state.crop.is_some(), state.annotate, state.drag_applied)
                };
                this.state.borrow_mut().drag_applied = (dx, dy);
                if cropping {
                    // 裁切模式：手势给的是**累计**位移，选区的记账也按"相对起点"算
                    this.crop_drag_update(dx, dy);
                } else if annotating {
                    // 标注模式：拖动是在画新标注 / 挪已有标注，不是平移画面
                    this.mark_drag_update(dx, dy);
                } else {
                    this.pan_by(dx - previous.0, dy - previous.1);
                }
            });
        }
        {
            let this = CanvasHandle::new(&self.area, Rc::clone(&self.state));
            drag.connect_drag_end(move |_, _, _| {
                let annotating = this.state.borrow().annotate;
                if annotating {
                    this.mark_drag_end();
                }
            });
        }
        self.area.add_controller(drag);

        // 双击：适应窗口 ↔ 100%
        let click = gtk::GestureClick::new();
        {
            let this = CanvasHandle::new(&self.area, Rc::clone(&self.state));
            click.connect_pressed(move |_, presses, x, y| {
                let (annotating, cropping) = {
                    let state = this.state.borrow();
                    (state.annotate, state.crop.is_some())
                };
                if annotating && !cropping && presses == 1 {
                    this.mark_click((x, y));
                    return;
                }
                if presses == 2 && !cropping {
                    this.state.borrow_mut().pointer = (x, y);
                    this.toggle_fit_actual();
                }
            });
        }
        self.area.add_controller(click);
    }
}

/// 手势回调里需要"操作画布"，但又不能把 `Rc<Canvas>` 塞进自己的 `Canvas`（循环引用）。
/// 这个小把手只持有 `DrawingArea`（弱）与共享状态，够用且不会形成环。
struct CanvasHandle {
    area: gtk::DrawingArea,
    state: Rc<RefCell<State>>,
}

impl CanvasHandle {
    fn new(area: &gtk::DrawingArea, state: Rc<RefCell<State>>) -> Self {
        Self {
            area: area.clone(),
            state,
        }
    }

    fn view(&self) -> View {
        self.state.borrow().view
    }

    fn image_size(&self) -> Option<(u32, u32)> {
        self.state.borrow().painted.as_ref().map(|p| p.size)
    }

    fn viewport(&self) -> Viewport {
        Viewport::new(
            f64::from(self.area.width().max(1)),
            f64::from(self.area.height().max(1)),
            f64::from(self.area.scale_factor()),
        )
    }

    fn anchor(&self) -> (f64, f64) {
        let viewport = self.viewport();
        let (x, y) = self.state.borrow().pointer;
        if x > 0.0 && y > 0.0 && x < viewport.width && y < viewport.height {
            (x, y)
        } else {
            (viewport.width / 2.0, viewport.height / 2.0)
        }
    }

    fn zoom_by(&self, factor: f64) {
        self.zoom_to(self.view().scale * factor);
    }

    /// 缩放到绝对比例（以指针为锚点），并通知视图变化。
    fn zoom_to(&self, scale: f64) {
        let (Some(image), viewport) = (self.image_size(), self.viewport()) else {
            return;
        };
        let anchor = self.anchor();
        {
            let mut state = self.state.borrow_mut();
            let mut view = state.view;
            view.zoom_to(scale, anchor, image, &viewport);
            state.view = view;
        }
        self.area.queue_draw();
        let (callback, view) = {
            let state = self.state.borrow();
            (state.on_change.clone(), state.view)
        };
        if let Some(callback) = callback {
            callback(&view);
        }
    }

    fn pan_by(&self, dx: f64, dy: f64) {
        let (Some(image), viewport) = (self.image_size(), self.viewport()) else {
            return;
        };
        {
            let mut state = self.state.borrow_mut();
            let mut view = state.view;
            view.pan_by(dx, dy, image, &viewport);
            state.view = view;
        }
        self.area.queue_draw();
    }

    // ---- 裁切：手柄命中 / 拖动增量 ----

    /// 屏幕坐标处命中哪个手柄（12 逻辑像素的命中区，比手柄本身宽，好点）。
    fn handle_at(&self, point: (f64, f64)) -> Option<Handle> {
        let state = self.state.borrow();
        let crop = state.crop.as_ref()?;
        let base = state.painted.as_ref()?.size;
        let size = state.frame.size(base);
        let view = state.view;
        let viewport = self.viewport();
        let rect = crop.rect;
        let (x0, y0) = view.to_view((f64::from(rect.x), f64::from(rect.y)), size, &viewport);
        let (x1, y1) = view.to_view(
            (f64::from(rect.right()), f64::from(rect.bottom())),
            size,
            &viewport,
        );
        const HIT: f64 = 12.0;
        let near = |a: f64, b: f64| (a - b).abs() <= HIT;
        let on_left = near(point.0, x0);
        let on_right = near(point.0, x1);
        let on_top = near(point.1, y0);
        let on_bottom = near(point.1, y1);
        let inside_x = point.0 >= x0 - HIT && point.0 <= x1 + HIT;
        let inside_y = point.1 >= y0 - HIT && point.1 <= y1 + HIT;
        Some(match (on_left, on_right, on_top, on_bottom) {
            (true, _, true, _) if inside_x && inside_y => Handle::Nw,
            (_, true, true, _) if inside_x && inside_y => Handle::Ne,
            (true, _, _, true) if inside_x && inside_y => Handle::Sw,
            (_, true, _, true) if inside_x && inside_y => Handle::Se,
            (_, _, true, _) if inside_x => Handle::N,
            (_, _, _, true) if inside_x => Handle::S,
            (true, _, _, _) if inside_y => Handle::W,
            (_, true, _, _) if inside_y => Handle::E,
            _ => return None,
        })
    }

    /// 按下时决定这次拖动是什么（新框 / 移动 / 抓手柄）。
    fn crop_drag_begin(&self, point: (f64, f64)) {
        let Some(size) = self.image_size() else {
            return;
        };
        let (image_point, handle) = {
            let state = self.state.borrow();
            let viewport = self.viewport();
            (
                state.view.to_image(point, size, &viewport),
                self.handle_at(point),
            )
        };
        let mut state = self.state.borrow_mut();
        let Some(crop) = state.crop.as_mut() else {
            return;
        };
        let image_point = (
            image_point.0.clamp(0.0, f64::from(size.0)),
            image_point.1.clamp(0.0, f64::from(size.1)),
        );
        crop.drag = Some(match handle {
            Some(handle) => Drag::Handle {
                handle,
                start: image_point,
                original: crop.rect,
            },
            None => {
                let inside = image_point.0 >= f64::from(crop.rect.x)
                    && image_point.0 <= f64::from(crop.rect.right())
                    && image_point.1 >= f64::from(crop.rect.y)
                    && image_point.1 <= f64::from(crop.rect.bottom());
                if inside {
                    Drag::Move {
                        original: crop.rect,
                    }
                } else {
                    Drag::New { start: image_point }
                }
            }
        });
    }

    /// 拖动位移（**从按下起的累计**屏幕像素）：转换成成片像素后改选区。
    fn crop_drag_update(&self, dx_view: f64, dy_view: f64) {
        let Some(size) = self.image_size() else {
            return;
        };
        let scale = self.view().scale.max(1e-6);
        let (dx, dy) = (dx_view / scale, dy_view / scale);
        let mut state = self.state.borrow_mut();
        let Some(crop) = state.crop.as_mut() else {
            return;
        };
        let Some(drag) = crop.drag else {
            return;
        };
        let (sw, sh) = (size.0 as i32, size.1 as i32);
        crop.rect = match drag {
            Drag::New { start } => {
                let end = (
                    (start.0 + dx).clamp(0.0, f64::from(size.0)),
                    (start.1 + dy).clamp(0.0, f64::from(size.1)),
                );
                rect_between(start, end).clamp_to(size)
            }
            Drag::Move { original, .. } => {
                let moved = original.offset(dx.round() as i32, dy.round() as i32);
                // 不能拖出图外
                RectI::new(
                    moved.x.clamp(0, (sw - moved.w).max(0)),
                    moved.y.clamp(0, (sh - moved.h).max(0)),
                    moved.w,
                    moved.h,
                )
            }
            Drag::Handle {
                handle,
                start,
                original,
            } => {
                let (mut x0, mut y0) = (original.x, original.y);
                let (mut x1, mut y1) = (original.right(), original.bottom());
                let dxi = (start.0 + dx).round() as i32 - start.0.round() as i32;
                let dyi = (start.1 + dy).round() as i32 - start.1.round() as i32;
                const MIN: i32 = 16;
                match handle {
                    Handle::N | Handle::Ne | Handle::Nw => y0 = (y0 + dyi).clamp(0, y1 - MIN),
                    Handle::S | Handle::Se | Handle::Sw => y1 = (y1 + dyi).clamp(y0 + MIN, sh),
                    _ => {}
                }
                match handle {
                    Handle::W | Handle::Nw | Handle::Sw => x0 = (x0 + dxi).clamp(0, x1 - MIN),
                    Handle::E | Handle::Ne | Handle::Se => x1 = (x1 + dxi).clamp(x0 + MIN, sw),
                    _ => {}
                }
                RectI::new(x0, y0, x1 - x0, y1 - y0)
            }
        };
        drop(state);
        self.area.queue_draw();
    }

    // ---- 标注交互 ----

    /// 屏幕坐标 → 成片坐标。
    fn to_final(&self, point: (f64, f64)) -> Option<Point> {
        let state = self.state.borrow();
        let base = state.painted.as_ref()?.size;
        let size = state.frame.size(base);
        let viewport = self.viewport();
        let p = state.view.to_image(point, size, &viewport);
        Some(Point::new(
            p.0.clamp(0.0, f64::from(size.0)),
            p.1.clamp(0.0, f64::from(size.1)),
        ))
    }

    fn with_doc<R>(&self, f: impl FnOnce(&mut Document) -> R) -> Option<R> {
        let doc = self.state.borrow().doc.clone()?;
        let mut borrowed = doc.borrow_mut();
        let doc = borrowed.as_mut()?;
        Some(f(doc))
    }

    /// 命中：从上往下找第一个（后画的在上）。
    fn hit_mark(&self, at: Point) -> Option<MarkId> {
        let tolerance = 6.0 / self.view().scale.max(1e-6);
        self.with_doc(|doc| {
            doc.marks()
                .iter()
                .rev()
                .find(|mark| mark.hit_test(at, tolerance))
                .map(|mark| mark.id)
        })?
    }

    /// 单击：放文字/序号，或者选中某个标注。
    fn mark_click(&self, point: (f64, f64)) {
        let Some(at) = self.to_final(point) else {
            return;
        };
        let tool = self.state.borrow().tool;
        if tool.is_click_tool() {
            self.state.borrow_mut().wanted_text = Some(at);
            // 窗口会在下一拍把 popover 弹出来
            self.notify_marks(false);
            return;
        }
        let hit = self.hit_mark(at);
        {
            let mut state = self.state.borrow_mut();
            state.selected = hit;
        }
        self.area.queue_draw();
    }

    fn mark_drag_begin(&self, point: (f64, f64)) {
        let Some(at) = self.to_final(point) else {
            return;
        };
        let tool = self.state.borrow().tool;
        if tool.is_click_tool() {
            return; // 点放类工具不走拖动
        }
        if tool == Tool::Select {
            let hit = self.hit_mark(at);
            let mut state = self.state.borrow_mut();
            state.selected = hit;
            if let Some(id) = hit {
                // 拖动的起点（成片坐标），用来算位移
                state.dragging = Some((id, at));
                drop(state);
                self.with_doc(|doc| doc.begin_marks());
                self.area.queue_draw();
            } else {
                drop(state);
                self.area.queue_draw();
            }
            return;
        }
        // 绘制类工具：开一份草稿
        let mut state = self.state.borrow_mut();
        state.draft = Some(if tool.is_box() {
            Draft::Box {
                from: at,
                to: at,
                ellipse: tool == Tool::Ellipse,
            }
        } else if tool.is_stroke() {
            Draft::Pen { points: vec![at] }
        } else {
            match tool {
                Tool::Line | Tool::Arrow => Draft::Line {
                    from: at,
                    to: at,
                    arrow: tool == Tool::Arrow,
                },
                _ => return,
            }
        });
        drop(state);
        self.area.queue_draw();
    }

    /// 拖动中：草稿跟着长，或把选中的标注挪走（累计位移）。
    fn mark_drag_update(&self, dx: f64, dy: f64) {
        let scale = self.view().scale.max(1e-6);
        let (dfx, dfy) = (dx / scale, dy / scale);
        let Some((fw, fh)) = self.size_of_final() else {
            return;
        };
        let (max_x, max_y) = (f64::from(fw), f64::from(fh));
        let shifted = |from: (f64, f64)| {
            Point::new(
                (from.0 + dfx).clamp(0.0, max_x),
                (from.1 + dfy).clamp(0.0, max_y),
            )
        };

        let mut state = self.state.borrow_mut();
        if let Some(draft) = state.draft.as_mut() {
            match draft {
                Draft::Line { to, .. } => *to = shifted((to.x, to.y)),
                Draft::Box { to, .. } => *to = shifted((to.x, to.y)),
                Draft::Pen { points } => {
                    if let Some(last) = points.last().copied() {
                        let next = shifted((last.x, last.y));
                        // 太密的点不记（自由笔不需要 1px 一个点）
                        if (next.x - last.x).abs() + (next.y - last.y).abs() > 1.5 {
                            points.push(next);
                        }
                    }
                }
            }
            drop(state);
            self.area.queue_draw();
            return;
        }
        let dragging = state.dragging;
        drop(state);
        let Some((id, start)) = dragging else { return };
        // 起点 + 累计位移 = 目标位置
        let target = Point::new(
            (start.x + dfx).clamp(0.0, max_x),
            (start.y + dfy).clamp(0.0, max_y),
        );
        if let Some(Some(mark)) = self.with_doc(|doc| doc.mark(id).cloned()) {
            let mut moved = mark;
            moved.translate(target.x - start.x, target.y - start.y);
            self.with_doc(|doc| doc.update_mark(id, moved.body));
            self.area.queue_draw();
        }
    }

    /// 拖动结束：提交草稿（太小的丢掉），或者收尾标注移动的撤销合并。
    fn mark_drag_end(&self) {
        let draft = {
            let mut state = self.state.borrow_mut();
            let draft = state.draft.take();
            let dragging = state.dragging.take();
            if dragging.is_some() {
                drop(state);
                self.with_doc(|doc| doc.end_marks());
                self.area.queue_draw();
                self.notify_marks(true);
                return;
            }
            draft
        };
        let Some(draft) = draft else {
            self.with_doc(|doc| doc.end_marks());
            return;
        };
        let (style, tool) = {
            let state = self.state.borrow();
            (state.style, state.tool)
        };
        let body = match draft {
            Draft::Line { from, to, arrow } => {
                if (to.x - from.x).abs() + (to.y - from.y).abs() < 3.0 {
                    None // 点一下没拖：不产生一条看不见的线
                } else {
                    Some(MarkBody::Line {
                        from,
                        to,
                        width: style.width,
                        color: style.color,
                        arrow,
                    })
                }
            }
            Draft::Box { from, to, ellipse } => {
                let rect = RectF::from_points(from, to);
                if rect.w < 3.0 || rect.h < 3.0 {
                    None
                } else if tool.is_redaction() {
                    // 遮挡：块/半径跟着"粗细"三档走
                    Some(MarkBody::Redact {
                        rect,
                        style: match tool {
                            Tool::Blur => mojia_image_core::RedactStyle::Blur {
                                radius: (style.width * 1.5).round().clamp(1.0, 64.0) as u32,
                            },
                            _ => mojia_image_core::RedactStyle::Mosaic {
                                block: (style.width * 2.0).round().clamp(2.0, 128.0) as u32,
                            },
                        },
                    })
                } else {
                    Some(MarkBody::Box {
                        rect,
                        width: style.width,
                        color: style.color,
                        ellipse,
                        fill: None,
                    })
                }
            }
            Draft::Pen { points } => {
                if points.len() < 2 {
                    None
                } else if tool == Tool::Highlight {
                    Some(MarkBody::Highlight {
                        points,
                        width: style.width,
                        color: style.color,
                    })
                } else {
                    Some(MarkBody::Pen {
                        points,
                        width: style.width,
                        color: style.color,
                    })
                }
            }
        };
        if let Some(body) = body {
            let id = self.with_doc(|doc| Some(doc.add_mark(body))).flatten();
            let mut state = self.state.borrow_mut();
            state.selected = id;
        }
        self.area.queue_draw();
        self.notify_marks(true);
    }

    fn notify_marks(&self, _changed: bool) {
        let callback = self.state.borrow().on_marks_change.clone();
        if let Some(callback) = callback {
            callback();
        }
    }

    fn size_of_final(&self) -> Option<(u32, u32)> {
        let state = self.state.borrow();
        let base = state.painted.as_ref()?.size;
        Some(state.frame.size(base))
    }

    fn toggle_fit_actual(&self) {
        let fit = self.view().is_fit();
        let zoom = if fit { Zoom::Actual } else { Zoom::Fit };
        let (Some(image), viewport) = (self.image_size(), self.viewport()) else {
            return;
        };
        {
            let mut state = self.state.borrow_mut();
            let mut view = state.view;
            view.set_zoom(zoom, image, &viewport);
            state.view = view;
        }
        self.area.queue_draw();
        let (callback, view) = {
            let state = self.state.borrow();
            (state.on_change.clone(), state.view)
        };
        if let Some(callback) = callback {
            callback(&view);
        }
    }
}

/// 两点之间的矩形（裁切框从空白处拖出来时用），保证宽高非负。
fn rect_between(a: (f64, f64), b: (f64, f64)) -> RectI {
    let x0 = a.0.min(b.0).round() as i32;
    let y0 = a.1.min(b.1).round() as i32;
    let x1 = a.0.max(b.0).round() as i32;
    let y1 = a.1.max(b.1).round() as i32;
    RectI::new(x0, y0, x1 - x0, y1 - y0)
}

/// 画一帧。返回选中的 LOD 下标（0 = 原分辨率）。
fn draw(
    cr: &cairo::Context,
    width: i32,
    height: i32,
    device_scale: f64,
    state: &mut State,
    checker: &cairo::SurfacePattern,
) -> usize {
    let started = Instant::now();
    let (w, h) = (f64::from(width.max(1)), f64::from(height.max(1)));
    let viewport = Viewport::new(w, h, device_scale);

    cr.set_source_rgb(0.075, 0.075, 0.085);
    let _ = cr.paint();

    let mut level_index = 0;
    let painted = state.painted.clone();
    if let Some(painted) = &painted {
        let base = painted.size;
        let frame = state.frame;
        let final_size = frame.size(base);
        // 视口变了：Fit 重算、平移夹紧（幂等，所以在绘制前做）
        state.view.relayout(final_size, &viewport);
        let view = state.view;

        // 选级要按 **base** 算：成片每个像素对应 base/final 个像素，
        // 所以"需要的 base 长边 = base_long × 缩放 × dpr"（与裁切比例无关）。
        let needed = lod::needed_px(base, view.scale, viewport.device_scale);
        let (index, level) = painted.pick(needed);
        level_index = index;

        let origin = view.origin(final_size, &viewport);
        let crop = frame.crop_in(base);
        // 电平像素 → 视口像素（诊断用）
        let scale = view.scale * f64::from(base.0) / f64::from(level.width);
        let (lw, lh) = (f64::from(level.width), f64::from(level.height));

        let _ = cr.save();
        // 成片左上角 → 视口
        cr.translate(origin.0, origin.1);
        // 成片像素 → 视口像素
        cr.scale(view.scale, view.scale);
        // 成片 → 已定向
        cr.translate(-f64::from(crop.x), -f64::from(crop.y));
        // base → 已定向。
        // 注意方向：cairo 的 CTM 是**左乘**累加的，所以最右边的调用最先作用于点 ——
        // 这里的顺序从右往左读是"level → base → 已定向 → 成片 → 视口"。
        // （写成 `inverse_matrix` 就会把 90° 转错方向：翻转与裁切看不出来，
        //   旋转立刻错 —— 这正是 `frame-render` 实验存在的意义。）
        let m = frame.d4.forward_matrix(base);
        cr.transform(cairo::Matrix::new(m[0], m[1], m[2], m[3], m[4], m[5]));
        // base → 该级
        let level_scale = f64::from(base.0) / f64::from(level.width);
        cr.scale(level_scale, level_scale);

        // 透明区域下面的棋盘格：**只在源图真有透明像素时**才铺。
        // 不透明图（照片/截图）铺格子纯属浪费 —— 实测这一句能占掉半帧（docs/24 §19）。
        if painted.has_alpha {
            let _ = cr.set_source(checker);
            cr.rectangle(0.0, 0.0, lw, lh);
            let _ = cr.fill();
        }

        // 图本身。1:1 用 Nearest，否则用 **Bilinear**（不是 Good！）。
        //
        // 实测（`--experiment cairo-filter`）：cairo 的 `Good` 在多数缩小倍率上有
        // 病理点 —— 1500×1000 缩到 0.7 要 **17.8 ms**，0.6 要 21 ms，而 0.5/0.9
        // 只要 1.0/1.7 ms。`Bilinear` 在所有倍率都稳定在 1.1–2.3 ms。
        // 更高质量靠 LOD 保证（选级后残留倍率 ≤ 2），不靠滤镜。
        let pattern = cairo::SurfacePattern::create(&level.surface);
        pattern.set_filter(if (scale - 1.0).abs() < 0.01 {
            cairo::Filter::Nearest
        } else {
            cairo::Filter::Bilinear
        });
        let _ = cr.set_source(&pattern);
        cr.rectangle(0.0, 0.0, lw, lh);
        let _ = cr.fill();
        let _ = cr.restore();

        // ---- 遮挡：把源像素抠出来、按全分辨率抹掉、再贴回原位 ----
        //
        // 为什么不用"画个马赛克色块"：遮挡是安全性功能，必须真的毁掉下面的像素。
        // 这里**从 level 0（全分辨率）取像素**跑 `core::redact`，与导出走同一份代码，
        // 所以屏幕上看到的就是导出得到的（只是被缩放显示）。结果按 (标注,区域,样式,朝向)
        // 缓存，几何/样式一变键就变，等于自动失效。
        if let Some(doc) = state.doc.clone() {
            let redactions: Vec<(
                MarkId,
                mojia_image_core::RectF,
                mojia_image_core::RedactStyle,
            )> = doc
                .borrow()
                .as_ref()
                .map(|doc| {
                    doc.marks()
                        .iter()
                        .filter_map(|mark| match &mark.body {
                            MarkBody::Redact { rect, style } => Some((mark.id, *rect, *style)),
                            _ => None,
                        })
                        .collect()
                })
                .unwrap_or_default();
            if !redactions.is_empty() {
                if let Some(full) = painted.levels.first() {
                    let _ = cr.save();
                    cr.translate(origin.0, origin.1);
                    cr.scale(view.scale, view.scale);
                    for (id, rect, style) in redactions {
                        let key = RedactKey {
                            mark: id,
                            rect: (
                                rect.x.round() as i32,
                                rect.y.round() as i32,
                                rect.w.round() as i32,
                                rect.h.round() as i32,
                            ),
                            amount: style.amount() as u32,
                            blur: matches!(style, mojia_image_core::RedactStyle::Blur { .. }),
                            rot: frame.d4.rot(),
                            flip: frame.d4.is_flip(),
                        };
                        let patch = match state.redactions.get(&key) {
                            Some(patch) => Rc::clone(patch),
                            None => {
                                let Some(patch) = build_redaction(full, frame, base, rect, style)
                                else {
                                    continue;
                                };
                                let patch = Rc::new(patch);
                                state.redactions.insert(key, Rc::clone(&patch));
                                patch
                            }
                        };
                        let _ = cr.set_source_surface(patch.as_ref(), rect.x, rect.y);
                        cr.rectangle(rect.x, rect.y, rect.w, rect.h);
                        let _ = cr.fill();
                    }
                    let _ = cr.restore();
                }
            }
        }

        // 1px 描边：图与底色接近时也能看出边界
        let (dw, dh) = (
            f64::from(final_size.0) * view.scale,
            f64::from(final_size.1) * view.scale,
        );
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.10);
        cr.set_line_width(1.0);
        cr.rectangle(origin.0 - 0.5, origin.1 - 0.5, dw + 1.0, dh + 1.0);
        let _ = cr.stroke();

        // 标注（与图共用"成片 → 视口"的变换；导出时会用同一套）
        if let Some(doc) = state.doc.clone() {
            if let Some(doc) = doc.borrow().as_ref() {
                draw_marks(
                    cr,
                    doc.marks(),
                    &view,
                    final_size,
                    &viewport,
                    MarkOverlay {
                        selected: state.selected,
                        draft: state.draft.as_ref(),
                    },
                );
            }
        }

        // 裁切遮罩 / 手柄 / 九宫格（只在屏幕上画，导出不画）
        if let Some(crop_state) = &state.crop {
            draw_crop_overlay(cr, crop_state.rect, final_size, &view, &viewport);
        }
    } else if let Some(message) = &state.message {
        draw_message(cr, w, h, message);
    }

    state.last_frame_ms = started.elapsed().as_secs_f64() * 1000.0;
    state.last_level = level_index;
    tracing::debug!(
        ms = state.last_frame_ms,
        level = level_index,
        levels = painted.as_ref().map(|p| p.level_count()).unwrap_or(0),
        "绘制一帧"
    );
    level_index
}

/// 从全分辨率那一级抠出区域 → 用 core 的像素算法抹掉 → 得到一个可以直接贴回去的小 surface。
fn build_redaction(
    full: &crate::artwork::PaintedLevel,
    frame: Frame,
    base: (u32, u32),
    rect: mojia_image_core::RectF,
    style: mojia_image_core::RedactStyle,
) -> Option<cairo::ImageSurface> {
    let region = mojia_image_core::RectI::new(
        rect.x.round() as i32,
        rect.y.round() as i32,
        rect.w.round() as i32,
        rect.h.round() as i32,
    );
    let mut patch = region_of(full, frame, base, region)?;
    // cairo 的 ARgb32 是**预乘**的；像素算法要在非预乘上做，否则半透明处会被算歪
    let mut raster = unpremultiply(&mut patch)?;
    let full_rect = mojia_image_core::RectI::full((raster.width, raster.height));
    mojia_image_core::redact::apply(&mut raster, full_rect, style);
    premultiply_into(&raster, &mut patch)?;
    Some(patch)
}

/// cairo ARgb32（预乘 BGRA）→ 非预乘 RGBA 的 `Raster`。
pub(crate) fn unpremultiply(surface: &mut cairo::ImageSurface) -> Option<mojia_image_core::Raster> {
    let (w, h) = (surface.width() as u32, surface.height() as u32);
    if w == 0 || h == 0 {
        return None;
    }
    let stride = surface.stride() as usize;
    let data = surface.data().ok()?;
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h as usize {
        for x in 0..w as usize {
            let i = y * stride + x * 4;
            let a = data[i + 3];
            let (b, g, r) = (data[i], data[i + 1], data[i + 2]);
            let un = |c: u8| -> u8 {
                if a == 0 {
                    0
                } else if a == 255 {
                    c
                } else {
                    ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8
                }
            };
            pixels.extend_from_slice(&[un(r), un(g), un(b), a]);
        }
    }
    mojia_image_core::Raster::new(w, h, pixels).ok()
}

/// 整块 surface → 非预乘 RGBA 的 `Raster`（导出/复制用）。
pub(crate) fn surface_to_raster(
    surface: &mut cairo::ImageSurface,
) -> Option<mojia_image_core::Raster> {
    unpremultiply(surface)
}

/// 非预乘 RGBA → 写回 cairo 的预乘 BGRA surface。
pub(crate) fn premultiply_into(
    raster: &mojia_image_core::Raster,
    surface: &mut cairo::ImageSurface,
) -> Option<()> {
    let stride = surface.stride() as usize;
    {
        let mut data = surface.data().ok()?;
        for y in 0..raster.height as usize {
            for x in 0..raster.width as usize {
                let src = (y * raster.width as usize + x) * 4;
                let dst = y * stride + x * 4;
                let a = u32::from(raster.pixels[src + 3]);
                let mul = |c: u8| ((u32::from(c) * a + 127) / 255) as u8;
                data[dst] = mul(raster.pixels[src + 2]);
                data[dst + 1] = mul(raster.pixels[src + 1]);
                data[dst + 2] = mul(raster.pixels[src]);
                data[dst + 3] = raster.pixels[src + 3];
            }
        }
    }
    surface.mark_dirty();
    Some(())
}

/// 把某一级 LOD 画进"成片空间"（调用方先 `translate(origin); scale(view.scale)`）。
///
/// 这段链路的顺序是**校对过的**（`--experiment frame-render` 逐像素比过）：
/// 从右往左读是「level → base → 已定向 → 成片」。
pub(crate) fn paint_level(
    cr: &cairo::Context,
    level: &crate::artwork::PaintedLevel,
    frame: Frame,
    base: (u32, u32),
) {
    let crop = frame.crop_in(base);
    let _ = cr.save();
    cr.translate(-f64::from(crop.x), -f64::from(crop.y));
    let m = frame.d4.forward_matrix(base);
    cr.transform(cairo::Matrix::new(m[0], m[1], m[2], m[3], m[4], m[5]));
    let level_scale = f64::from(base.0) / f64::from(level.width);
    cr.scale(level_scale, level_scale);
    cr.rectangle(0.0, 0.0, f64::from(level.width), f64::from(level.height));
    let pattern = cairo::SurfacePattern::create(&level.surface);
    pattern.set_filter(if (level_scale - 1.0).abs() < 0.01 {
        cairo::Filter::Nearest
    } else {
        cairo::Filter::Bilinear
    });
    let _ = cr.set_source(&pattern);
    let _ = cr.fill();
    let _ = cr.restore();
}

/// 把一块成片区域从某一级里抠出来（用于遮挡：先复制像素再做像素级处理）。
pub(crate) fn region_of(
    level: &crate::artwork::PaintedLevel,
    frame: Frame,
    base: (u32, u32),
    region: mojia_image_core::RectI,
) -> Option<cairo::ImageSurface> {
    let (w, h) = (region.w, region.h);
    if w <= 0 || h <= 0 {
        return None;
    }
    let target = cairo::ImageSurface::create(cairo::Format::ARgb32, w, h).ok()?;
    {
        let cr = cairo::Context::new(&target).ok()?;
        // 区域左上角为原点：local → final → 已定向 → base → level
        //
        // 符号是**负**的：我们要让"成片的 (region.x, region.y)"落到临时面的 (0,0)，
        // 而 `paint_level` 给的是"level → 成片"的链，所以要先把成片坐标平移 -region。
        // （写成 +region 会变成"把图左上角搬到 (region.x, region.y)"——踩过一次。）
        cr.translate(-f64::from(region.x), -f64::from(region.y));
        paint_level(&cr, level, frame, base);
    }
    Some(target)
}

/// 画所有标注 + 选中框 + 正在拖的草稿。
///
/// 坐标系：进来时是"成片 → 视口"的那套变换（与图完全一致），所以标注重叠在图上，
/// 缩放/平移时一起动。线宽用的是**成片像素**，于是会随缩放变粗变细 —— 这正是
/// "标注是图的一部分"的语义（导出时也是这个粗细）。
fn draw_marks(
    cr: &cairo::Context,
    marks: &[Mark],
    view: &View,
    final_size: (u32, u32),
    viewport: &Viewport,
    overlay: MarkOverlay<'_>,
) {
    let MarkOverlay { selected, draft } = overlay;
    let origin = view.origin(final_size, viewport);
    let _ = cr.save();
    cr.translate(origin.0, origin.1);
    cr.scale(view.scale, view.scale);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_join(cairo::LineJoin::Round);

    for mark in marks {
        draw_mark(cr, &mark.body);
    }
    if let Some(draft) = draft {
        draw_draft(cr, draft);
    }

    // 选中框：虚线 + 4 个角点（只在标注模式里显示）
    if let Some(id) = selected {
        if let Some(mark) = marks.iter().find(|mark| mark.id == id) {
            let bbox = mark.bbox().expand(4.0);
            let scale = view.scale.max(1e-6);
            cr.set_source_rgba(0.35, 0.65, 1.0, 0.95);
            cr.set_line_width(1.5 / scale);
            // 虚线的节奏按**屏幕像素**定，缩放时看起来才稳定
            cr.set_dash(&[6.0 / scale, 4.0 / scale], 0.0);
            cr.rectangle(bbox.x, bbox.y, bbox.w, bbox.h);
            let _ = cr.stroke();
            cr.set_dash(&[], 0.0);
        }
    }
    let _ = cr.restore();
}

/// 画标注时的"叠加层"信息（选中框、正在拖的草稿）。
struct MarkOverlay<'a> {
    selected: Option<MarkId>,
    draft: Option<&'a Draft>,
}

fn set_color(cr: &cairo::Context, color: Color) {
    let (r, g, b, a) = color.unit();
    cr.set_source_rgba(r, g, b, a);
}

pub(crate) fn draw_mark(cr: &cairo::Context, body: &MarkBody) {
    match body {
        MarkBody::Line {
            from,
            to,
            width,
            color,
            arrow,
        } => {
            set_color(cr, *color);
            cr.set_line_width(*width);
            cr.move_to(from.x, from.y);
            cr.line_to(to.x, to.y);
            let _ = cr.stroke();
            if *arrow {
                draw_arrow_head(cr, *from, *to, *width);
            }
        }
        MarkBody::Box {
            rect,
            width,
            color,
            ellipse,
            fill,
        } => {
            if let Some(fill) = fill {
                set_color(cr, *fill);
                box_path(cr, *rect, *ellipse);
                let _ = cr.fill();
            }
            set_color(cr, *color);
            cr.set_line_width(*width);
            box_path(cr, *rect, *ellipse);
            let _ = cr.stroke();
        }
        MarkBody::Badge {
            at,
            radius,
            text,
            bg,
        } => {
            set_color(cr, *bg);
            cr.arc(at.x, at.y, *radius, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
            // 数字：白色，字号按半径定
            cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
            cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
            cr.set_font_size(radius * 1.15);
            if let Ok(extents) = cr.text_extents(text) {
                cr.move_to(
                    at.x - extents.width() / 2.0 - extents.x_bearing(),
                    at.y + extents.height() / 2.0 - radius * 0.1,
                );
                let _ = cr.show_text(text);
            }
        }
        MarkBody::Text {
            at,
            text,
            size,
            color,
        } => {
            set_color(cr, *color);
            cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
            cr.set_font_size(*size);
            cr.move_to(at.x, at.y);
            let _ = cr.show_text(text);
        }
        MarkBody::Highlight {
            points,
            width,
            color,
        } => {
            let Some((first, rest)) = points.split_first() else {
                return;
            };
            // 荧光笔：半透明、加宽、圆头（叠在图上像马克笔）
            let (r, g, b, _) = color.unit();
            cr.set_source_rgba(r, g, b, 0.38);
            cr.set_line_width(width * 2.2);
            cr.move_to(first.x, first.y);
            for p in rest {
                cr.line_to(p.x, p.y);
            }
            let _ = cr.stroke();
        }
        // 遮挡不走这里：它在图像绘制阶段就把像素换掉了（见 `draw` 里的注释），
        // 因为要"抹掉下面的图"，画一个不透明的色块既不对也不安全。
        MarkBody::Redact { .. } => {}
        MarkBody::Pen {
            points,
            width,
            color,
        } => {
            let Some((first, rest)) = points.split_first() else {
                return;
            };
            set_color(cr, *color);
            cr.set_line_width(*width);
            cr.move_to(first.x, first.y);
            for p in rest {
                cr.line_to(p.x, p.y);
            }
            let _ = cr.stroke();
        }
    }
}

fn draw_draft(cr: &cairo::Context, draft: &Draft) {
    let body = match draft {
        Draft::Line { from, to, arrow } => MarkBody::Line {
            from: *from,
            to: *to,
            width: 3.0,
            color: Color::rgb(0x3b, 0x8e, 0xf5),
            arrow: *arrow,
        },
        Draft::Box { from, to, ellipse } => MarkBody::Box {
            rect: RectF::from_points(*from, *to),
            width: 3.0,
            color: Color::rgb(0x3b, 0x8e, 0xf5),
            ellipse: *ellipse,
            fill: None,
        },
        Draft::Pen { points } => MarkBody::Pen {
            points: points.clone(),
            width: 3.0,
            color: Color::rgb(0x3b, 0x8e, 0xf5),
        },
    };
    if let Draft::Box { from, to, .. } = draft {
        // 遮挡类工具拖的时候只画个框提示范围（真效果要等提交后按像素重算）
        let rect = RectF::from_points(*from, *to);
        cr.set_source_rgba(0.23, 0.56, 0.96, 0.20);
        cr.rectangle(rect.x, rect.y, rect.w, rect.h);
        let _ = cr.fill();
    }
    draw_mark(cr, &body);
}

fn box_path(cr: &cairo::Context, rect: RectF, ellipse: bool) {
    if ellipse {
        let center = rect.center();
        let (rx, ry) = (rect.w / 2.0, rect.h / 2.0);
        if rx <= 0.0 || ry <= 0.0 {
            return;
        }
        // 在缩放后的坐标系里画圆，路径本身回到成片坐标 —— 描边宽度才是均匀的
        let _ = cr.save();
        cr.translate(center.x, center.y);
        cr.scale(rx, ry);
        cr.arc(0.0, 0.0, 1.0, 0.0, std::f64::consts::TAU);
        let _ = cr.restore();
    } else {
        cr.rectangle(rect.x, rect.y, rect.w, rect.h);
    }
}

fn draw_arrow_head(cr: &cairo::Context, from: Point, to: Point, width: f64) {
    let (dx, dy) = (to.x - from.x, to.y - from.y);
    let length = (dx * dx + dy * dy).sqrt();
    if length < 1e-6 {
        return;
    }
    let (ux, uy) = (dx / length, dy / length);
    let head = (width * 4.0).max(10.0);
    let (spread_x, spread_y) = (-uy, ux);
    let base = Point::new(to.x - ux * head, to.y - uy * head);
    cr.move_to(to.x, to.y);
    cr.line_to(
        base.x + spread_x * head * 0.45,
        base.y + spread_y * head * 0.45,
    );
    cr.line_to(
        base.x - spread_x * head * 0.45,
        base.y - spread_y * head * 0.45,
    );
    cr.close_path();
    let _ = cr.fill();
}

/// 裁切叠加层：四块遮罩 + 白框 + 三分线 + 8 个手柄（都在**视口**坐标里画）。
fn draw_crop_overlay(
    cr: &cairo::Context,
    rect: RectI,
    final_size: (u32, u32),
    view: &View,
    viewport: &Viewport,
) {
    let (x0, y0) = view.to_view((f64::from(rect.x), f64::from(rect.y)), final_size, viewport);
    let (x1, y1) = view.to_view(
        (f64::from(rect.right()), f64::from(rect.bottom())),
        final_size,
        viewport,
    );
    let (w, h) = (x1 - x0, y1 - y0);
    if w <= 0.0 || h <= 0.0 {
        return;
    }

    // 框外压暗（四块，避免用 even-odd 规则再拼一次路径）
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.55);
    for (mx, my, mw, mh) in [
        (0.0, 0.0, viewport.width, y0.max(0.0)),
        (0.0, y1, viewport.width, (viewport.height - y1).max(0.0)),
        (0.0, y0, x0.max(0.0), h),
        (x1, y0, (viewport.width - x1).max(0.0), h),
    ] {
        cr.rectangle(mx, my, mw, mh);
    }
    let _ = cr.fill();

    // 三分线
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.35);
    cr.set_line_width(1.0);
    for i in 1..3 {
        let fx = x0 + w * f64::from(i) / 3.0;
        let fy = y0 + h * f64::from(i) / 3.0;
        cr.move_to(fx, y0);
        cr.line_to(fx, y1);
        cr.move_to(x0, fy);
        cr.line_to(x1, fy);
    }
    let _ = cr.stroke();

    // 选区边框
    cr.set_source_rgb(1.0, 1.0, 1.0);
    cr.set_line_width(2.0);
    cr.rectangle(x0, y0, w, h);
    let _ = cr.stroke();

    // 8 个手柄
    const SIZE: f64 = 8.0;
    let handles = [
        (x0, y0),
        (x0 + w / 2.0, y0),
        (x1, y0),
        (x0, y0 + h / 2.0),
        (x1, y0 + h / 2.0),
        (x0, y1),
        (x0 + w / 2.0, y1),
        (x1, y1),
    ];
    cr.set_source_rgb(1.0, 1.0, 1.0);
    for (hx, hy) in handles {
        cr.rectangle(hx - SIZE / 2.0, hy - SIZE / 2.0, SIZE, SIZE);
    }
    let _ = cr.fill_preserve();
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.6);
    cr.set_line_width(1.0);
    let _ = cr.stroke();
}

fn draw_message(cr: &cairo::Context, w: f64, h: f64, message: &str) {
    if message.is_empty() {
        return;
    }
    cr.set_source_rgb(0.62, 0.62, 0.67);
    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
    cr.set_font_size(15.0);
    let lines: Vec<&str> = message.lines().collect();
    let line_height = 22.0;
    let total = line_height * lines.len() as f64;
    let mut y = (h - total) / 2.0 + 16.0;
    for line in lines {
        if let Ok(extents) = cr.text_extents(line) {
            let x = (w - extents.width()) / 2.0 - extents.x_bearing();
            cr.move_to(x, y);
            let _ = cr.show_text(line);
        }
        y += line_height;
    }
}

/// 8px 方格的棋盘格图案（一次建好，反复用；格子在**图像坐标**里，所以随缩放放大）。
fn checker_pattern() -> cairo::SurfacePattern {
    const CELL: i32 = 8;
    let mut surface =
        cairo::ImageSurface::create(cairo::Format::ARgb32, CELL * 2, CELL * 2).expect("建棋盘格");
    {
        let mut data = surface.data().expect("棋盘格 data");
        let stride = data.len() / (CELL as usize * 2);
        for y in 0..CELL * 2 {
            for x in 0..CELL * 2 {
                let dark = (x / CELL + y / CELL) % 2 == 0;
                let value = if dark { 0x28u8 } else { 0x33 };
                let offset = y as usize * stride + x as usize * 4;
                // ARgb32（小端 BGRA）预乘：灰色不透明 → B=G=R=v、A=0xff
                data[offset..offset + 4].copy_from_slice(&[value, value, value, 0xff]);
            }
        }
    }
    surface.mark_dirty();
    let pattern = cairo::SurfacePattern::create(&surface);
    pattern.set_extend(cairo::Extend::Repeat);
    pattern.set_filter(cairo::Filter::Nearest);
    pattern
}
