//! 窗口缩略图：Shell 作为 Wayland 客户端去调 `wlr-screencopy` 抓一块区域。
//!
//! ## 为什么另开一条 Wayland 连接
//!
//! Shell 的界面走 GTK/GDK，但 GDK 不暴露任意 wlr 协议。与其去 GDK 内部
//! 掏 `wl_display` 再劫持它的事件队列，不如**自己连一条新连接**：协议是纯客户端侧的，
//! 多一条连接对合成器没有任何额外负担，也完全不干扰 GTK。
//!
//! ## 线程模型
//!
//! 截图会 `roundtrip`（等 `ready` 事件），是阻塞的，必须放在工作线程里：
//! GTK 主线程发请求 → 工作线程抓图 → 结果经 `async_channel` 回主线程。
//!
//! ## 限制
//!
//! 抓的是**屏幕上对应区域**，所以窗口被别的窗口挡住时会带上遮挡内容。
//! 真正"纯窗口纹理"要等 `ext-image-copy-capture` 的 per-window source
//! （docs/15 §6.5）。

use std::{
    os::fd::{AsFd, FromRawFd},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use async_channel::Sender;
use tracing::{debug, warn};
use wayland_client::{
    globals::registry_queue_init,
    protocol::{wl_buffer, wl_output, wl_registry, wl_shm, wl_shm_pool},
    Connection, Dispatch, QueueHandle,
};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1},
    zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
};

/// 一次截图请求
pub struct CaptureRequest {
    /// 输出逻辑坐标 + 尺寸
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    /// 结果回到哪里（GTK 主线程消费）
    pub reply: Sender<CapturedImage>,
}

/// 抓到的图（RGBA8，非预乘）
pub struct CapturedImage {
    pub width: i32,
    pub height: i32,
    pub pixels: Vec<u8>,
}

/// 启动截图工作线程
pub fn spawn_worker(display: String) -> mpsc::Sender<CaptureRequest> {
    let (sender, receiver) = mpsc::channel::<CaptureRequest>();

    thread::Builder::new()
        .name("mojia-thumbnail".into())
        .spawn(move || {
            // 每条请求都自己连一次太浪费；连接建立失败就退出（合成器不在了）
            let mut worker = match CaptureWorker::connect(&display) {
                Ok(worker) => worker,
                Err(err) => {
                    warn!(%err, "缩略图线程连不上合成器，功能不可用");
                    return;
                }
            };
            // 后端不支持截图（DRM 后端就是这样）时，抓一次就会失败。
            // 以前每次悬停 Dock 图标都重新尝试：分配 shm、发请求、等 failed、
            // 打两条 warn —— 在 DRM 上纯属浪费，还会拖慢 Shell 主线程。
            // 现在失败一次就停用，后面所有请求立即返回（只记一行日志）。
            let mut available = true;
            while let Ok(request) = receiver.recv() {
                if !available {
                    continue;
                }
                match worker.capture(&request) {
                    Ok(image) => {
                        if request.reply.send_blocking(image).is_err() {
                            break;
                        }
                    }
                    Err(err) => {
                        warn!(%err, "抓缩略图失败，本次会话停用缩略图（后端可能不支持截图）");
                        available = false;
                    }
                }
            }
        })
        .ok();

    sender
}

struct CaptureWorker {
    connection: Connection,
    queue: wayland_client::EventQueue<State>,
    shm: wl_shm::WlShm,
    manager: ZwlrScreencopyManagerV1,
    output: wl_output::WlOutput,
    state: State,
}

impl CaptureWorker {
    fn connect(_display: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let connection = Connection::connect_to_env()?;
        let (globals, queue) = registry_queue_init::<State>(&connection)?;
        let qh = queue.handle();

        let state = State::default();
        let mut output = None;
        let mut manager = None;

        globals.contents().with_list(|list| {
            for global in list {
                match global.interface.as_str() {
                    "wl_output" if output.is_none() => {
                        output = Some(globals.registry().bind::<wl_output::WlOutput, _, _>(
                            global.name,
                            global.version.min(4),
                            &qh,
                            (),
                        ));
                    }
                    "zwlr_screencopy_manager_v1" => {
                        manager = Some(
                            globals
                                .registry()
                                .bind::<ZwlrScreencopyManagerV1, _, _>(
                                    global.name,
                                    global.version.min(3),
                                    &qh,
                                    (),
                                ),
                        );
                    }
                    _ => {}
                }
            }
        });

        let shm = globals.bind::<wl_shm::WlShm, _, _>(&qh, 1..=1, ())?;
        let manager = manager.ok_or("合成器没有 wlr-screencopy")?;
        let output = output.ok_or("没有 wl_output")?;

        debug!(target: "mojia_shell::thumbnail", "缩略图线程已连接");
        Ok(CaptureWorker {
            connection,
            queue,
            shm,
            manager,
            output,
            state,
        })
    }

