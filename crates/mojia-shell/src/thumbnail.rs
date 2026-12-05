//! 窗口缩略图：走**标准协议** `ext-image-copy-capture`（toplevel source）。
//!
//! ## 为什么不是 `wlr-screencopy`
//!
//! screencopy 的语义是"截屏幕上的一块区域"，用它做窗口缩略图有两个绕不过去的
//! 毛病：被别的窗口挡住就截到遮挡物；Dock 的预览浮层自己画在窗口上方，于是
//! **截图里套着上一张截图**（docs/15 §8 有记录）。
//!
//! `ext-image-copy-capture` 的 source 可以是 toplevel：客户端说"我要这个窗口"，
//! 合成器渲染该窗口自己的元素树。遮挡问题从协议层面消失。
//!
//! 指认窗口用的是 `ext-foreign-toplevel-list-v1` 的 **identifier**（快照里
//! `WindowInfo::foreign_identifier` 带过来的那个字符串）。
//!
//! ## 线程模型
//!
//! 这条链路是阻塞的（等 constraints、等 ready），必须放工作线程：
//! GTK 主线程发请求 → 工作线程收发 → 结果经 `async_channel` 回主线程。
//! 工作线程自己连一条 Wayland 连接（和 GTK 的那条互不干扰）。
//!
//! ## 缩放
//!
//! 协议给的 buffer 尺寸是**窗口原始尺寸**，所以我们按上限在本地等比缩小
//! （`downscale` 是纯函数，有单测）。

