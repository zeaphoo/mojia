//! X11 窗口的服务端装饰（SSD）。
//!
//! Wayland 客户端（GTK/Qt）自己有 CSD，X11 客户端大多**依赖 WM 画标题栏**。
//! 我们不给 X11 窗口加装饰的话，它们就是一块没有边、没法拖、没法关的裸画面。
//!
//! ## 做法（参考 anvil 的 `shell/ssd.rs`）
//!
//! 标题栏是**合成器画在窗口上方的一条矩形**，不属于客户端表面：
//! - 背景 + 两个按钮（最大化、关闭）都是 `SolidColorBuffer`，悬停时换颜色
//! - 标题栏高度 `HEADER_HEIGHT`，按钮宽 `BUTTON_WIDTH`
//! - 位置：`header_rect(client)` = 客户区左上角往上一条
//!
//! ## 为什么客户区要往下让
//!
//! 吸附/最大化时客户区仍然由我们 configure。如果标题栏直接盖在客户区上面，
//! 最大化时标题栏就跑到工作区外面去了。所以**吸附/最大化给 X11 窗口的矩形
//! 要在顶部扣掉标题栏**（见 `wm.rs::snap_window`），这样标题栏始终在工作区内。
//!
//! 标题文字暂不绘制（要引入字形光栅化）；和 anvil 一样先只画背景与按钮。

use std::cell::{RefCell, RefMut};

use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
                solid::{SolidColorBuffer, SolidColorRenderElement},
                Kind,
            },
            gles::GlesRenderer,
        },
    },
    desktop::Window,
    utils::{Logical, Point, Scale, Size, Transform},
};

/// 标题栏高度（逻辑像素）
pub const HEADER_HEIGHT: i32 = 26;
/// 窗口边框宽度（视觉 + 缩放命中）
pub const BORDER_WIDTH: i32 = 1;
/// 缩放命中带（从边框往里算多少像素算"抓到边了"）
pub const RESIZE_BAND: i32 = 6;
/// 边框颜色（比标题栏亮一点，给出"有边"的视觉暗示）
const BORDER_COLOR: [f32; 4] = [0.22, 0.24, 0.30, 1.0];
/// 按钮宽度
pub const BUTTON_WIDTH: i32 = 32;

/// 深色标题栏配色（和 Shell 的暗色主题一致）
const BG_COLOR: [f32; 4] = [0.105, 0.115, 0.145, 1.0];
const CLOSE_COLOR: [f32; 4] = [0.28, 0.20, 0.22, 1.0];
const CLOSE_COLOR_HOVER: [f32; 4] = [0.80, 0.24, 0.22, 1.0];
const MAX_COLOR: [f32; 4] = [0.19, 0.20, 0.24, 1.0];
const MAX_COLOR_HOVER: [f32; 4] = [0.28, 0.31, 0.37, 1.0];

/// 命中了标题栏的哪个部位
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderHit {
    /// 空白处：拖动窗口
    Titlebar,
    Maximize,
    Close,
}

/// 标题字号
const TITLE_PX: f32 = 12.0;
/// 标题左边距
const TITLE_PAD: i32 = 10;
/// 标题颜色（浅灰白）
const TITLE_COLOR: [u8; 3] = [0xdc, 0xde, 0xe6];

/// 标题栏用到的字体：主字体（拉丁）+ 回退字体（中日韩）
///
/// 为什么要两个：DejaVu 没有汉字字形，标题里有中文就全变成方框。
/// 逐字形判断"主字体有没有这个字"，没有就用回退字体。
struct TitleFonts {
    primary: FontVec,
    /// 中日韩回退（找不到就没有）
    cjk: Option<FontVec>,
}

fn load_first(paths: &[&str]) -> Option<FontVec> {
    for path in paths {
        if let Ok(bytes) = std::fs::read(path) {
            if let Ok(font) = FontVec::try_from_vec(bytes) {
                tracing::debug!(path, "标题栏字体已加载");
                return Some(font);
            }
        }
    }
    None
}

