//! 截图：`<Print>` → 拖选区 → 存 PNG 到「图片/截图」+ 复制到剪贴板。
//!
//! ## 为什么界面在 Shell、不在合成器
//!
//! 选区要拖鼠标、要按 Esc/回车、要写 PNG、要碰剪贴板 —— 全是 GTK 的活。
//! 合成器那边只做一件事：**收到 `<Print>` 时转发"有人要截图"**
//! （`ServerMessage::Screenshot`）。它自己也能截（`wlr-screencopy` /
//! `ext-image-copy-capture` 都有），但它没有 UI。
//!
//! ## 关键顺序：**先截屏，再显示覆盖层**
//!
//! 反过来做就必然截到自己那张全屏覆盖层。所以流程是：
//!
//! ```text
//! 按 Print → 工作线程截整屏（此时桌面上什么都没加）→ 覆盖层显示这张图（压暗）
//!        → 用户拖选区（拖的只是本地图上的一块）→ 松手 → 裁剪 → 存盘 + 剪贴板
//! ```
//!
//! 附带好处：拖动零延迟（都是本地图），中途 Esc 不会留下任何文件。
//!
//! ## 线程
//!
//! 截屏是阻塞的（等 `buffer` 事件、等 `ready`），放工作线程（和 `thumbnail.rs`
//! 同一套思路）：GTK 主线程发请求 → 工作线程收发 → 抓到的整屏经 `mpsc` 回主线程。
//!
//! ## 只用 `wlr-screencopy`
//!
//! `ext-image-copy-capture` 的 output source 也能做，但 screencopy 是
//! "`copy` → 一整张 ARGB"，路径最短、失败点最少。不要 dmabuf：我们只需要像素。

use std::{os::fd::AsFd, rc::Rc, sync::mpsc, thread, time::Duration};

use gtk::prelude::*;
use memmap2::MmapMut;
use tracing::{debug, info, warn};
use wayland_client::{
    globals::{registry_queue_init, GlobalListContents},
    protocol::{wl_buffer, wl_output, wl_registry, wl_shm, wl_shm_pool},
    Connection, Dispatch, Proxy, QueueHandle,
};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1},
    zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
};

/// 选区（图像像素坐标）：x, y, w, h
type Region = (i32, i32, i32, i32);

/// 抓到的图像（RGBA8，非预乘）
#[derive(Clone)]
pub struct Frame {
    pub width: i32,
    pub height: i32,
    pub pixels: Vec<u8>,
}

/// 从 (x, y, w, h) 裁一块出来。纯函数，有单测。
///
/// 坐标是**图像像素**；超出边界会被夹回图内 —— 用户把选区拖到屏幕外时不该
/// panic，也不该截出黑边。
pub fn crop(pixels: &[u8], width: i32, height: i32, rect: Region) -> Frame {
    let (x, y, w, h) = rect;
    let x0 = x.clamp(0, width.max(0));
    let y0 = y.clamp(0, height.max(0));
    let x1 = (x + w).clamp(0, width.max(0));
    let y1 = (y + h).clamp(0, height.max(0));
    let (cw, ch) = ((x1 - x0).max(0), (y1 - y0).max(0));
    let mut out = Vec::with_capacity((cw * ch * 4) as usize);
    for row in 0..ch {
        let start = (((y0 + row) * width + x0) * 4) as usize;
        let end = (start + (cw * 4) as usize).min(pixels.len());
        out.extend_from_slice(&pixels[start..end]);
    }
    Frame {
        width: cw,
        height: ch,
        pixels: out,
    }
}

/// 存盘：`<图片目录>/截图/Screenshot from 2025-06-01 12-34-56.png`
pub fn save_png(
    frame: &Frame,
    now: (i32, i32, i32, i32, i32, i32),
) -> Result<std::path::PathBuf, String> {
    let dir = pictures_dir().join("截图");
    std::fs::create_dir_all(&dir).map_err(|err| format!("建目录 {} 失败：{err}", dir.display()))?;
    let (year, month, day, hour, minute, second) = now;
    let name =
        format!("Screenshot from {year:04}-{month:02}-{day:02} {hour:02}-{minute:02}-{second:02}.png");
    let path = dir.join(name);
    write_png(frame, &path)?;
    Ok(path)
}

