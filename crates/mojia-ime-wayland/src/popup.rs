//! 候选窗：一块 `wl_shm` 表面，自己画字。
//!
//! 为什么不用 GTK：输入法候选窗必须
//! 1. **快**：按键到候选出现之间不能有 100ms 的 toolkit 启动成本；
//! 2. **小**：它是常驻进程，不该链接一整套 GTK/Cairo；
//! 3. **位置正确**：Wayland 下普通窗口无法自己定位，只有
//!    `zwp_input_popup_surface_v2` 能让合成器把它摆在光标下面。
//!
//! 所以这里只有：一块 ARGB8888 共享内存 + `ab_glyph` 光栅化 + 三缓冲轮转。

use std::os::fd::{AsFd, FromRawFd, OwnedFd};

use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
use fontdb::{Family, Query, Stretch, Style, Weight};
use wayland_client::{
    protocol::{wl_buffer, wl_shm, wl_surface},
    QueueHandle,
};

use mojia_ime_session::View;


const PADDING: i32 = 8;
const ITEM_PAD_X: i32 = 8;
const ITEM_PAD_Y: i32 = 5;
const FONT_SIZE: f32 = 17.0;
const CORNER_RADIUS: i32 = 6;
const BG: u32 = 0xff2b2b2b;
const FG: u32 = 0xffececec;
const FG_INDEX: u32 = 0xffffffff;
const SEL_BG: u32 = 0xff3d6fbf;

/// 一块可复用的共享内存缓冲。
struct Slot {
    buffer: wl_buffer::WlBuffer,
    /// 共享内存的 fd：mmap 之后其实可以关掉，但留着能保证 pool 的生命周期
    /// 明确、也方便以后做真正的双缓冲调度。
    _file: OwnedFd,
    data: *mut u8,
    len: usize,
    width: i32,
    height: i32,
}

impl Slot {
    fn pixels(&mut self) -> &mut [u32] {
        // SAFETY: `data` 指向我们自己 mmap 的一段可写内存，长度 `len`。
        unsafe { std::slice::from_raw_parts_mut(self.data as *mut u32, self.len / 4) }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        if !self.data.is_null() {
            unsafe { libc::munmap(self.data as *mut _, self.len) };
        }
    }
}

pub struct CandidatePopup {
    surface: wl_surface::WlSurface,
    /// 留着保证 popup 角色不提前析构（surface 的角色由这个对象持有）。
    _popup: wayland_protocols_misc::zwp_input_method_v2::client::zwp_input_popup_surface_v2::ZwpInputPopupSurfaceV2,
    shm: wl_shm::WlShm,
    font: Option<FontVec>,
    slots: Vec<Slot>,
    next_slot: usize,
    shown: bool,
    /// 光标矩形（相对 text-input 表面），只用于调试/日志
    text_rect: (i32, i32, i32, i32),
}

impl CandidatePopup {
    pub fn new(
        surface: wl_surface::WlSurface,
        popup: wayland_protocols_misc::zwp_input_method_v2::client::zwp_input_popup_surface_v2::ZwpInputPopupSurfaceV2,
        shm: wl_shm::WlShm,
        qh: &QueueHandle<crate::app::App>,
    ) -> Self {
        let _ = qh;
        Self {
            surface,
            _popup: popup,
            shm,
            font: load_font(),
            slots: Vec::new(),
            next_slot: 0,
            shown: false,
            text_rect: (0, 0, 0, 0),
        }
    }

    pub fn set_text_rect(&mut self, x: i32, y: i32, w: i32, h: i32) {
        self.text_rect = (x, y, w, h);
    }

    /// 按当前 UI 快照重画候选窗；没有候选时隐藏。
    pub fn update(
        &mut self,
        view: &View,
        page_size: usize,
        qh: &QueueHandle<crate::app::App>,
    ) {
        // 字体先"借出来"：`slot_for` 要 &mut self，而 FontVec 动辄几十 MB，
        // 不能每帧 clone。
        let Some(font) = self.font.take() else {
            return;
        };
        self.update_with(&font, view, page_size, qh);
        self.font = Some(font);
    }