/// 字体只加载一次
fn title_fonts() -> Option<&'static TitleFonts> {
    static FONTS: std::sync::OnceLock<Option<TitleFonts>> = std::sync::OnceLock::new();
    FONTS
        .get_or_init(|| {
            let primary = load_first(&[
                "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
                "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
                "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
            ])?;
            // .ttc 合集 ab_glyph 不支持，所以只挑单体 .ttf 的 CJK 字体
            let cjk = load_first(&[
                "/usr/share/fonts/truetype/arphic-gbsn00lp/gbsn00lp.ttf",
                "/usr/share/fonts/truetype/arphic-uming/uming.ttc",
                "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
                "/usr/share/fonts/truetype/arphic-bkai00mp/bkai00mp.ttf",
            ]);
            if cjk.is_none() {
                tracing::warn!("没有可用的中日韩字体，标题里的汉字会显示成方框");
            }
            Some(TitleFonts { primary, cjk })
        })
        .as_ref()
}

/// 把一行文字光栅化成**预乘 alpha** 的 ARGB8888 位图。
///
/// 为什么预乘：smithay 的 memory render element 按预乘处理 alpha，
/// 不预乘的话边缘会发灰。
fn rasterize_title(text: &str, max_w: i32) -> Option<(Vec<u8>, i32, i32)> {
    rasterize(text, max_w, TITLE_COLOR, TITLE_PX)
}

/// 光栅化一段文字（指定颜色与字号）成预乘 alpha 的 ARGB8888 位图
fn rasterize(text: &str, max_w: i32, color: [u8; 3], px: f32) -> Option<(Vec<u8>, i32, i32)> {
    let fonts = title_fonts()?;
    let scale = PxScale::from(px);

    // 逐字选字体：主字体有字形就用主字体，否则用 CJK 回退
    let pick = |ch: char| -> (&FontVec, u16) {
        let id = fonts.primary.glyph_id(ch);
        if id.0 != 0 {
            return (&fonts.primary, id.0);
        }
        if let Some(cjk) = fonts.cjk.as_ref() {
            let fallback = cjk.glyph_id(ch);
            if fallback.0 != 0 {
                return (cjk, fallback.0);
            }
        }
        (&fonts.primary, id.0)
    };
    fn scaled_of(font: &FontVec, scale: PxScale) -> ab_glyph::PxScaleFont<&FontVec> {
        font.as_scaled(scale)
    }

    // 按可用宽度截断（粗略：按平均字宽估算，超出加省略号）
    let max_chars = ((max_w - TITLE_PAD * 2) as f32 / (px * 0.55)).max(1.0) as usize;
    let mut shown: String = text.chars().take(max_chars).collect();
    if shown.chars().count() < text.chars().count() {
        shown.pop();
        shown.push('…');
    }
    if shown.is_empty() {
        return None;
    }

    let width = (shown
        .chars()
        .map(|c| {
            let (font, _) = pick(c);
            scaled_of(font, scale).h_advance(font.glyph_id(c))
        })
        .sum::<f32>()
        .ceil() as i32)
        .max(1);
    let height = px.ceil() as i32 + 4;

    let mut pixels = vec![0u8; (width * height * 4) as usize];
    let mut caret = 0.0f32;
    for ch in shown.chars() {
        let (font, _) = pick(ch);
        let scaled = scaled_of(font, scale);
        let glyph_id = font.glyph_id(ch);
        let glyph = glyph_id.with_scale_and_position(scale, ab_glyph::point(caret, scaled.ascent()));
        caret += scaled.h_advance(glyph_id);
        if let Some(outlined) = font.outline_glyph(glyph) {
            let bounds = outlined.px_bounds();
            outlined.draw(|x, y, coverage| {
                let px = bounds.min.x as i32 + x as i32;
                let py = bounds.min.y as i32 + y as i32;
                if px < 0 || py < 0 || px >= width || py >= height {
                    return;
                }
                let alpha = (coverage * 255.0) as u8;
                let index = ((py * width + px) * 4) as usize;
                // 预乘：rgb 都乘上 alpha
                pixels[index] = (color[0] as u16 * alpha as u16 / 255) as u8;
                pixels[index + 1] = (color[1] as u16 * alpha as u16 / 255) as u8;
                pixels[index + 2] = (color[2] as u16 * alpha as u16 / 255) as u8;
                pixels[index + 3] = alpha;
            });
        }
    }
    Some((pixels, width, height))
}