use std::{
    os::fd::{AsFd, FromRawFd},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use async_channel::Sender;
use memmap2::MmapMut;
use tracing::{debug, warn};
use wayland_client::{
    globals::{registry_queue_init, GlobalList, GlobalListContents},
    protocol::{wl_buffer, wl_registry, wl_shm},
    Connection, Dispatch, QueueHandle,
};
use wayland_protocols::ext::{
    foreign_toplevel_list::v1::client::{
        ext_foreign_toplevel_handle_v1::{Event as HandleEvent, ExtForeignToplevelHandleV1},
        ext_foreign_toplevel_list_v1::{Event as ListEvent, ExtForeignToplevelListV1},
    },
    image_capture_source::v1::client::{
        ext_foreign_toplevel_image_capture_source_manager_v1::ExtForeignToplevelImageCaptureSourceManagerV1,
        ext_image_capture_source_v1::ExtImageCaptureSourceV1,
    },
    image_copy_capture::v1::client::{
        ext_image_copy_capture_frame_v1::{Event as FrameEvent, ExtImageCopyCaptureFrameV1},
        ext_image_copy_capture_manager_v1::{
            ExtImageCopyCaptureManagerV1, Options as CaptureOptions,
        },
        ext_image_copy_capture_session_v1::{Event as SessionEvent, ExtImageCopyCaptureSessionV1},
    },
};

/// 一次缩略图请求
pub struct CaptureRequest {
    /// 窗口的 `ext-foreign-toplevel-list` 标识符
    pub identifier: String,
    /// 期望的最大尺寸（等比缩到不超过它）
    pub max_width: i32,
    pub max_height: i32,
    /// 结果回到哪里（GTK 主线程消费）
    pub reply: Sender<CapturedImage>,
}

/// 抓到的图（RGBA8，非预乘）
pub struct CapturedImage {
    pub width: i32,
    pub height: i32,
    pub pixels: Vec<u8>,
}

struct Toplevel {
    identifier: String,
    handle: Option<ExtForeignToplevelHandleV1>,
}

#[derive(Default)]
struct State {
    toplevels: Vec<Toplevel>,
    size: Option<(u32, u32)>,
    constraints_done: bool,
    ready: bool,
    failed: Option<u32>,
}

impl State {
    fn handle_for(&self, identifier: &str) -> Option<ExtForeignToplevelHandleV1> {
        self.toplevels
            .iter()
            .find(|toplevel| toplevel.identifier == identifier)
            .and_then(|toplevel| toplevel.handle.clone())
    }
}

/// 启动缩略图工作线程
pub fn spawn_worker(_display: String) -> mpsc::Sender<CaptureRequest> {
    let (sender, receiver) = mpsc::channel::<CaptureRequest>();

    thread::Builder::new()
        .name("mojia-thumbnail".into())
        .spawn(move || {
            let connection = match Connection::connect_to_env() {
                Ok(connection) => connection,
                Err(err) => {
                    warn!(%err, "缩略图线程连不上合成器，功能不可用");
                    return;
                }
            };
            let (globals, mut queue) = match registry_queue_init::<State>(&connection) {
                Ok(pair) => pair,
                Err(err) => {
                    warn!(%err, "缩略图线程读全局失败");
                    return;
                }
            };
            let qh = queue.handle();

            let capture = match globals.bind::<ExtImageCopyCaptureManagerV1, _, _>(&qh, 1..=1, ()) {
                Ok(manager) => manager,
                Err(err) => {
                    warn!(%err, "合成器没有 ext-image-copy-capture，缩略图不可用");
                    return;
                }
            };
            // 绑定 foreign-toplevel-list：它的 Handle 事件会填充 identifier
            if let Err(err) = globals.bind::<ExtForeignToplevelListV1, _, _>(&qh, 1..=1, ()) {
                warn!(%err, "合成器没有 ext-foreign-toplevel-list，缩略图不可用");
                return;
            }
            let source_manager = match globals
                .bind::<ExtForeignToplevelImageCaptureSourceManagerV1, _, _>(&qh, 1..=1, ())
            {
                Ok(manager) => manager,
                Err(err) => {
                    warn!(%err, "合成器不支持 toplevel source，缩略图不可用");
                    return;
                }
            };
            let shm = match globals.bind::<wl_shm::WlShm, _, _>(&qh, 1..=1, ()) {
                Ok(shm) => shm,
                Err(err) => {
                    warn!(%err, "没有 wl_shm，缩略图不可用");
                    return;
                }
            };

            let mut state = State::default();
            // 先收一轮：`roundtrip` 会阻塞等合成器回 sync，这里只需要把已经排队的
            // foreign-toplevel 事件吃掉（窗口可能已经存在了）
            if let Err(err) = queue.roundtrip(&mut state) {
                warn!(%err, "缩略图线程第一次 roundtrip 失败");
            }
            debug!(toplevels = state.toplevels.len(), "缩略图线程就绪");

            while let Ok(request) = receiver.recv() {
                // 先把积压事件处理掉：identifier 可能刚由 Handle 事件填上
                let _ = queue.dispatch_pending(&mut state);
                let mut handle = state.handle_for(&request.identifier);
                if handle.is_none() {
                    // 窗口可能刚映射：再收一轮事件（foreign-toplevel 的
                    // identifier 事件是异步来的）
                    let _ = queue.roundtrip(&mut state);
                    handle = state.handle_for(&request.identifier);
                }
                let Some(handle) = handle else {
                    debug!(
                        identifier = %request.identifier,
                        toplevels = state.toplevels.len(),
                        "找不到这个窗口的 foreign-toplevel 句柄"
                    );
                    continue;
                };

                let source = source_manager.create_source(&handle, &qh, ());
                let session = capture.create_session(&source, CaptureOptions::empty(), &qh, ());
                state.size = None;
                state.constraints_done = false;

                let deadline = Instant::now() + Duration::from_secs(2);
                while !state.constraints_done && Instant::now() < deadline {
                    if queue.blocking_dispatch(&mut state).is_err() {
                        break;
                    }
                }
                let Some((width, height)) = state.size else {
                    debug!(identifier = %request.identifier, "没等到 capture constraints");
                    session.destroy();
                    source.destroy();
                    let _ = connection.flush();
                    continue;
                };

                let (buffer, mmap) = create_buffer(&shm, &qh, width, height);
                let frame = session.create_frame(&qh, ());
                frame.attach_buffer(&buffer);
                frame.damage_buffer(0, 0, width as i32, height as i32);
                frame.capture();

                state.ready = false;
                state.failed = None;
                if connection.flush().is_err() {
                    warn!("缩略图 flush 失败");
                    continue;
                }
                let deadline = Instant::now() + Duration::from_secs(2);
                while !state.ready && state.failed.is_none() && Instant::now() < deadline {
                    if queue.blocking_dispatch(&mut state).is_err() {
                        break;
                    }
                }

                if state.ready {
                    let pixels = bgra_to_rgba(&mmap, width, height);
                    let (pixels, width, height) = downscale(
                        pixels,
                        width as i32,
                        height as i32,
                        request.max_width,
                        request.max_height,
                    );
                    let image = CapturedImage {
                        width,
                        height,
                        pixels,
                    };
                    let _ = request.reply.send_blocking(image);
                } else {
                    debug!(
                        identifier = %request.identifier,
                        failed = ?state.failed,
                        "缩略图抓取失败"
                    );
                }

                frame.destroy();
                session.destroy();
                source.destroy();
                buffer.destroy();
                let _ = connection.flush();
                // 服务下一批事件（foreign-toplevel 的增删）
                let _ = queue.dispatch_pending(&mut state);
            }
        })
        .ok();

    sender
}

/// BGRA（wl_shm 的 Argb8888）→ RGBA
fn bgra_to_rgba(mmap: &MmapMut, width: u32, height: u32) -> Vec<u8> {
    let stride = (width * 4) as usize;
    let mut out = Vec::with_capacity(stride * height as usize);
    for y in 0..height as usize {
        let row = y * stride;
        for x in 0..width as usize {
            let px = row + x * 4;
            out.push(mmap[px + 2]);
            out.push(mmap[px + 1]);
            out.push(mmap[px]);
            out.push(0xff);
        }
    }
    out
}

/// 等比缩到不超过 `(max_w, max_h)`（只缩不放）。返回 (pixels, w, h)。
///
/// 用盒式平均（每个目标像素取对应源矩形均值）：比最近邻缩文字更干净，
/// 又不需要 resampling 依赖。
fn downscale(
    pixels: Vec<u8>,
    width: i32,
    height: i32,
    max_w: i32,
    max_h: i32,
) -> (Vec<u8>, i32, i32) {
    if width <= 0 || height <= 0 {
        return (pixels, width.max(1), height.max(1));
    }
    let max_w = max_w.max(1);
    let max_h = max_h.max(1);
    if width <= max_w && height <= max_h {
        return (pixels, width, height);
    }
    let factor = (f64::from(max_w) / f64::from(width))
        .min(f64::from(max_h) / f64::from(height))
        .min(1.0);
    let out_w = ((f64::from(width) * factor).round() as i32).max(1);
    let out_h = ((f64::from(height) * factor).round() as i32).max(1);

    let mut out = vec![0u8; (out_w * out_h * 4) as usize];
    for oy in 0..out_h {
        let y0 = (f64::from(oy) / factor) as i32;
        let y1 = ((f64::from(oy + 1) / factor) as i32).clamp(y0 + 1, height);
        for ox in 0..out_w {
            let x0 = (f64::from(ox) / factor) as i32;
            let x1 = ((f64::from(ox + 1) / factor) as i32).clamp(x0 + 1, width);
            let (mut r, mut g, mut b, mut a, mut n) = (0u32, 0u32, 0u32, 0u32, 0u32);
            for y in y0..y1 {
                for x in x0..x1 {
                    let px = ((y * width + x) * 4) as usize;
                    r += u32::from(pixels[px]);
                    g += u32::from(pixels[px + 1]);
                    b += u32::from(pixels[px + 2]);
                    a += u32::from(pixels[px + 3]);
                    n += 1;
                }
            }
            let n = n.max(1);
            let dst = ((oy * out_w + ox) * 4) as usize;
            out[dst] = (r / n) as u8;
            out[dst + 1] = (g / n) as u8;
            out[dst + 2] = (b / n) as u8;
            out[dst + 3] = (a / n) as u8;
        }
    }
    (out, out_w, out_h)
}

fn create_buffer(
    shm: &wl_shm::WlShm,
    qh: &QueueHandle<State>,
    width: u32,
    height: u32,
) -> (wl_buffer::WlBuffer, MmapMut) {
    let stride = width * 4;
    let size = (stride * height) as usize;
    let fd =
        unsafe { libc::memfd_create(c"mojia-thumb".as_ptr() as *const _, libc::MFD_CLOEXEC) };
    assert!(fd >= 0, "memfd_create 失败");
    let file = unsafe { std::fs::File::from_raw_fd(fd) };
    file.set_len(size as u64).expect("设置大小失败");
    let mmap = unsafe { MmapMut::map_mut(&file).expect("mmap 失败") };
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
    pool.destroy();
    (buffer, mmap)
}

// ---------------------------------------------------------------- Dispatch

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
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

impl Dispatch<ExtForeignToplevelListV1, ()> for State {
    // `toplevel` 是 new_id 事件：不声明这个关联，收到事件时会 panic
    wayland_client::event_created_child!(State, ExtForeignToplevelListV1, [
        0 => (ExtForeignToplevelHandleV1, ()),
    ]);

    fn event(
        state: &mut Self,
        _proxy: &ExtForeignToplevelListV1,
        event: ListEvent,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let ListEvent::Toplevel { toplevel } = event {
            state.toplevels.push(Toplevel {
                identifier: String::new(),
                handle: Some(toplevel),
            });
        }
    }
}

impl Dispatch<ExtForeignToplevelHandleV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &ExtForeignToplevelHandleV1,
        event: HandleEvent,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let Some(entry) = state
            .toplevels
            .iter_mut()
            .find(|entry| entry.handle.as_ref().is_some_and(|handle| handle == proxy))
        else {
            return;
        };
        match event {
            HandleEvent::Identifier { identifier } => entry.identifier = identifier,
            HandleEvent::Closed => entry.handle = None,
            _ => {}
        }
    }
}

