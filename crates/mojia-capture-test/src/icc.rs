//! `ext-image-copy-capture` 的最小客户端：**标准协议**版的截图。
//!
//! 和 `wlr-screencopy` 的区别：source 可以是 **toplevel**（某个窗口），合成器会
//! 渲染那个窗口自己的内容 —— 被别的窗口挡住、或者被 Shell 的面板/Dock 盖住都不影响。
//! `wlr-screencopy` 只能截"屏幕上的某块区域"。
//!
//! 用法：
//! ```text
//! WAYLAND_DISPLAY=mojia-0 cargo run -p mojia-capture-test -- --icc-output /tmp/out.ppm
//! WAYLAND_DISPLAY=mojia-0 cargo run -p mojia-capture-test -- \
//!     --icc-toplevel /tmp/win.ppm --app-id org.gnome.Calculator
//! ```

use std::{
    os::fd::{AsFd, FromRawFd},
    time::{Duration, Instant},
};

use memmap2::MmapMut;
use wayland_client::{
    globals::{registry_queue_init, GlobalList, GlobalListContents},
    protocol::{wl_buffer, wl_output, wl_registry, wl_shm},
    Connection, Dispatch, QueueHandle,
};
use wayland_protocols::ext::{
    image_capture_source::v1::client::ext_image_capture_source_v1::ExtImageCaptureSourceV1,
    foreign_toplevel_list::v1::client::{
        ext_foreign_toplevel_handle_v1::{Event as HandleEvent, ExtForeignToplevelHandleV1},
        ext_foreign_toplevel_list_v1::{Event as ListEvent, ExtForeignToplevelListV1},
    },
    image_capture_source::v1::client::{
        ext_foreign_toplevel_image_capture_source_manager_v1::ExtForeignToplevelImageCaptureSourceManagerV1,
        ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1,
    },
    image_copy_capture::v1::client::{
        ext_image_copy_capture_frame_v1::{Event as FrameEvent, ExtImageCopyCaptureFrameV1},
        ext_image_copy_capture_manager_v1::ExtImageCopyCaptureManagerV1,
        ext_image_copy_capture_session_v1::{Event as SessionEvent, ExtImageCopyCaptureSessionV1},
    },
};

/// 要截什么
#[derive(Debug, Clone)]
pub enum Target {
    Output,
    Toplevel {
        app_id: Option<String>,
        title: Option<String>,
    },
}

#[derive(Debug, Clone, Default)]
struct Toplevel {
    identifier: String,
    title: String,
    app_id: String,
    handle: Option<ExtForeignToplevelHandleV1>,
}

#[derive(Default)]
struct State {
    toplevels: Vec<Toplevel>,
    /// constraints：`(width, height)`（buffer 坐标）
    size: Option<(u32, u32)>,
    shm_formats: Vec<u32>,
    constraints_done: bool,
    /// dmabuf 设备（dev_t）
    dmabuf_device: Option<u64>,
    /// fourcc → modifiers
    dmabuf_formats: Vec<(u32, Vec<u64>)>,
    ready: bool,
    failed: Option<u32>,
}

