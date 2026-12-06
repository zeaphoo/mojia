//! `ext-image-copy-capture-v1` + `ext-image-capture-source-v1`：**标准的**截图协议。
//!
//! 和 `wlr-screencopy` 的区别就在这里：
//!
//! * `wlr-screencopy` 只能截"输出上的某块区域"。窗口缩略图只能截窗口所在的屏幕
//!   矩形，被别的窗口 / Shell 组件挡住时会连遮挡一起截进去（docs/15 §8）。
//! * `ext-image-copy-capture` 的 **source 可以是 toplevel**：客户端说"我要这个
//!   窗口"，合成器渲染这个窗口自己的元素树。遮挡问题从协议层面消失。
//!
//! 两者**并存**：grim / waybar 之类仍走 `wlr-screencopy`，新工具（以及我们自己的
//! Shell 缩略图）走标准协议。
//!
//! ## 实现范围
//!
//! | 能力 | 状态 |
//! |---|---|
//! | output source | ✅ shm（dmabuf 见下） |
//! | toplevel source | ✅ shm（只广播 shm 格式） |
//! | 光标 | 已画进图里；`create_pointer_cursor_session` 直接 `post_error` |
//! | damage | 每帧整块（`damage(0,0,w,h)`），不做增量 |
//!
//! dmabuf 还没接：那需要"渲染进客户端 dmabuf"的两条路径（整输出已有，
//! 单窗口还没有），先只广播 shm，客户端会按 shm 提交 buffer —— 协议允许这样。

use std::sync::Mutex;

use smithay::{
    output::Output,
    reexports::{
        wayland_protocols::ext::{
            image_capture_source::v1::server::{
                ext_foreign_toplevel_image_capture_source_manager_v1::{
                    ExtForeignToplevelImageCaptureSourceManagerV1, Request as ToplevelSourceRequest,
                },
                ext_image_capture_source_v1::{
                    ExtImageCaptureSourceV1, Request as SourceRequest,
                },
                ext_output_image_capture_source_manager_v1::{
                    ExtOutputImageCaptureSourceManagerV1, Request as OutputSourceRequest,
                },
            },
            image_copy_capture::v1::server::{
                ext_image_copy_capture_frame_v1::{
                    ExtImageCopyCaptureFrameV1, FailureReason, Request as FrameRequest,
                },
                ext_image_copy_capture_cursor_session_v1::{
                    ExtImageCopyCaptureCursorSessionV1, Request as CursorSessionRequest,
                },
                ext_image_copy_capture_manager_v1::{
                    ExtImageCopyCaptureManagerV1, Request as ManagerRequest,
                },
                ext_image_copy_capture_session_v1::{
                    ExtImageCopyCaptureSessionV1, Request as SessionRequest,
                },
            },
        },
        wayland_server::{
            protocol::{wl_buffer::WlBuffer, wl_shm},
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
        },
    },
    utils::{Logical, Rectangle, Size},
    wayland::foreign_toplevel_list::{ForeignToplevelHandle, ForeignToplevelListState},
};

use crate::state::Mojia;

/// 一个 capture source 指向什么。
#[derive(Debug, Clone)]
pub enum SourceKind {
    Output(Output),
    /// 窗口的 foreign-toplevel **标识符**（`ForeignToplevelHandle::identifier()`）。
    ///
    /// 存字符串而不是 handle：handle 是协议资源，窗口关掉就失效；
    /// 标识符是纯字符串，截图时按它去窗口列表里找当前活着的那个窗口。
    Toplevel(String),
}

/// 一个 session 截什么
#[derive(Debug, Clone)]
pub enum SessionSource {
    /// 输出或窗口的图像
    Image(SourceKind),
    /// 光标图像（`create_pointer_cursor_session`）；尺寸是光标位图大小
    Cursor,
}

/// session 的 user data
pub struct SessionData {
    pub source: SessionSource,
}

/// cursor session 的 user data
pub struct CursorSessionData {
    pub source: SourceKind,
}

/// frame 的 user data
///
/// `attach_buffer` 之后再 `capture()`，中间要保存客户端给的 buffer ——
/// `Dispatch` 只给我们 `&FrameData`，所以用 `RefCell`。
pub struct FrameData {
    pub source: SessionSource,
    pub buffer: Mutex<Option<WlBuffer>>,
}