    fn capture(&mut self, request: &CaptureRequest) -> Result<CapturedImage, String> {
        let qh = self.queue.handle();
        let frame = self.manager.capture_output_region(
            0,
            &self.output,
            request.x,
            request.y,
            request.width,
            request.height,
            &qh,
            (),
        );

        self.state.info = None;
        self.queue
            .roundtrip(&mut self.state)
            .map_err(|err| format!("roundtrip 失败：{err}"))?;
        let info = self
            .state
            .info
            .clone()
            .ok_or_else(|| "没收到 buffer 事件".to_string())?;

        // pool 要活到读完为止：提前 destory 可能让合成器那边的映射失效
        let (pool, buffer, mmap) = create_shm_buffer(&self.shm, &qh, info.width, info.height)?;
        frame.copy(&buffer);
        self.connection
            .flush()
            .map_err(|err| format!("flush 失败：{err}"))?;

        self.state.ready = false;
        self.state.failed = false;
        let deadline = Instant::now() + Duration::from_secs(2);
        while !self.state.ready && !self.state.failed && Instant::now() < deadline {
            self.queue
                .blocking_dispatch(&mut self.state)
                .map_err(|err| format!("等 ready 失败：{err}"))?;
        }
        if self.state.failed {
            return Err("合成器回了 failed".into());
        }
        if !self.state.ready {
            return Err("等截图超时".into());
        }

        // Argb8888（小端字节序 B,G,R,A）→ RGBA
        let mut pixels = vec![0u8; (info.width * info.height * 4) as usize];
        for y in 0..info.height as usize {
            let src_row = y * info.stride as usize;
            for x in 0..info.width as usize {
                let src = src_row + x * 4;
                let dst = (y * info.width as usize + x) * 4;
                pixels[dst] = mmap[src + 2];
                pixels[dst + 1] = mmap[src + 1];
                pixels[dst + 2] = mmap[src];
                pixels[dst + 3] = 0xff;
            }
        }

        pool.destroy();
        buffer.destroy();
        frame.destroy();

        Ok(CapturedImage {
            width: info.width as i32,
            height: info.height as i32,
            pixels,
        })
    }
}

fn create_shm_buffer(
    shm: &wl_shm::WlShm,
    qh: &QueueHandle<State>,
    width: u32,
    height: u32,
) -> Result<(wl_shm_pool::WlShmPool, wl_buffer::WlBuffer, memmap2::MmapMut), String> {
    let stride = width * 4;
    let size = (stride * height) as usize;

    let fd = unsafe {
        libc::memfd_create(
            c"mojia-thumbnail".as_ptr(),
            libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
        )
    };
    if fd < 0 {
        return Err("memfd_create 失败".into());
    }
    let file = unsafe { std::fs::File::from_raw_fd(fd) };
    file.set_len(size as u64)
        .map_err(|err| format!("设置大小失败：{err}"))?;
    let mmap = unsafe { memmap2::MmapMut::map_mut(&file) }
        .map_err(|err| format!("mmap 失败：{err}"))?;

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
    Ok((pool, buffer, mmap))
}

#[derive(Clone, Debug)]
pub struct BufferInfo {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
}

#[derive(Default)]
struct State {
    info: Option<BufferInfo>,
    ready: bool,
    failed: bool,
}

// ---- 协议 dispatch（大多数事件我们不关心）----

impl Dispatch<wl_registry::WlRegistry, wayland_client::globals::GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &wayland_client::globals::GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm::WlShm, ()> for State {
    fn event(
        _: &mut Self,
        _: &wl_shm::WlShm,
        _: wl_shm::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm_pool::WlShmPool, ()> for State {
    fn event(
        _: &mut Self,
        _: &wl_shm_pool::WlShmPool,
        _: wl_shm_pool::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_buffer::WlBuffer, ()> for State {
    fn event(
        _: &mut Self,
        _: &wl_buffer::WlBuffer,
        _: wl_buffer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_output::WlOutput, ()> for State {
    fn event(
        _: &mut Self,
        _: &wl_output::WlOutput,
        _: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrScreencopyManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ZwlrScreencopyManagerV1,
        _: wayland_protocols_wlr::screencopy::v1::client::zwlr_screencopy_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ZwlrScreencopyFrameV1,
        event: zwlr_screencopy_frame_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_screencopy_frame_v1::Event::Buffer {
                width,
                height,
                stride,
                ..
            } => {
                state.info = Some(BufferInfo {
                    width,
                    height,
                    stride,
                });
            }
            zwlr_screencopy_frame_v1::Event::Ready { .. } => state.ready = true,
            zwlr_screencopy_frame_v1::Event::Failed => state.failed = true,
            _ => {}
        }
    }
}