    fn update_with(
        &mut self,
        font: &FontVec,
        view: &View,
        page_size: usize,
        qh: &QueueHandle<crate::app::App>,
    ) {
        let page = page_items(view, page_size);
        if page.is_empty() {
            self.hide();
            return;
        }

        let layout = Layout::compute(font, &page, view.cursor as i32 - page.start as i32);
        if layout.width <= 0 || layout.height <= 0 {
            self.hide();
            return;
        }

        let buffer = {
            let Some(slot) = self.slot_for(layout.width, layout.height, qh) else {
                tracing::warn!("候选窗共享内存分配失败");
                return;
            };
            draw(
                slot.pixels(),
                layout.width,
                layout.height,
                font,
                &page.items,
                layout.selected,
                layout,
            );
            slot.buffer.clone()
        };

        self.surface.attach(Some(&buffer), 0, 0);
        self.surface
            .damage_buffer(0, 0, layout.width, layout.height);
        self.surface.commit();
        self.shown = true;
    }

    pub fn hide(&mut self) {
        if self.shown {
            self.surface.attach(None, 0, 0);
            self.surface.commit();
            self.shown = false;
        }
    }

    fn slot_for(
        &mut self,
        width: i32,
        height: i32,
        qh: &QueueHandle<crate::app::App>,
    ) -> Option<&mut Slot> {
        // 三缓冲轮转：合成器可能还在读上一帧，不能原地改写。
        if self.slots.len() < 3 {
            let stride = width * 4;
            let len = (stride * height) as usize;
            self.slots.push(create_slot(&self.shm, width, height, stride, len, qh)?);
        }
        let index = self.next_slot % self.slots.len();
        let need_realloc = {
            let slot = &self.slots[index];
            slot.width < width || slot.height < height
        };
        if need_realloc {
            let stride = width * 4;
            let len = (stride * height) as usize;
            let slot = &mut self.slots[index];
            slot.buffer.destroy();
            *slot = create_slot(&self.shm, width, height, stride, len, qh)?;
        }
        self.next_slot = index + 1;
        let slot = &mut self.slots[index];
        slot.width = width;
        slot.height = height;
        Some(slot)
    }
}

fn page_items(view: &View, page_size: usize) -> Page {
    let page_size = page_size.max(1);
    if view.items.is_empty() {
        return Page::default();
    }
    let cursor = (view.cursor as usize).min(view.items.len() - 1);
    let start = (cursor / page_size) * page_size;
    let end = (start + page_size).min(view.items.len());
    Page {
        items: view.items[start..end].to_vec(),
        start,
    }
}

#[derive(Default, Clone)]
struct Page {
    items: Vec<String>,
    start: usize,
}