impl Dispatch<ExtForeignToplevelImageCaptureSourceManagerV1, ()> for State {
    fn event(
        _state: &mut Self,
        _proxy: &ExtForeignToplevelImageCaptureSourceManagerV1,
        _event: wayland_protocols::ext::image_capture_source::v1::client::ext_foreign_toplevel_image_capture_source_manager_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtImageCaptureSourceV1, ()> for State {
    fn event(
        _state: &mut Self,
        _proxy: &ExtImageCaptureSourceV1,
        _event: wayland_protocols::ext::image_capture_source::v1::client::ext_image_capture_source_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtImageCopyCaptureManagerV1, ()> for State {
    fn event(
        _state: &mut Self,
        _proxy: &ExtImageCopyCaptureManagerV1,
        _event: wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_manager_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtImageCopyCaptureSessionV1, ()> for State {
    fn event(
        state: &mut Self,
        _proxy: &ExtImageCopyCaptureSessionV1,
        event: SessionEvent,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            SessionEvent::BufferSize { width, height } => state.size = Some((width, height)),
            SessionEvent::Done => state.constraints_done = true,
            SessionEvent::Stopped => state.constraints_done = true,
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureFrameV1, ()> for State {
    fn event(
        state: &mut Self,
        _proxy: &ExtImageCopyCaptureFrameV1,
        event: FrameEvent,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            FrameEvent::Ready => state.ready = true,
            FrameEvent::Failed { reason } => {
                state.failed = Some(reason.into_result().map(|r| r as u32).unwrap_or(0))
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_shm::WlShm, ()> for State {
    fn event(
        _state: &mut Self,
        _proxy: &wl_shm::WlShm,
        _event: wl_shm::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_buffer::WlBuffer, ()> for State {
    fn event(
        _state: &mut Self,
        _proxy: &wl_buffer::WlBuffer,
        _event: wl_buffer::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wayland_client::protocol::wl_shm_pool::WlShmPool, ()> for State {
    fn event(
        _state: &mut Self,
        _proxy: &wayland_client::protocol::wl_shm_pool::WlShmPool,
        _event: wayland_client::protocol::wl_shm_pool::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

const _: fn(&GlobalList) = |_| {};

#[cfg(test)]
mod tests {
    use super::downscale;

    fn solid(width: i32, height: i32, rgba: [u8; 4]) -> Vec<u8> {
        rgba.iter()
            .cloned()
            .cycle()
            .take((width * height * 4) as usize)
            .collect()
    }

    #[test]
    fn small_image_is_not_upscaled() {
        let pixels = solid(100, 50, [1, 2, 3, 255]);
        let (out, w, h) = downscale(pixels.clone(), 100, 50, 360, 220);
        assert_eq!((w, h), (100, 50));
        assert_eq!(out, pixels);
    }

    #[test]
    fn keeps_aspect_ratio_and_fits() {
        // 360x504 缩到 360x220 以内：受高度限制
        let pixels = solid(360, 504, [10, 20, 30, 255]);
        let (out, w, h) = downscale(pixels, 360, 504, 360, 220);
        assert_eq!(h, 220);
        assert_eq!(w, 157, "360 * 220/504 = 157");
        assert_eq!(out.len(), (w * h * 4) as usize);
    }

    #[test]
    fn averages_colors() {
        // 2x1 图，左黑右白 → 缩到 1x1 应该是灰
        let mut pixels = Vec::new();
        pixels.extend_from_slice(&[0, 0, 0, 255]);
        pixels.extend_from_slice(&[255, 255, 255, 255]);
        let (out, w, h) = downscale(pixels, 2, 1, 1, 1);
        assert_eq!((w, h), (1, 1));
        assert_eq!(out[0], 127);
        assert_eq!(out[3], 255);
    }
}