// ---------------------------------------------------------------- 全局对象

/// 创建全局对象（`main` 里调一次）
pub fn init(dh: &DisplayHandle) {
    dh.create_global::<Mojia, ExtImageCopyCaptureManagerV1, ()>(1, ());
    dh.create_global::<Mojia, ExtOutputImageCaptureSourceManagerV1, ()>(1, ());
    dh.create_global::<Mojia, ExtForeignToplevelImageCaptureSourceManagerV1, ()>(1, ());
    tracing::info!("已启用：ext-image-copy-capture（output / toplevel 两种 source，shm）");
}

impl GlobalDispatch<ExtImageCopyCaptureManagerV1, ()> for Mojia {
    fn bind(
        _state: &mut Self,
        _dh: &DisplayHandle,
        _client: &Client,
        resource: New<ExtImageCopyCaptureManagerV1>,
        _data: &(),
        init: &mut DataInit<'_, Self>,
    ) {
        init.init(resource, ());
    }
}

impl GlobalDispatch<ExtOutputImageCaptureSourceManagerV1, ()> for Mojia {
    fn bind(
        _state: &mut Self,
        _dh: &DisplayHandle,
        _client: &Client,
        resource: New<ExtOutputImageCaptureSourceManagerV1>,
        _data: &(),
        init: &mut DataInit<'_, Self>,
    ) {
        init.init(resource, ());
    }
}

impl GlobalDispatch<ExtForeignToplevelImageCaptureSourceManagerV1, ()> for Mojia {
    fn bind(
        _state: &mut Self,
        _dh: &DisplayHandle,
        _client: &Client,
        resource: New<ExtForeignToplevelImageCaptureSourceManagerV1>,
        _data: &(),
        init: &mut DataInit<'_, Self>,
    ) {
        init.init(resource, ());
    }
}

// ---------------------------------------------------------------- capture source

impl Dispatch<ExtImageCaptureSourceV1, SourceKind> for Mojia {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &ExtImageCaptureSourceV1,
        _request: SourceRequest,
        _data: &SourceKind,
        _dh: &DisplayHandle,
        _init: &mut DataInit<'_, Self>,
    ) {
        // 只有 destroy；资源生命周期由 wayland-server 管理
    }
}

impl Dispatch<ExtOutputImageCaptureSourceManagerV1, ()> for Mojia {
    fn request(
        _state: &mut Self,
        _client: &Client,
        resource: &ExtOutputImageCaptureSourceManagerV1,
        request: OutputSourceRequest,
        _data: &(),
        _dh: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        match request {
            OutputSourceRequest::CreateSource { source, output } => {
                let Some(output) = Output::from_resource(&output) else {
                    resource.post_error(1u32, "unknown output".to_string());
                    return;
                };
                init.init(source, SourceKind::Output(output));
            }
            OutputSourceRequest::Destroy => {}
            _ => {}
        }
    }
}

impl Dispatch<ExtForeignToplevelImageCaptureSourceManagerV1, ()> for Mojia {
    fn request(
        _state: &mut Self,
        _client: &Client,
        resource: &ExtForeignToplevelImageCaptureSourceManagerV1,
        request: ToplevelSourceRequest,
        _data: &(),
        _dh: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        match request {
            ToplevelSourceRequest::CreateSource {
                source,
                toplevel_handle,
            } => {
                let Some(handle) = ForeignToplevelHandle::from_resource(&toplevel_handle) else {
                    resource.post_error(1u32, "unknown toplevel handle".to_string());
                    return;
                };
                init.init(source, SourceKind::Toplevel(handle.identifier()));
            }
            ToplevelSourceRequest::Destroy => {}
            _ => {}
        }
    }
}

// ---------------------------------------------------------------- copy capture