impl Page {
    fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

#[derive(Clone, Copy)]
struct Layout {
    width: i32,
    height: i32,
    item_height: i32,
    selected: i32,
}

impl Layout {
    fn compute(font: &FontVec, page: &Page, selected: i32) -> Self {
        let scaled = font.as_scaled(PxScale::from(FONT_SIZE));
        let line = (scaled.ascent() - scaled.descent() + scaled.line_gap()).ceil() as i32;
        let item_height = line + ITEM_PAD_Y * 2;
        let text_width = page
            .items
            .iter()
            .map(|text| measure(font, text))
            .max()
            .unwrap_or(0);
        Self {
            width: text_width + ITEM_PAD_X * 2,
            height: item_height * page.items.len() as i32 + PADDING * 2,
            item_height,
            selected,
        }
    }
}

fn measure(font: &FontVec, text: &str) -> i32 {
    let scaled = font.as_scaled(PxScale::from(FONT_SIZE));
    let mut width = 0.0f32;
    let mut last = None;
    for ch in text.chars() {
        let glyph = scaled.scaled_glyph(ch);
        if let Some(prev) = last {
            width += scaled.kern(prev, glyph.id);
        }
        width += scaled.h_advance(glyph.id);
        last = Some(glyph.id);
    }
    width.ceil() as i32 + 2
}

fn create_slot(
    shm: &wl_shm::WlShm,
    width: i32,
    height: i32,
    stride: i32,
    len: usize,
    qh: &QueueHandle<crate::app::App>,
) -> Option<Slot> {
    let file = memfd(len)?;
    let fd = file.as_fd();
    let pool = shm.create_pool(fd, len as i32, qh, ());
    let buffer = pool.create_buffer(
        0,
        width,
        height,
        stride,
        wl_shm::Format::Argb8888,
        qh,
        (),
    );
    pool.destroy();

    let data = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            len,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_SHARED,
            std::os::fd::AsRawFd::as_raw_fd(&file),
            0,
        )
    };
    if data == libc::MAP_FAILED {
        return None;
    }
    Some(Slot {
        buffer,
        _file: file,
        data: data as *mut u8,
        len,
        width,
        height,
    })
}

fn memfd(len: usize) -> Option<OwnedFd> {
    let name = c"mojia-ime-candidates";
    let fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return None;
    }
    let file = unsafe { OwnedFd::from_raw_fd(fd) };
    if unsafe { libc::ftruncate(std::os::fd::AsRawFd::as_raw_fd(&file), len as libc::off_t) } != 0 {
        return None;
    }
    Some(file)
}

fn draw(
    pixels: &mut [u32],
    width: i32,
    height: i32,
    font: &FontVec,
    items: &[String],
    selected: i32,
    layout: Layout,
) {
    pixels.fill(BG);
    round_corners(pixels, width, height);

    let scaled = font.as_scaled(PxScale::from(FONT_SIZE));
    for (index, text) in items.iter().enumerate() {
        let top = PADDING + index as i32 * layout.item_height;
        if index as i32 == selected {
            fill_rect(
                pixels,
                width,
                height,
                PADDING / 2,
                top,
                width - PADDING,
                layout.item_height,
                SEL_BG,
            );
        }
        let baseline = top + ITEM_PAD_Y + scaled.ascent().ceil() as i32;
        let color = if index as i32 == selected { FG_INDEX } else { FG };
        draw_text(
            pixels, width, height, font, text, ITEM_PAD_X, baseline, color,
        );
    }
}