fn write_png(frame: &Frame, path: &std::path::Path) -> Result<(), String> {
    let bytes = gtk::glib::Bytes::from(&frame.pixels);
    let texture = gtk::gdk::MemoryTexture::new(
        frame.width,
        frame.height,
        gtk::gdk::MemoryFormat::R8g8b8a8,
        &bytes,
        (frame.width * 4) as usize,
    );
    texture
        .save_to_png(path)
        .map_err(|err| format!("写 PNG 失败：{err}"))
}

/// 存到哪里：`MOJIA_SCREENSHOT_DIR`（测试用）→ `XDG_PICTURES_DIR` → `~/图片`
fn pictures_dir() -> std::path::PathBuf {
    if let Ok(dir) = std::env::var("MOJIA_SCREENSHOT_DIR") {
        return dir.into();
    }
    if let Some(dir) = gtk::glib::user_special_dir(gtk::glib::UserDirectory::Pictures) {
        return dir;
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    std::path::PathBuf::from(home).join("图片")
}

/// `x,y,w,h` → 矩形（无头测试用）
fn parse_region(spec: &str) -> Option<Region> {
    let parts: Vec<i32> = spec
        .split(',')
        .filter_map(|part| part.trim().parse().ok())
        .collect();
    match parts.as_slice() {
        [x, y, w, h] => Some((*x, *y, *w, *h)),
        _ => None,
    }
}

fn now_parts() -> (i32, i32, i32, i32, i32, i32) {
    let now = gtk::glib::DateTime::now_local()
        .or_else(|_| gtk::glib::DateTime::now_utc())
        .expect("拿不到当前时间");
    (
        now.year(),
        now.month(),
        now.day_of_month(),
        now.hour(),
        now.minute(),
        now.second(),
    )
}

// ---------------------------------------------------------------- 工作线程

#[derive(Default)]
struct WorkerState {
    size: Option<(u32, u32)>,
    ready: bool,
    failed: bool,
}

/// 启动截屏工作线程：发一个 `()` 就截一张整屏，结果从 `Receiver<Frame>` 出来。
fn spawn_worker() -> (mpsc::Sender<()>, mpsc::Receiver<Frame>) {
    let (requests, request_rx) = mpsc::channel::<()>();
    let (result_tx, results) = mpsc::channel::<Frame>();

    let spawned = thread::Builder::new()
        .name("mojia-screenshot".into())
        .spawn(move || {
            let connection = match Connection::connect_to_env() {
                Ok(connection) => connection,
                Err(err) => {
                    warn!(%err, "截图线程连不上合成器，截图不可用");
                    return;
                }
            };
            let (globals, mut queue) = match registry_queue_init::<WorkerState>(&connection) {
                Ok(pair) => pair,
                Err(err) => {
                    warn!(%err, "截图线程读全局失败");
                    return;
                }
            };
            let qh = queue.handle();
            let Ok(shm) = globals.bind::<wl_shm::WlShm, _, _>(&qh, 1..=1, ()) else {
                warn!("没有 wl_shm，截图不可用");
                return;
            };
            let Ok(manager) = globals.bind::<ZwlrScreencopyManagerV1, _, _>(&qh, 1..=3, ()) else {
                warn!("合成器没有 wlr-screencopy，截图不可用");
                return;
            };
            let Ok(output) = globals.bind::<wl_output::WlOutput, _, _>(&qh, 1..=4, ()) else {
                warn!("没有 wl_output，截图不可用");
                return;
            };
            debug!("截图线程就绪");

            while request_rx.recv().is_ok() {
                let mut state = WorkerState::default();

                // `overlay_cursor = 0`：光标不烤进图里（GNOME 也不烤）
                let frame = manager.capture_output(0, &output, &qh, ());
                let _ = connection.flush();
                let mut waited = 0u32;
                while state.size.is_none() && !state.failed && waited < 200 {
                    if queue.blocking_dispatch(&mut state).is_err() {
                        break;
                    }
                    waited += 1;
                }
                let Some((width, height)) = state.size else {
                    warn!("没等到 screencopy 的 buffer 事件");
                    frame.destroy();
                    continue;
                };

                let (buffer, mmap) = create_buffer(&shm, &qh, width, height);
                frame.copy(&buffer);
                let _ = connection.flush();
                let mut waited = 0u32;
                while !state.ready && !state.failed && waited < 200 {
                    if queue.blocking_dispatch(&mut state).is_err() {
                        break;
                    }
                    waited += 1;
                }

                if state.ready {
                    let image = Frame {
                        width: width as i32,
                        height: height as i32,
                        pixels: bgra_to_rgba(&mmap, width, height),
                    };
                    if result_tx.send(image).is_err() {
                        break;
                    }
                } else {
                    warn!(failed = state.failed, "截图抓取失败");
                }

                frame.destroy();
                buffer.destroy();
                let _ = connection.flush();
            }
        });

    if spawned.is_err() {
        warn!("启动截图线程失败");
    }
    (requests, results)
}

fn create_buffer(
    shm: &wl_shm::WlShm,
    qh: &QueueHandle<WorkerState>,
    width: u32,
    height: u32,
) -> (wl_buffer::WlBuffer, MmapMut) {
    let stride = width * 4;
    let size = (stride * height) as usize;
    let file = memfd(size);
    let pool = shm.create_pool(file.as_fd(), size as i32, qh, ());
    let buffer = pool.create_buffer(
        0,
        width as i32,
        height as i32,
        stride as i32,
        wl_shm::Format::Argb8888,
        qh,
        (),
    );
    // pool 只是创建 buffer 用的；buffer 自己持有底层 fd
    pool.destroy();
    // SAFETY: 这块 fd 是我们自己按 `size` 建的、只在这里映射
    let mmap = unsafe { MmapMut::map_mut(&file) }.expect("映射 shm 失败");
    (buffer, mmap)
}

/// 匿名共享内存文件（`memfd_create`）
fn memfd(size: usize) -> std::fs::File {
    use std::os::fd::{FromRawFd, OwnedFd};
    let name = std::ffi::CString::new("mojia-screenshot").expect("CString");
    // SAFETY: memfd_create 返回新 fd，失败返回 -1
    let fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
    assert!(fd >= 0, "memfd_create 失败");
    // SAFETY: fd 非负，所有权移交给 OwnedFd
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
    let file = std::fs::File::from(owned);
    file.set_len(size as u64).expect("设置 shm 大小失败");
    file
}

/// BGRA（wl_shm 的 Argb8888）→ RGBA
fn bgra_to_rgba(mmap: &MmapMut, width: u32, height: u32) -> Vec<u8> {
    let stride = (width * 4) as usize;
    let mut out = Vec::with_capacity(stride * height as usize);
    for y in 0..height as usize {
        let row = y * stride;
        for x in 0..width as usize {
            let i = row + x * 4;
            out.push(mmap[i + 2]);
            out.push(mmap[i + 1]);
            out.push(mmap[i]);
            out.push(0xff);
        }
    }
    out
}

// ---------------------------------------------------------------- Dispatch

impl Dispatch<wl_shm::WlShm, ()> for WorkerState {
    fn event(
        _state: &mut Self,
        _shm: &wl_shm::WlShm,
        _event: wl_shm::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm_pool::WlShmPool, ()> for WorkerState {
    fn event(
        _state: &mut Self,
        _pool: &wl_shm_pool::WlShmPool,
        _event: wl_shm_pool::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_buffer::WlBuffer, ()> for WorkerState {
    fn event(
        _state: &mut Self,
        _buffer: &wl_buffer::WlBuffer,
        _event: wl_buffer::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_output::WlOutput, ()> for WorkerState {
    fn event(
        _state: &mut Self,
        _output: &wl_output::WlOutput,
        _event: wl_output::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrScreencopyManagerV1, ()> for WorkerState {
    fn event(
        _state: &mut Self,
        _manager: &ZwlrScreencopyManagerV1,
        _event: <ZwlrScreencopyManagerV1 as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, ()> for WorkerState {
    fn event(
        state: &mut Self,
        _frame: &ZwlrScreencopyFrameV1,
        event: zwlr_screencopy_frame_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_screencopy_frame_v1::Event::Buffer { width, height, .. } => {
                state.size = Some((width, height));
            }
            zwlr_screencopy_frame_v1::Event::Ready { .. } => state.ready = true,
            zwlr_screencopy_frame_v1::Event::Failed => state.failed = true,
            _ => {}
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for WorkerState {
    fn event(
        _state: &mut Self,
        _registry: &wl_registry::WlRegistry,
        _event: wl_registry::Event,
        _data: &GlobalListContents,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

// ---------------------------------------------------------------- GTK 覆盖层

pub struct ScreenshotOverlay {
    window: gtk::Window,
    area: gtk::DrawingArea,
    /// 整屏图（选区就画在它上面）
    frame: Rc<std::cell::RefCell<Option<Frame>>>,
    /// 选区：(x, y, w, h)，图像像素坐标
    selection: Rc<std::cell::RefCell<Option<Region>>>,
    drag_start: Rc<std::cell::RefCell<Option<(f64, f64)>>>,
    requests: mpsc::Sender<()>,
    results: std::cell::RefCell<mpsc::Receiver<Frame>>,
}

impl ScreenshotOverlay {
    pub fn new(app: &gtk::Application) -> Rc<Self> {
        let window = crate::surface::role_window(
            app,
            crate::surface::Role::Screenshot,
            "mojia-screenshot",
        );

        let area = gtk::DrawingArea::new();
        area.set_hexpand(true);
        area.set_vexpand(true);
        window.set_child(Some(&area));

        let frame: Rc<std::cell::RefCell<Option<Frame>>> = Rc::new(std::cell::RefCell::new(None));
        let selection: Rc<std::cell::RefCell<Option<Region>>> =
            Rc::new(std::cell::RefCell::new(None));
        let drag_start: Rc<std::cell::RefCell<Option<(f64, f64)>>> =
            Rc::new(std::cell::RefCell::new(None));

        let (requests, results) = spawn_worker();

        let overlay = Rc::new(Self {
            window: window.clone(),
            area: area.clone(),
            frame: frame.clone(),
            selection: selection.clone(),
            drag_start: drag_start.clone(),
            requests,
            results: std::cell::RefCell::new(results),
        });

        // ---- 画：整屏图（压暗）+ 选区（亮）----
        {
            let frame = frame.clone();
            let selection = selection.clone();
            area.set_draw_func(move |_area, cr, width, height| {
                let guard = frame.borrow();
                let Some(image) = guard.as_ref() else { return };
                let (scale_x, scale_y) = (
                    f64::from(width) / f64::from(image.width),
                    f64::from(height) / f64::from(image.height),
                );
                // 原图
                cr.save().ok();
                cr.scale(scale_x, scale_y);
                cr.set_source(gtk::cairo::SurfacePattern::create(cairo_pattern_of(image))).ok();
                cr.paint().ok();
                cr.restore().ok();
                // 压暗
                cr.set_source_rgba(0.0, 0.0, 0.0, 0.4);
                cr.paint().ok();

                let Some((x, y, w, h)) = *selection.borrow() else { return };
                if w <= 0 || h <= 0 {
                    return;
                }
                let (rx, ry) = (f64::from(x) * scale_x, f64::from(y) * scale_y);
                let (rw, rh) = (f64::from(w) * scale_x, f64::from(h) * scale_y);
                // 选中的区域再亮回来
                cr.save().ok();
                cr.rectangle(rx, ry, rw, rh);
                cr.clip();
                cr.scale(scale_x, scale_y);
                cr.set_source(gtk::cairo::SurfacePattern::create(cairo_pattern_of(image))).ok();
                cr.paint().ok();
                cr.restore().ok();
                // 边框
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.9);
                cr.set_line_width(1.5);
                cr.rectangle(rx + 0.5, ry + 0.5, rw - 1.0, rh - 1.0);
                cr.stroke().ok();
            });
        }

        // ---- 拖选 ----
        let drag = gtk::GestureDrag::new();
        {
            let overlay = overlay.clone();
            drag.connect_drag_begin(move |_, x, y| {
                let (sx, sy) = overlay.to_image(x, y);
                *overlay.drag_start.borrow_mut() = Some((sx, sy));
                *overlay.selection.borrow_mut() = Some((sx as i32, sy as i32, 0, 0));
                overlay.area.queue_draw();
            });
        }
        {
            let overlay = overlay.clone();
            drag.connect_drag_update(move |_, dx, dy| {
                let Some((sx, sy)) = *overlay.drag_start.borrow() else { return };
                let (ex, ey) = overlay.to_image(sx + dx, sy + dy);
                let (x0, y0) = ((sx.min(ex)) as i32, (sy.min(ey)) as i32);
                let (x1, y1) = ((sx.max(ex)) as i32, (sy.max(ey)) as i32);
                *overlay.selection.borrow_mut() = Some((x0, y0, x1 - x0, y1 - y0));
                overlay.area.queue_draw();
            });
        }
        {
            let overlay = overlay.clone();
            drag.connect_drag_end(move |_, _, _| {
                let rect = *overlay.selection.borrow();
                match rect {
                    // 拖出一个像样的矩形就完成；只点一下（<4px）当作取消
                    Some(region) if region.2 >= 4 && region.3 >= 4 => overlay.finish(Some(region)),
                    _ => overlay.cancel(),
                }
            });
        }
        area.add_controller(drag);

        // ---- Esc 取消 / 回车整屏 ----
        let keys = gtk::EventControllerKey::new();
        {
            let overlay = overlay.clone();
            keys.connect_key_pressed(move |_, key, _, _| match key {
                gtk::gdk::Key::Escape => {
                    overlay.cancel();
                    gtk::glib::Propagation::Stop
                }
                gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter => {
                    overlay.finish(None);
                    gtk::glib::Propagation::Stop
                }
                _ => gtk::glib::Propagation::Proceed,
            });
        }
        window.add_controller(keys);

        overlay
    }

    /// 用户按了 `<Print>`：先截屏，再显示覆盖层。
    pub fn begin(self: &Rc<Self>) {
        if self.window.is_visible() {
            return;
        }
        *self.selection.borrow_mut() = None;
        *self.drag_start.borrow_mut() = None;
        if self.requests.send(()).is_err() {
            warn!("截图线程已经退出");
            return;
        }

        let overlay = self.clone();
        let mut ticks = 0u32;
        gtk::glib::timeout_add_local(Duration::from_millis(50), move || {
            // 工作线程要等 `buffer` + `ready` 两个往返（各几十毫秒）
            match overlay.results.borrow().try_recv() {
                Ok(frame) => {
                    info!(width = frame.width, height = frame.height, "截图：整屏已抓到");
                    *overlay.frame.borrow_mut() = Some(frame);
                    overlay.area.queue_draw();
                    // 无头测试用：`MOJIA_SCREENSHOT_AUTO=full` 或 `=x,y,w,h`
                    // 直接把结果落盘，不弹覆盖层（自动化里没人能拖鼠标）
                    if let Ok(auto) = std::env::var("MOJIA_SCREENSHOT_AUTO") {
                        let rect = match auto.as_str() {
                            "full" | "" => None,
                            spec => parse_region(spec),
                        };
                        overlay.finish(rect);
                        return gtk::glib::ControlFlow::Break;
                    }
                    overlay.window.present();
                    return gtk::glib::ControlFlow::Break;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    warn!("截图线程已退出");
                    return gtk::glib::ControlFlow::Break;
                }
            }
            ticks += 1;
            if ticks > 40 {
                warn!("截图：2 秒内没拿到整屏，放弃");
                return gtk::glib::ControlFlow::Break;
            }
            gtk::glib::ControlFlow::Continue
        });
    }

    fn cancel(&self) {
        info!("截图：已取消");
        self.hide();
    }

    /// 结束：`rect` 为 `None` 表示整屏
    fn finish(&self, rect: Option<Region>) {
        let Some(image) = self.frame.borrow_mut().take() else { return };
        let rect = rect.unwrap_or((0, 0, image.width, image.height));
        if rect.2 < 1 || rect.3 < 1 {
            self.cancel();
            return;
        }
        let cropped = crop(&image.pixels, image.width, image.height, rect);
        match save_png(&cropped, now_parts()) {
            Ok(path) => {
                info!(path = %path.display(), "截图已保存");
                self.copy_to_clipboard(&cropped);
                crate::notify_simple("截图已保存", &path.display().to_string());
            }
            Err(err) => warn!(%err, "截图保存失败"),
        }
        self.hide();
    }

    /// 收掉覆盖层（不打日志：完成和取消都会走这里）
    fn hide(&self) {
        *self.selection.borrow_mut() = None;
        *self.drag_start.borrow_mut() = None;
        *self.frame.borrow_mut() = None;
        self.window.set_visible(false);
    }

    fn copy_to_clipboard(&self, image: &Frame) {
        let texture = texture_of(image);
        self.window.clipboard().set_texture(&texture);
    }

    /// 控件坐标（逻辑）→ 图像像素坐标
    ///
    /// 输出缩放不是 1 时两者不一样：图是**物理像素**，GTK 给的是逻辑坐标。
    fn to_image(&self, x: f64, y: f64) -> (f64, f64) {
        let width = f64::from(self.area.width()).max(1.0);
        let height = f64::from(self.area.height()).max(1.0);
        let guard = self.frame.borrow();
        let Some(image) = guard.as_ref() else { return (x, y) };
        (
            x * f64::from(image.width) / width,
            y * f64::from(image.height) / height,
        )
    }
}

/// RGBA 像素 → cairo 的 ImageSurface 图案（绘制用）
///
/// 不用 `gdk::Texture`：cairo 的 `Context` 没有"设纹理"的方法，
/// 那是 GTK3 的 `gdk_cairo_set_source_pixbuf` 时代留下的印象。
fn cairo_pattern_of(image: &Frame) -> gtk::cairo::ImageSurface {
    let stride = image.width * 4;
    let mut surface = gtk::cairo::ImageSurface::create(
        gtk::cairo::Format::ARgb32,
        image.width,
        image.height,
    )
    .expect("创建 cairo surface 失败");
    if let Ok(mut data) = surface.data() {
        // cairo 的 ARgb32 在**小端**上是 BGRA 字节序
        for row in 0..image.height as usize {
            let src = row * stride as usize;
            let dst = row * stride as usize;
            for x in 0..image.width as usize {
                let i = src + x * 4;
                data[dst + x * 4] = image.pixels[i + 2];
                data[dst + x * 4 + 1] = image.pixels[i + 1];
                data[dst + x * 4 + 2] = image.pixels[i];
                data[dst + x * 4 + 3] = 0xff;
            }
        }
    }
    surface.mark_dirty();
    surface
}

fn texture_of(image: &Frame) -> gtk::gdk::MemoryTexture {
    let bytes = gtk::glib::Bytes::from(&image.pixels);
    gtk::gdk::MemoryTexture::new(
        image.width,
        image.height,
        gtk::gdk::MemoryFormat::R8g8b8a8,
        &bytes,
        (image.width * 4) as usize,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 4x3 的图：每个像素的红通道 = 序号，方便检查裁剪位置
    fn sample() -> Frame {
        let mut pixels = Vec::new();
        for index in 0..12u8 {
            pixels.extend_from_slice(&[index, 0, 0, 0xff]);
        }
        Frame {
            width: 4,
            height: 3,
            pixels,
        }
    }

    #[test]
    fn crop_keeps_requested_rect() {
        let frame = sample();
        // 第 1 行、第 1..3 列 → 序号 5, 6
        let out = crop(&frame.pixels, 4, 3, (1, 1, 2, 1));
        assert_eq!((out.width, out.height), (2, 1));
        assert_eq!(out.pixels[0], 5);
        assert_eq!(out.pixels[4], 6);
    }

    #[test]
    fn crop_clamps_to_image_bounds() {
        let frame = sample();
        // 拖出右下角：应该被夹在 4x3 内
        let out = crop(&frame.pixels, 4, 3, (2, 2, 100, 100));
        assert_eq!((out.width, out.height), (2, 1));
        assert_eq!(out.pixels[0], 10);
    }

    #[test]
    fn crop_zero_size_for_click_without_drag() {
        let frame = sample();
        let out = crop(&frame.pixels, 4, 3, (1, 1, 0, 0));
        assert_eq!((out.width, out.height), (0, 0));
        assert!(out.pixels.is_empty());
    }
}