pub fn run(target: Target, path: &str, use_dmabuf: bool) {
    let connection = Connection::connect_to_env().expect("连不上 Wayland");
    let (globals, mut queue) = registry_queue_init::<State>(&connection).expect("读全局失败");
    let qh = queue.handle();
    let mut state = State::default();

    let capture = globals
        .bind::<ExtImageCopyCaptureManagerV1, _, _>(&qh, 1..=1, ())
        .expect("合成器没有 ext-image-copy-capture");

    let source = match &target {
        Target::Output => {
            let output = globals
                .bind::<wl_output::WlOutput, _, _>(&qh, 1..=4, ())
                .expect("没有 wl_output");
            let manager = globals
                .bind::<ExtOutputImageCaptureSourceManagerV1, _, _>(&qh, 1..=1, ())
                .expect("没有 ext_output_image_capture_source_manager_v1");
            manager.create_source(&output, &qh, ())
        }
        Target::Toplevel { app_id, title } => {
            let _list = globals
                .bind::<ExtForeignToplevelListV1, _, _>(&qh, 1..=1, ())
                .expect("没有 ext_foreign_toplevel_list_v1");
            queue.roundtrip(&mut state).expect("等 toplevel 列表失败");
            let wanted = state
                .toplevels
                .iter()
                .find(|t| {
                    app_id
                        .as_ref()
                        .is_some_and(|needle| t.app_id.contains(needle.as_str()))
                        || title
                            .as_ref()
                            .is_some_and(|needle| t.title.contains(needle.as_str()))
                })
                .unwrap_or_else(|| panic!("没有匹配的窗口：{target:?}，现有 {:?}", state.toplevels));
            println!(
                "选中窗口：{} ({}) identifier={}",
                wanted.title, wanted.app_id, wanted.identifier
            );
            let handle = wanted.handle.clone().expect("句柄没了");
            let manager = globals
                .bind::<ExtForeignToplevelImageCaptureSourceManagerV1, _, _>(&qh, 1..=1, ())
                .expect("没有 ext_foreign_toplevel_image_capture_source_manager_v1");
            manager.create_source(&handle, &qh, ())
        }
    };

    let session = capture.create_session(&source, wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_manager_v1::Options::empty(), &qh, ());

    // 等 constraints：buffer_size + shm_format… + done
    let deadline = Instant::now() + Duration::from_secs(5);
    while !state.constraints_done && Instant::now() < deadline {
        queue
            .blocking_dispatch(&mut state)
            .expect("等 constraints 失败");
    }
    let (width, height) = state.size.expect("没收到 buffer_size");
    println!(
        "constraints：{width}x{height}，shm 格式 {:?}，done={}",
        state.shm_formats, state.constraints_done
    );

    let shm = globals
        .bind::<wl_shm::WlShm, _, _>(&qh, 1..=1, ())
        .expect("没有 wl_shm");

    // dmabuf 模式：客户端自己分配、自己提交（合成器直接往里画）
    let (buffer, mmap) = if use_dmabuf {
        println!(
            "合成器广播的 dmabuf：device={:?} formats={:?}",
            state.dmabuf_device.map(|dev| format!("{dev:#x}")),
            state.dmabuf_formats
        );
        let Some(device) = state.dmabuf_device else {
            // 这个会话没有可用的渲染节点（比如嵌套后端在纯 GLX 环境里）：
            // 合成器只广播 shm，dmabuf 用不了。这不是错误，如实报告即可。
            eprintln!(
                "合成器没有广播 dmabuf（这个会话没有渲染节点，只支持 shm），跳过 dmabuf 测试"
            );
            std::process::exit(4);
        };
        let Some((fourcc, modifiers)) = state
            .dmabuf_formats
            .iter()
            .find(|(fourcc, _)| *fourcc == drm::buffer::DrmFourcc::Argb8888 as u32)
            .or_else(|| state.dmabuf_formats.first())
            .map(|(fourcc, modifiers)| (*fourcc, modifiers.clone()))
        else {
            eprintln!("合成器广播了 dmabuf_device 但没有任何格式，跳过 dmabuf 测试");
            std::process::exit(4);
        };
        let modifier = modifiers.first().copied().unwrap_or(0);
        let node = drm::node::DrmNode::from_dev_id(device)
            .map_err(|err| eprintln!("dev_t 转节点失败：{err}"))
            .ok()
            .and_then(|node| node.dev_path())
            .expect("拿不到 dmabuf 设备节点路径");
        println!(
            "分配 dmabuf：node={} fourcc={:#x} modifier={:#x} {width}x{height}",
            node.display(),
            fourcc,
            modifier
        );
        let (fd, stride, modifier, _) = create_dmabuf_buffer(&node, fourcc, modifier, width, height)
            .unwrap_or_else(|| panic!("分配 dmabuf 失败"));
        let dmabuf = globals
            .bind::<wayland_protocols::wp::linux_dmabuf::zv1::client::zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1, _, _>(
                &qh, 1..=3, (),
            )
            .expect("没有 zwp_linux_dmabuf_v1");
        let params = dmabuf.create_params(&qh, ());
        params.add(
            fd.as_fd(),
            0,
            0,
            stride,
            (modifier >> 32) as u32,
            (modifier & 0xffff_ffff) as u32,
        );
        // `create` 直接返回已构造的 wl_buffer（另一位是 `create_immed`）
        let buffer = params.create_immed(
            width as i32,
            height as i32,
            fourcc,
            wayland_protocols::wp::linux_dmabuf::zv1::client::zwp_linux_buffer_params_v1::Flags::empty(),
            &qh,
            (),
        );
        params.destroy();
        // dmabuf 没有 CPU 映射：拿一个空 mmap 占位（后面用临时目录写 PPM 时跳过）
        (buffer, None)
    } else {
        let (buffer, mmap) = create_buffer(&shm, &qh, width, height);
        (buffer, Some(mmap))
    };

    let frame = session.create_frame(&qh, ());
    frame.attach_buffer(&buffer);
    frame.damage_buffer(0, 0, width as i32, height as i32);
    frame.capture();
    connection.flush().expect("flush 失败");

    let deadline = Instant::now() + Duration::from_secs(5);
    while !state.ready && state.failed.is_none() && Instant::now() < deadline {
        queue.blocking_dispatch(&mut state).expect("等 ready 失败");
    }
    if let Some(reason) = state.failed {
        eprintln!("合成器回了 failed({reason})");
        std::process::exit(2);
    }
    if !state.ready {
        eprintln!("等 ready 超时");
        std::process::exit(3);
    }

    if use_dmabuf {
        println!("dmabuf 截图成功：{width}x{height}（像素在 GPU 缓冲里，不落盘）");
        let _ = path;
    } else {
        let mmap = mmap.as_ref().expect("shm 模式应该有映射");
        write_ppm(path, mmap, width, height);
        println!("已保存 {path} ({width}x{height})");
    }

    frame.destroy();
    session.destroy();
    source.destroy();
    let _ = connection.flush();
}