impl Dispatch<ExtImageCopyCaptureManagerV1, ()> for Mojia {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &ExtImageCopyCaptureManagerV1,
        request: ManagerRequest,
        _data: &(),
        _dh: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        match request {
            ManagerRequest::CreateSession { session, source, .. } => {
                let Some(kind) = source.data::<SourceKind>().cloned() else {
                    resource.post_error(1u32, "source has no data".to_string());
                    return;
                };
                let new_session = init.init(
                    session,
                    SessionData {
                        source: SessionSource::Image(kind.clone()),
                    },
                );
                send_constraints(state, &new_session, &SessionSource::Image(kind.clone()));
                if let Some(identifier) = session_identifier(&kind) {
                    state.capture_sessions.push((identifier, new_session));
                }
            }
            ManagerRequest::CreatePointerCursorSession { session, source, .. } => {
                let Some(kind) = source.data::<SourceKind>().cloned() else {
                    resource.post_error(1u32, "source has no data".to_string());
                    return;
                };
                let new_session = init.init(
                    session,
                    CursorSessionData {
                        source: kind.clone(),
                    },
                );
                // 光标进/出捕获区域 + 位置/热点：创建时按当前状态初始化，
                // 之后每次指针移动（每秒聚合一次）再更新
                match cursor_position_in_source(state, &kind) {
                    Some((x, y)) => {
                        new_session.enter();
                        new_session.position(x, y);
                        let hotspot = state.pointer_element.hotspot();
                        new_session.hotspot(hotspot.x, hotspot.y);
                    }
                    None => new_session.leave(),
                }
                state.cursor_sessions.push((kind, new_session));
            }
            ManagerRequest::Destroy => {}
            _ => {}
        }
    }
}

fn session_identifier(kind: &SourceKind) -> Option<String> {
    match kind {
        SourceKind::Toplevel(identifier) => Some(identifier.clone()),
        SourceKind::Output(_) => None,
    }
}

/// 把 constraints（尺寸 + 支持的格式 + done）发给 session。
///
/// 会话期间允许重发：窗口被客户端改了尺寸时，我们会在截图失败的同时发一份新的。
fn send_constraints(
    state: &Mojia,
    session: &ExtImageCopyCaptureSessionV1,
    source: &SessionSource,
) {
    let kind = match source {
        SessionSource::Image(kind) => kind,
        SessionSource::Cursor => {
            // 光标 session 只要一张小图：尺寸 = 光标位图
            let (w, h) = state.pointer_element.physical_size();
            session.buffer_size(w.max(1) as u32, h.max(1) as u32);
            session.shm_format(wl_shm::Format::Argb8888);
            session.done();
            return;
        }
    };
    let size = match kind {
        SourceKind::Output(output) => output
            .current_mode()
            .map(|mode| (mode.size.w.max(1), mode.size.h.max(1)))
            .unwrap_or((1, 1)),
        SourceKind::Toplevel(identifier) => state
            .window_by_foreign_identifier(identifier)
            .map(|window| {
                let size = window.geometry().size;
                (size.w.max(1), size.h.max(1))
            })
            .unwrap_or((1, 1)),
    };
    session.buffer_size(size.0 as u32, size.1 as u32);
    session.shm_format(wl_shm::Format::Argb8888);
    session.shm_format(wl_shm::Format::Xrgb8888);

    // dmabuf：告诉客户端"在哪块设备上分配、哪些格式/修饰符能当渲染目标"。
    // 拿不到渲染节点（比如嵌套后端在纯 GLX 环境里）就只给 shm —— 协议允许。
    if let Some(device) = state.capture_dmabuf_device {
        session.dmabuf_device(device.to_ne_bytes().to_vec());
        // 按 fourcc 归组，一条 format 事件带一组 modifier
        let mut grouped: std::collections::HashMap<u32, Vec<u8>> = std::collections::HashMap::new();
        for format in &state.capture_dmabuf_formats {
            let modifier = u64::from(format.modifier);
            // `DrmModifier::Invalid`（u64::MAX）是"没有修饰符信息"的哨兵，
            // 广播出去会让客户端尝试用它分配（必然失败），直接跳过
            if modifier == u64::MAX {
                continue;
            }
            grouped
                .entry(format.code as u32)
                .or_default()
                .extend_from_slice(&modifier.to_ne_bytes());
        }
        for (code, modifiers) in grouped {
            session.dmabuf_format(code, modifiers);
        }
    }
    session.done();
}