/// 一个 X11 窗口的标题栏状态（放在 `Window::user_data` 里）
pub struct X11Frame {
    background: SolidColorBuffer,
    close: SolidColorBuffer,
    maximize: SolidColorBuffer,
    /// 上次绘制的宽度（宽度变了要重建 buffer）
    width: i32,
    hover: Option<HeaderHit>,
    /// 当前标题（变化时重新光栅化）
    title: String,
    title_buffer: Option<MemoryRenderBuffer>,
    title_size: Size<i32, Logical>,
    /// 左/右/下三条边框
    border_left: SolidColorBuffer,
    border_right: SolidColorBuffer,
    border_bottom: SolidColorBuffer,
    /// 按钮图标（× / □ / ⧉），按"是否最大化"缓存
    icons: Option<(bool, Vec<MemoryRenderBuffer>)>,
}

impl Default for X11Frame {
    fn default() -> Self {
        X11Frame {
            background: SolidColorBuffer::default(),
            close: SolidColorBuffer::default(),
            maximize: SolidColorBuffer::default(),
            width: 0,
            hover: None,
            title: String::new(),
            title_buffer: None,
            title_size: Size::from((0, 0)),
            border_left: SolidColorBuffer::default(),
            border_right: SolidColorBuffer::default(),
            border_bottom: SolidColorBuffer::default(),
            icons: None,
        }
    }
}