fn write_ppm(path: &str, mmap: &MmapMut, width: u32, height: u32) {
    let mut out = Vec::with_capacity((width * height * 3) as usize + 32);
    out.extend_from_slice(format!("P6\n{width} {height}\n255\n").as_bytes());
    let stride = (width * 4) as usize;
    for y in 0..height as usize {
        let row = y * stride;
        for x in 0..width as usize {
            let px = row + x * 4;
            // Argb8888（小端 B,G,R,A）
            out.push(mmap[px + 2]);
            out.push(mmap[px + 1]);
            out.push(mmap[px]);
        }
    }
    std::fs::write(path, &out).expect("写文件失败");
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
        unsafe { libc::memfd_create(c"mojia-capture-icc".as_ptr() as *const _, libc::MFD_CLOEXEC) };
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
            SessionEvent::ShmFormat { format } => {
                state.shm_formats.push(format.into_result().map(|f| f as u32).unwrap_or(0))
            }
            SessionEvent::DmabufDevice { device } => {
                let mut bytes = [0u8; 8];
                bytes[..device.len().min(8)].copy_from_slice(&device[..device.len().min(8)]);
                state.dmabuf_device = Some(u64::from_ne_bytes(bytes));
            }
            SessionEvent::DmabufFormat { format, modifiers } => {
                let mut list = Vec::new();
                for chunk in modifiers.chunks_exact(8) {
                    let mut bytes = [0u8; 8];
                    bytes.copy_from_slice(chunk);
                    list.push(u64::from_ne_bytes(bytes));
                }
                state.dmabuf_formats.push((format, list));
            }
            SessionEvent::Done => state.constraints_done = true,
            SessionEvent::Stopped => eprintln!("session 被合成器停掉了（窗口没了？）"),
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

impl Dispatch<ExtForeignToplevelListV1, ()> for State {
    // `toplevel` 是 new_id 事件：不声明这个关联，客户端会在收到事件时 panic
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
                handle: Some(toplevel),
                ..Toplevel::default()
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
            .find(|t| t.handle.as_ref().is_some_and(|handle| handle == proxy))
        else {
            return;
        };
        match event {
            HandleEvent::Identifier { identifier } => entry.identifier = identifier,
            HandleEvent::Title { title } => entry.title = title,
            HandleEvent::AppId { app_id } => entry.app_id = app_id,
            HandleEvent::Closed => entry.handle = None,
            _ => {}
        }
    }
}