impl Dispatch<ExtImageCopyCaptureCursorSessionV1, CursorSessionData> for Mojia {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &ExtImageCopyCaptureCursorSessionV1,
        request: CursorSessionRequest,
        data: &CursorSessionData,
        _dh: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        match request {
            CursorSessionRequest::GetCaptureSession { session } => {
                // 源已经失效（窗口关了/输出拔了）：给一个空 session，客户端会看到
                // `stopped`（size=1x1），比直接崩协议好
                let alive = match data.source {
                    SourceKind::Output(ref output) => state.space.outputs().any(|o| o == output),
                    SourceKind::Toplevel(ref identifier) => {
                        state.window_by_foreign_identifier(identifier).is_some()
                    }
                };
                let new_session = init.init(
                    session,
                    SessionData {
                        source: SessionSource::Cursor,
                    },
                );
                if !alive {
                    new_session.stopped();
                }
            }
            CursorSessionRequest::Destroy => {
                // 客户端撤了：别再给它发 position/hotspot
                state
                    .cursor_sessions
                    .retain(|(_, known)| known != resource);
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureSessionV1, SessionData> for Mojia {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &ExtImageCopyCaptureSessionV1,
        request: SessionRequest,
        data: &SessionData,
        _dh: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        match request {
            SessionRequest::CreateFrame { frame } => {
                init.init(
                    frame,
                    FrameData {
                        source: data.source.clone(),
                        buffer: Mutex::new(None),
                    },
                );
            }
            SessionRequest::Destroy => {}
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureFrameV1, FrameData> for Mojia {
    fn request(
        state: &mut Self,
        _client: &Client,
        frame: &ExtImageCopyCaptureFrameV1,
        request: FrameRequest,
        data: &FrameData,
        _dh: &DisplayHandle,
        _init: &mut DataInit<'_, Self>,
    ) {
        match request {
            FrameRequest::AttachBuffer { buffer } => {
                if let Ok(mut slot) = data.buffer.lock() {
                    *slot = Some(buffer);
                }
            }
            FrameRequest::DamageBuffer { .. } => {
                // 每帧整块重绘，忽略增量
            }
            FrameRequest::Capture => {
                let buffer = data.buffer.lock().ok().and_then(|slot| slot.clone());
                match buffer {
                    Some(buffer) => capture_into_frame(state, frame, &data.source, &buffer),
                    None => frame.failed(FailureReason::Unknown),
                }
            }
            FrameRequest::Destroy => {
                if let Ok(mut slot) = data.buffer.lock() {
                    *slot = None;
                }
            }
            _ => {}
        }
    }
}

/// 光标 session 的一帧：渲染光标图像 → 拷进客户端 shm buffer。
///
/// 只支持 shm（一张 24×24 的图不值得为零拷贝搞一套 dmabuf 约束）。
fn capture_cursor_into_frame(
    state: &mut Mojia,
    frame: &ExtImageCopyCaptureFrameV1,
    buffer: &WlBuffer,
) {
    use smithay::wayland::shm;

    let info = shm::with_buffer_contents(buffer, |_ptr, _len, data| {
        (data.width, data.height, data.format)
    });
    let Ok((width, height, format)) = info else {
        frame.failed(FailureReason::Unknown);
        return;
    };
    if format != wl_shm::Format::Argb8888 && format != wl_shm::Format::Xrgb8888 {
        frame.failed(FailureReason::Unknown);
        return;
    }

    let Some(backend) = state.backend.clone() else {
        frame.failed(FailureReason::Unknown);
        return;
    };
    let capture = match backend.capture_cursor(state, (width, height)) {
        Ok(capture) => capture,
        Err(err) => {
            tracing::debug!(%err, "cursor session：渲染光标失败");
            frame.failed(FailureReason::Unknown);
            return;
        }
    };

    if capture.width != width || capture.height != height {
        tracing::debug!(
            want = ?(width, height),
            got = ?(capture.width, capture.height),
            "cursor session：buffer 尺寸不匹配"
        );
        frame.failed(FailureReason::BufferConstraints);
        return;
    }

    let copied = shm::with_buffer_contents_mut(buffer, |ptr, len, data| {
        let row_bytes = (capture.width as usize) * 4;
        let dst_stride = data.stride as usize;
        if dst_stride < row_bytes || len < dst_stride * capture.height as usize {
            return false;
        }
        for row in 0..capture.height as usize {
            unsafe {
                std::ptr::copy_nonoverlapping(
                    capture.pixels.as_ptr().add(row * capture.stride as usize),
                    ptr.add(row * dst_stride),
                    row_bytes,
                );
            }
        }
        true
    });

    match copied {
        Ok(true) => {
            frame.transform(
                smithay::reexports::wayland_server::protocol::wl_output::Transform::Normal,
            );
            frame.damage(0, 0, width, height);
            frame.ready();
        }
        _ => frame.failed(FailureReason::Unknown),
    }
}

/// dmabuf 目标：直接渲染进去，然后 transform / damage / ready。
fn capture_into_dmabuf_frame(
    state: &mut Mojia,
    frame: &ExtImageCopyCaptureFrameV1,
    source: &SourceKind,
    dmabuf: &smithay::backend::allocator::dmabuf::Dmabuf,
) {
    use smithay::backend::allocator::Buffer as _;

    let Some(backend) = state.backend.clone() else {
        frame.failed(FailureReason::Unknown);
        return;
    };
    let (width, height) = (dmabuf.width() as i32, dmabuf.height() as i32);

    let result = match source {
        SourceKind::Output(output) => {
            let Some(geometry) = state.space.output_geometry(output) else {
                frame.failed(FailureReason::Unknown);
                return;
            };
            let region = Rectangle::<i32, Logical>::new(
                (0, 0).into(),
                Size::from((geometry.size.w, geometry.size.h)),
            );
            backend.capture_region_to_dmabuf(state, output, region, dmabuf)
        }
        SourceKind::Toplevel(identifier) => {
            let Some(window) = state.window_by_foreign_identifier(identifier) else {
                frame.failed(FailureReason::Unknown);
                return;
            };
            backend.capture_window_to_dmabuf(state, &window, dmabuf)
        }
    };

    match result {
        Ok(()) => {
            frame.transform(
                smithay::reexports::wayland_server::protocol::wl_output::Transform::Normal,
            );
            frame.damage(0, 0, width, height);
            frame.ready();
        }
        Err(err) => {
            tracing::debug!(%err, "ext-image-copy-capture：dmabuf 渲染失败");
            frame.failed(FailureReason::Unknown);
        }
    }
}

/// 光标热点相对 source 左上角的位置（cursor session 的 `position` 事件用）。
fn cursor_position_in_source(state: &Mojia, source: &SourceKind) -> Option<(i32, i32)> {
    let pointer = state.seat.get_pointer()?;
    let location = pointer.current_location();

    // 捕获区域的全局矩形（逻辑坐标）
    let area = match source {
        SourceKind::Output(output) => state.space.output_geometry(output)?,
        SourceKind::Toplevel(identifier) => {
            let window = state.window_by_foreign_identifier(identifier)?;
            let loc = state.space.element_location(&window)?;
            let size = window.geometry().size;
            Rectangle::<i32, Logical>::new(loc, Size::from((size.w.max(1), size.h.max(1))))
        }
    };

    let x = location.x - f64::from(area.loc.x);
    let y = location.y - f64::from(area.loc.y);
    if x < 0.0 || y < 0.0 || x > f64::from(area.size.w) || y > f64::from(area.size.h) {
        return None;
    }
    Some((x as i32, y as i32))
}

/// 指针动了：把 cursor session 的 `position` / `hotspot` 刷新一遍（每秒聚合）。
pub fn update_cursor_sessions(state: &mut Mojia) {
    if state.cursor_sessions.is_empty() {
        return;
    }
    let hotspot = state.pointer_element.hotspot();
    let mut alive = Vec::with_capacity(state.cursor_sessions.len());
    for (kind, session) in std::mem::take(&mut state.cursor_sessions) {
        match cursor_position_in_source(state, &kind) {
            Some((x, y)) => {
                session.position(x, y);
                session.hotspot(hotspot.x, hotspot.y);
            }
            None => session.leave(),
        }
        alive.push((kind, session));
    }
    state.cursor_sessions = alive;
}

/// 渲染 → 拷进客户端 buffer → transform / damage / ready。
fn capture_into_frame(
    state: &mut Mojia,
    frame: &ExtImageCopyCaptureFrameV1,
    source: &SessionSource,
    buffer: &WlBuffer,
) {
    let SessionSource::Image(source) = source else {
        return capture_cursor_into_frame(state, frame, buffer);
    };
    use smithay::wayland::shm;

    // dmabuf 路径：省掉"读回 + memcpy"，客户端直接拿到纹理
    if let Ok(dmabuf) = smithay::wayland::dmabuf::get_dmabuf(buffer) {
        use smithay::backend::allocator::Buffer as _;
        tracing::debug!(
            width = dmabuf.width(),
            height = dmabuf.height(),
            format = ?dmabuf.format().code,
            modifier = ?dmabuf.format().modifier,
            "ext-image-copy-capture：dmabuf 目标"
        );
        capture_into_dmabuf_frame(state, frame, source, dmabuf);
        return;
    }

    let info = shm::with_buffer_contents(buffer, |_ptr, _len, data| {
        (data.width, data.height, data.format, data.stride)
    });
    let Ok((width, height, format, _stride)) = info else {
        frame.failed(FailureReason::Unknown);
        return;
    };
    if format != wl_shm::Format::Argb8888 && format != wl_shm::Format::Xrgb8888 {
        frame.failed(FailureReason::Unknown);
        return;
    }
    if width <= 0 || height <= 0 {
        frame.failed(FailureReason::Unknown);
        return;
    }

    let Some(backend) = state.backend.clone() else {
        frame.failed(FailureReason::Unknown);
        return;
    };

    let capture = match source {
        SourceKind::Output(output) => {
            let Some(geometry) = state.space.output_geometry(output) else {
                frame.failed(FailureReason::Unknown);
                return;
            };
            let region = Rectangle::<i32, Logical>::new(
                (0, 0).into(),
                Size::from((geometry.size.w, geometry.size.h)),
            );
            // 光标走单独的 cursor session，不烤进帧里
            backend.capture_region(state, output, region, false)
        }
        SourceKind::Toplevel(identifier) => {
            let Some(window) = state.window_by_foreign_identifier(identifier) else {
                frame.failed(FailureReason::Unknown);
                return;
            };
            backend.capture_window(state, &window, (width, height))
        }
    };

    let capture = match capture {
        Ok(capture) => capture,
        Err(err) => {
            tracing::debug!(%err, "ext-image-copy-capture：渲染失败");
            frame.failed(FailureReason::Unknown);
            return;
        }
    };

    // 尺寸必须和客户端 buffer 一致（协议要求）
    if capture.width != width || capture.height != height {
        tracing::debug!(
            want = ?(width, height),
            got = ?(capture.width, capture.height),
            "ext-image-copy-capture：buffer 尺寸不匹配（窗口可能刚改过尺寸）"
        );
        frame.failed(FailureReason::BufferConstraints);
        return;
    }

    let copied = shm::with_buffer_contents_mut(buffer, |ptr, len, data| {
        let row_bytes = (capture.width as usize) * 4;
        let dst_stride = data.stride as usize;
        if dst_stride < row_bytes || len < dst_stride * capture.height as usize {
            return false;
        }
        for row in 0..capture.height as usize {
            unsafe {
                std::ptr::copy_nonoverlapping(
                    capture.pixels.as_ptr().add(row * capture.stride as usize),
                    ptr.add(row * dst_stride),
                    row_bytes,
                );
            }
        }
        true
    });

    match copied {
        Ok(true) => {
            // 像素已经是"左上角是第一行"，不让客户端再翻
            frame.transform(
                smithay::reexports::wayland_server::protocol::wl_output::Transform::Normal,
            );
            frame.damage(0, 0, width, height);
            frame.ready();
        }
        _ => frame.failed(FailureReason::Unknown),
    }
}

// ---------------------------------------------------------------- 窗口生命周期

/// 创建 foreign-toplevel-list 的状态（`main` 里调一次）
pub fn init_toplevel_list(state: &mut Mojia) {
    let dh = state.display_handle.clone();
    state.foreign_toplevel_list = Some(ForeignToplevelListState::new::<Mojia>(&dh));
}

impl smithay::wayland::foreign_toplevel_list::ForeignToplevelListHandler for Mojia {
    fn foreign_toplevel_list_state(&mut self) -> &mut ForeignToplevelListState {
        self.foreign_toplevel_list
            .as_mut()
            .expect("foreign-toplevel-list 未初始化")
    }
}

smithay::delegate_foreign_toplevel_list!(Mojia);