fn round_corners(pixels: &mut [u32], width: i32, height: i32) {
    for y in 0..CORNER_RADIUS {
        for x in 0..CORNER_RADIUS {
            let dx = CORNER_RADIUS - x;
            let dy = CORNER_RADIUS - y;
            if dx * dx + dy * dy > CORNER_RADIUS * CORNER_RADIUS {
                for (px, py) in [(x, y), (width - 1 - x, y), (x, height - 1 - y), (width - 1 - x, height - 1 - y)] {
                    if px >= 0 && py >= 0 && px < width && py < height {
                        pixels[(py * width + px) as usize] = 0;
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn fill_rect(
    pixels: &mut [u32],
    width: i32,
    height: i32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    color: u32,
) {
    for py in y.max(0)..(y + h).min(height) {
        for px in x.max(0)..(x + w).min(width) {
            pixels[(py * width + px) as usize] = color;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_text(
    pixels: &mut [u32],
    width: i32,
    height: i32,
    font: &FontVec,
    text: &str,
    x: i32,
    baseline: i32,
    color: u32,
) {
    let scaled = font.as_scaled(PxScale::from(FONT_SIZE));
    let mut pen_x = x as f32;
    for ch in text.chars() {
        let glyph = scaled.scaled_glyph(ch);
        let advance = scaled.h_advance(glyph.id);
        if let Some(outline) = scaled.outline_glyph(glyph) {
            let bounds = outline.px_bounds();
            outline.draw(|gx, gy, coverage| {
                let px = bounds.min.x as i32 + gx as i32 + pen_x as i32;
                let py = bounds.min.y as i32 + gy as i32 + baseline;
                blend(pixels, width, height, px, py, color, coverage);
            });
        }
        pen_x += advance;
    }
}

fn blend(pixels: &mut [u32], width: i32, height: i32, x: i32, y: i32, color: u32, alpha: f32) {
    if x < 0 || y < 0 || x >= width || y >= height {
        return;
    }
    let index = (y * width + x) as usize;
    let dst = pixels[index];
    let a = alpha.clamp(0.0, 1.0);
    let mix = |s: u32, d: u32| ((s as f32 * a) + (d as f32 * (1.0 - a))).round() as u32;
    let r = mix((color >> 16) & 0xff, (dst >> 16) & 0xff);
    let g = mix((color >> 8) & 0xff, (dst >> 8) & 0xff);
    let b = mix(color & 0xff, dst & 0xff);
    pixels[index] = 0xff00_0000 | (r << 16) | (g << 8) | b;
}

/// 找一个真能显示汉字的字体。
///
/// `fontdb` 的家族查询在缺字体时会静默回退到 DejaVu（没有 CJK 字形，候选窗全是
/// 豆腐块），所以先按家族查，再退化成"扫描所有字体，挑第一个有「你」的"。
fn load_font() -> Option<FontVec> {
    let mut db = fontdb::Database::new();
    db.load_system_fonts();

    let families = [
        Family::Name("Noto Sans CJK SC"),
        Family::Name("Noto Sans CJK"),
        Family::Name("Source Han Sans SC"),
        Family::Name("WenQuanYi Micro Hei"),
        Family::Name("WenQuanYi Zen Hei"),
        Family::SansSerif,
    ];
    let query = Query {
        families: &families,
        weight: Weight::NORMAL,
        stretch: Stretch::Normal,
        style: Style::Normal,
    };
    if let Some(id) = db.query(&query) {
        if let Some(font) = font_for(&db, id) {
            if font.glyph_id('你').0 != 0 {
                return Some(font);
            }
        }
    }
    let ids: Vec<_> = db.faces().map(|face| face.id).collect();
    ids.into_iter()
        .filter_map(|id| font_for(&db, id))
        .find(|font| font.glyph_id('你').0 != 0)
}

fn font_for(db: &fontdb::Database, id: fontdb::ID) -> Option<FontVec> {
    let (data, index) = db.with_face_data(id, |data, index| (data.to_vec(), index))?;
    FontVec::try_from_vec_and_index(data, index).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::byte_offset;

    fn view(items: &[&str], cursor: u32) -> View {
        View {
            preedit: "ni".into(),
            caret: 2,
            preedit_visible: true,
            items: items.iter().map(|s| s.to_string()).collect(),
            cursor,
            lookup_visible: true,
        }
    }

    #[test]
    fn page_contains_the_highlighted_candidate() {
        let view = view(&["a", "b", "c", "d", "e", "f"], 4);
        let page = page_items(&view, 3);
        assert_eq!(page.items, vec!["d", "e", "f"]);
        assert_eq!(page.start, 3);
    }

    #[test]
    fn empty_view_has_no_page() {
        let view = View::default();
        assert!(page_items(&view, 5).is_empty());
    }

    #[test]
    fn cursor_is_clamped_into_the_list() {
        let view = view(&["a", "b"], 99);
        let page = page_items(&view, 5);
        assert_eq!(page.items.len(), 2);
    }

    #[test]
    fn byte_offsets_follow_characters() {
        assert_eq!(byte_offset("nihao", 3), 3);
        assert_eq!(byte_offset("你好", 1), 3);
        assert_eq!(byte_offset("nihao", 99), 5);
    }
}