impl Dispatch<ExtOutputImageCaptureSourceManagerV1, ()> for State {
    fn event(
        _state: &mut Self,
        _proxy: &ExtOutputImageCaptureSourceManagerV1,
        _event: wayland_protocols::ext::image_capture_source::v1::client::ext_output_image_capture_source_manager_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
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

impl Dispatch<wl_output::WlOutput, ()> for State {
    fn event(
        _state: &mut Self,
        _proxy: &wl_output::WlOutput,
        _event: wl_output::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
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

const _: fn(&GlobalList) = |_| {};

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

// ---------------------------------------------------------------- dmabuf 目标
//
// dmabuf 比 shm 多两步：先在**合成器广播的那块设备**上分配缓冲区（带上它广播的
// 格式与修饰符），再用 `zwp_linux_dmabuf_v1` 包成 `wl_buffer` 提交。
// 好处是合成器可以直接把窗口画进去，省掉"读回内存 + memcpy"。

/// 只跑"gbm 分配 dmabuf"这一步，逐步打印，用来定位 crash。
pub fn probe_dmabuf(fourcc: u32, modifier: u64, width: u32, height: u32) {
    use std::os::fd::IntoRawFd;

    let node = std::path::PathBuf::from("/dev/dri/renderD128");
    println!("[probe] node={} fourcc={fourcc:#x} modifier={modifier:#x} {width}x{height}",
        node.display());

    let file = match std::fs::OpenOptions::new().read(true).write(true).open(&node) {
        Ok(file) => file,
        Err(err) => { eprintln!("[probe] 打开节点失败：{err}"); return; }
    };
    println!("[probe] 1 打开节点 ok");
    let _ = file.into_raw_fd();
    let fd: std::os::fd::OwnedFd = match std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&node)
    {
        Ok(file) => file.into(),
        Err(err) => { eprintln!("[probe] 再次打开节点失败：{err}"); return; }
    };
    let gbm = match gbm::Device::new(fd) {
        Ok(device) => device,
        Err(err) => { eprintln!("[probe] gbm 设备失败：{err}"); return; }
    };
    println!("[probe] 2 gbm 设备 ok");
    let format = match gbm::Format::try_from(fourcc) {
        Ok(format) => format,
        Err(err) => { eprintln!("[probe] fourcc 不支持：{err:?}"); return; }
    };
    println!("[probe] 3 format ok: {format:?}");
    let modifier = if modifier == 0 {
        drm::buffer::DrmModifier::Linear
    } else {
        drm::buffer::DrmModifier::from(modifier)
    };
    // **要的是 bo（buffer object），不是 gbm_surface**。
    //
    // 踩过的坑：用 `create_surface_with_modifiers` + `lock_front_buffer()`，
    // 在 NVIDIA 上直接 **segfault** —— surface 还没渲染过，就没有 front buffer，
    // libgbm 里对空指针解引用。给别人的 dmabuf 应该用 `gbm_bo_create`。
    let bo = match gbm.create_buffer_object_with_modifiers2::<()>(
        width,
        height,
        format,
        std::iter::once(modifier),
        gbm::BufferObjectFlags::RENDERING,
    ) {
        Ok(bo) => bo,
        Err(err) => { eprintln!("[probe] create_buffer_object 失败（modifier 不支持？）：{err}"); return; }
    };
    println!("[probe] 4 create_buffer_object ok (stride={})", bo.stride());
    match bo.fd() {
        Ok(fd) => println!("[probe] 5 bo.fd ok ({fd:?})"),
        Err(err) => eprintln!("[probe] bo.fd 失败：{err}"),
    }
    println!("[probe] done");
}

/// 用 gbm 在渲染节点上分配一块 dmabuf，并包成 wl_buffer。
pub fn create_dmabuf_buffer(
    node: &std::path::Path,
    fourcc: u32,
    modifier: u64,
    width: u32,
    height: u32,
) -> Option<(std::os::fd::OwnedFd, u32, u64, u64)> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(node)
        .ok()?;
    let fd: std::os::fd::OwnedFd = file.into();
    let gbm = gbm::Device::new(fd.try_clone().ok()?)
        .map_err(|err| eprintln!("gbm 设备打开失败：{err}"))
        .ok()?;

    let format = gbm::Format::try_from(fourcc).ok()?;
    let modifier = if modifier == 0 {
        drm::buffer::DrmModifier::Linear
    } else {
        drm::buffer::DrmModifier::from(modifier)
    };
    // 用 `gbm_bo_create_with_modifiers` 而不是 gbm_surface：我们要的是一块**可以
    // 直接交给别人的 dmabuf**，不需要"surface"那套前/后缓冲语义
    // （而且 surface 没渲染过时 `lock_front_buffer()` 在 NVIDIA 上会 segfault）。
    let bo = gbm
        .create_buffer_object_with_modifiers2::<()>(
            width,
            height,
            format,
            std::iter::once(modifier),
            gbm::BufferObjectFlags::RENDERING,
        )
        .map_err(|err| eprintln!("gbm 分配 buffer object 失败（modifier 不支持？）：{err}"))
        .ok()?;
    let stride = bo.stride();
    // gbm 的 BufferObject 能 dup 出 dmabuf 的 fd
    let fd = bo
        .fd()
        .map_err(|err| eprintln!("gbm 取 fd 失败：{err}"))
        .ok()?;
    Some((fd, stride, u64::from(modifier), u64::from(width)))
}

impl Dispatch<wayland_protocols::wp::linux_dmabuf::zv1::client::zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1, ()> for State {
    fn event(
        _state: &mut Self,
        _proxy: &wayland_protocols::wp::linux_dmabuf::zv1::client::zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
        _event: wayland_protocols::wp::linux_dmabuf::zv1::client::zwp_linux_dmabuf_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wayland_protocols::wp::linux_dmabuf::zv1::client::zwp_linux_buffer_params_v1::ZwpLinuxBufferParamsV1, ()> for State {
    fn event(
        _state: &mut Self,
        _proxy: &wayland_protocols::wp::linux_dmabuf::zv1::client::zwp_linux_buffer_params_v1::ZwpLinuxBufferParamsV1,
        _event: wayland_protocols::wp::linux_dmabuf::zv1::client::zwp_linux_buffer_params_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}