impl X11Frame {
    /// 取（或惰性创建）某个窗口的标题栏状态
    pub fn of(window: &Window) -> RefMut<'_, Self> {
        window
            .user_data()
            .insert_if_missing(RefCell::<X11Frame>::default);
        window
            .user_data()
            .get::<RefCell<X11Frame>>()
            .unwrap()
            .borrow_mut()
    }

    /// 标题栏矩形：客户区左上角往上一条
    pub fn header_rect(client: mojia_core::Rect) -> mojia_core::Rect {
        mojia_core::Rect::new(client.x, client.y - HEADER_HEIGHT, client.w, HEADER_HEIGHT)
    }

    /// 整个外框（标题栏 + 客户区 + 边框）
    pub fn frame_rect(client: mojia_core::Rect) -> mojia_core::Rect {
        mojia_core::Rect::new(
            client.x - BORDER_WIDTH,
            client.y - HEADER_HEIGHT - BORDER_WIDTH,
            client.w + BORDER_WIDTH * 2,
            client.h + HEADER_HEIGHT + BORDER_WIDTH * 2,
        )
    }

    /// 指针是不是抓在边框上（返回应该往哪个方向缩放）
    ///
    /// 注意：标题栏里的**按钮**优先于缩放（关闭按钮就贴着右上角，
    /// 让 6px 的缩放带抢走它就没法点关闭了），所以调用方要先看按钮。
    pub fn resize_hit(
        client: mojia_core::Rect,
        pos: mojia_core::Point,
    ) -> Option<crate::grabs::resize_grab::ResizeEdge> {
        use crate::grabs::resize_grab::ResizeEdge;

        let frame = Self::frame_rect(client);
        if !frame.contains(pos) {
            return None;
        }

        let mut edge = ResizeEdge::empty();
        if pos.x - frame.x < RESIZE_BAND {
            edge |= ResizeEdge::LEFT;
        } else if frame.x + frame.w - pos.x <= RESIZE_BAND {
            edge |= ResizeEdge::RIGHT;
        }
        if pos.y - frame.y < RESIZE_BAND {
            edge |= ResizeEdge::TOP;
        } else if frame.y + frame.h - pos.y <= RESIZE_BAND {
            edge |= ResizeEdge::BOTTOM;
        }

        if edge.is_empty() {
            None
        } else {
            Some(edge)
        }
    }

    /// 标题栏里命中哪个部位
    pub fn hit(client: mojia_core::Rect, pos: mojia_core::Point) -> Option<HeaderHit> {
        let header = Self::header_rect(client);
        if !header.contains(pos) {
            return None;
        }
        let right = header.x + header.w;
        if pos.x >= right - BUTTON_WIDTH {
            Some(HeaderHit::Close)
        } else if pos.x >= right - BUTTON_WIDTH * 2 {
            Some(HeaderHit::Maximize)
        } else {
            Some(HeaderHit::Titlebar)
        }
    }

    /// 更新悬停高亮（返回是否需要重绘）
    pub fn set_hover(&mut self, hover: Option<HeaderHit>) -> bool {
        if self.hover == hover {
            return false;
        }
        self.hover = hover;
        // 强制下次重建 buffer
        self.width = 0;
        true
    }

    /// 重建 buffer 并返回渲染元素（位置是**物理**坐标）
    /// 一帧要用的几何/状态（参数太多就打包一下）
    pub fn render(
        &mut self,
        renderer: &mut GlesRenderer,
        client: (i32, i32),
        title: &str,
        maximized: bool,
        location: Point<i32, smithay::utils::Physical>,
        scale: Scale<f64>,
    ) -> (
        Vec<SolidColorRenderElement>,
        Vec<MemoryRenderBufferRenderElement<GlesRenderer>>,
    ) {
        let (width, height) = client;
        if width <= 0 || height <= 0 {
            return (Vec::new(), Vec::new());
        }

        if self.width != width {
            self.width = width;
            self.background.update((width, HEADER_HEIGHT), BG_COLOR);
            let close_color = if self.hover == Some(HeaderHit::Close) {
                CLOSE_COLOR_HOVER
            } else {
                CLOSE_COLOR
            };
            let max_color = if self.hover == Some(HeaderHit::Maximize) {
                MAX_COLOR_HOVER
            } else {
                MAX_COLOR
            };
            self.close.update((BUTTON_WIDTH, HEADER_HEIGHT), close_color);
            self.maximize.update((BUTTON_WIDTH, HEADER_HEIGHT), max_color);
            self.border_left
                .update((BORDER_WIDTH, height + HEADER_HEIGHT), BORDER_COLOR);
            self.border_right
                .update((BORDER_WIDTH, height + HEADER_HEIGHT), BORDER_COLOR);
            self.border_bottom.update((width, BORDER_WIDTH), BORDER_COLOR);
        }

        // 标题文字：标题变了才重新光栅化
        if self.title != title {
            self.title = title.to_string();
            self.title_buffer = rasterize_title(title, width).map(|(pixels, w, h)| {
                self.title_size = Size::from((w, h));
                MemoryRenderBuffer::from_slice(
                    &pixels,
                    Fourcc::Argb8888,
                    (w, h),
                    scale.x.max(1.0) as i32,
                    Transform::Normal,
                    None,
                )
            });
        }

        // 按钮图标：× / □（最大化时是"还原"的 ⧉）
        if self.icons.as_ref().map(|(max, _)| *max) != Some(maximized) {
            let glyph_color = [0xf0, 0xf2, 0xf8];
            let mut buffers = Vec::new();
            if let Some((pixels, w, h)) = rasterize("×", BUTTON_WIDTH, glyph_color, 13.0) {
                buffers.push(MemoryRenderBuffer::from_slice(
                    &pixels,
                    Fourcc::Argb8888,
                    (w, h),
                    scale.x.max(1.0) as i32,
                    Transform::Normal,
                    None,
                ));
            }
            let glyph = if maximized { "⧉" } else { "□" };
            if let Some((pixels, w, h)) = rasterize(glyph, BUTTON_WIDTH, glyph_color, 12.0) {
                buffers.push(MemoryRenderBuffer::from_slice(
                    &pixels,
                    Fourcc::Argb8888,
                    (w, h),
                    scale.x.max(1.0) as i32,
                    Transform::Normal,
                    None,
                ));
            }
            self.icons = Some((maximized, buffers));
        }

        let mut icons = Vec::new();
        if let Some((_, buffers)) = self.icons.as_ref() {
            // 顺序与 pushed 的 solids 对应：第一个是关闭（最右），第二个是最大化
            let slots = [
                Point::<i32, Logical>::from((width - BUTTON_WIDTH, (HEADER_HEIGHT - 16) / 2)),
                Point::<i32, Logical>::from((
                    width - BUTTON_WIDTH * 2 + (BUTTON_WIDTH - 16) / 2,
                    (HEADER_HEIGHT - 16) / 2,
                )),
            ];
            for (buffer, slot) in buffers.iter().zip(slots) {
                let offset: Point<i32, smithay::utils::Physical> =
                    slot.to_physical_precise_round(scale);
                if let Ok(element) = MemoryRenderBufferRenderElement::from_buffer(
                    renderer,
                    location.to_f64() + offset.to_f64(),
                    buffer,
                    None,
                    None,
                    None,
                    Kind::Unspecified,
                ) {
                    icons.push(element);
                }
            }
        }

        let title_element = self.title_buffer.as_ref().and_then(|buffer| {
            let offset: Point<i32, smithay::utils::Physical> = Point::<i32, Logical>::from((
                TITLE_PAD,
                (HEADER_HEIGHT - self.title_size.h) / 2,
            ))
            .to_physical_precise_round(scale);
            MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                location.to_f64() + offset.to_f64(),
                buffer,
                None,
                None,
                None,
                Kind::Unspecified,
            )
            .ok()
        });

        let close_offset = Point::<i32, Logical>::from((width - BUTTON_WIDTH, 0));
        let max_offset = Point::<i32, Logical>::from((width - BUTTON_WIDTH * 2, 0));

        let side_offset = Point::<i32, Logical>::from((-BORDER_WIDTH, -HEADER_HEIGHT))
            .to_physical_precise_round(scale);
        let right_offset = Point::<i32, Logical>::from((width, -HEADER_HEIGHT))
            .to_physical_precise_round(scale);
        let bottom_offset = Point::<i32, Logical>::from((0, height))
            .to_physical_precise_round(scale);

        let solids = vec![
            SolidColorRenderElement::from_buffer(
                &self.border_left,
                location + side_offset,
                scale,
                1.0,
                Kind::Unspecified,
            ),
            SolidColorRenderElement::from_buffer(
                &self.border_right,
                location + right_offset,
                scale,
                1.0,
                Kind::Unspecified,
            ),
            SolidColorRenderElement::from_buffer(
                &self.border_bottom,
                location + bottom_offset,
                scale,
                1.0,
                Kind::Unspecified,
            ),
            SolidColorRenderElement::from_buffer(
                &self.background,
                location,
                scale,
                1.0,
                Kind::Unspecified,
            ),
            SolidColorRenderElement::from_buffer(
                &self.maximize,
                location + max_offset.to_physical_precise_round(scale),
                scale,
                1.0,
                Kind::Unspecified,
            ),
            SolidColorRenderElement::from_buffer(
                &self.close,
                location + close_offset.to_physical_precise_round(scale),
                scale,
                1.0,
                Kind::Unspecified,
            ),
        ];
        if let Some(element) = title_element {
            icons.push(element);
        }
        (solids, icons)
    }
}

/// 这个窗口需不需要我们画装饰。
///
/// 只给 X11 窗口画；全屏时不画（否则标题栏会破坏"全屏"的语义）。
pub fn needs_decoration(state: &crate::state::Mojia, window: &Window) -> bool {
    if window.x11_surface().is_none() {
        return false;
    }
    let Some(id) = state.id_of(window) else {
        return false;
    };
    !matches!(
        state.entry(id).map(|entry| entry.managed.kind),
        Some(mojia_wm::WindowKind::Fullscreen)
    )
}
