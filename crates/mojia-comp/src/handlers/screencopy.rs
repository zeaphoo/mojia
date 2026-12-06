//! `zwlr_screencopy_unstable_v1`（截图）的服务端。
//!
//! ## 为什么先做它而不是 `ext-image-copy-capture`
//!
//! 两条路共用同一块最难的代码：**把当前画面渲染进客户端给的 buffer**。
//! `wlr-screencopy` 协议面小得多（manager + frame 两个接口），
//! 先把它跑通，再套 `ext-image-copy-capture` 就只是加状态机。
//! 详细权衡见 docs/15-capture-plan.md。
//!
//! ## 当前支持
//!
//! - `capture_output` / `capture_output_region`（区域坐标是**输出逻辑坐标**）
//! - `copy` / `copy_with_damage`：**只支持 wl_shm buffer**（Argb8888）
//! - dmabuf buffer：直接回 `failed`（还没做，grim 默认走 shm 不受影响）
//! - `overlay_cursor`：忽略（不把光标烤进截图）
//!
//! ## 实现要点
//!
//! 渲染走 `BackendHandle::capture_region()`：把 scene 画进一个离屏纹理，
//! 再 `copy_framebuffer` 读出指定区域。**不要**直接读窗口后端的主帧缓冲 ——
//! 那个只在每一帧渲染时有效。

use smithay::{
    output::Output,
    reexports::{
        wayland_protocols_wlr::screencopy::v1::server::{
            zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1},
            zwlr_screencopy_manager_v1::{self, ZwlrScreencopyManagerV1},
        },
        wayland_server::{
            protocol::{wl_buffer::WlBuffer, wl_output::WlOutput, wl_shm},
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New,
        },
    },
    utils::{Logical, Rectangle},
};
use tracing::{debug, warn};

use crate::state::Mojia;

/// 一帧截图的请求参数（挂在 frame 资源的 user data 上）
pub struct FrameData {
    /// 输出逻辑坐标下的区域
    pub region: Rectangle<i32, Logical>,
    /// 所属输出的尺寸（判断"是不是整输出"用）
    pub output_size: smithay::utils::Size<i32, Logical>,
    /// `overlay_cursor`：要不要把光标烤进图里（协议里客户端说了算）
    pub include_cursor: bool,
    /// 截哪块屏。**多输出时区域坐标是这块屏内部的**，所以必须把屏一起带上。
    pub output: Output,
}

impl FrameData {
    fn output_size(&self) -> Option<smithay::utils::Size<i32, Logical>> {
        Some(self.output_size)
    }
}

pub fn init(display: &DisplayHandle) {
    display.create_global::<Mojia, ZwlrScreencopyManagerV1, ()>(3, ());
}

impl GlobalDispatch<ZwlrScreencopyManagerV1, ()> for Mojia {
    fn bind(
        _state: &mut Self,
        _dh: &DisplayHandle,
        _client: &Client,
        resource: New<ZwlrScreencopyManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ZwlrScreencopyManagerV1, ()> for Mojia {
    fn request(
        state: &mut Self,
        _client: &Client,
        _manager: &ZwlrScreencopyManagerV1,
        request: zwlr_screencopy_manager_v1::Request,
        _data: &(),
        dh: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwlr_screencopy_manager_v1::Request::CaptureOutput {
                frame,
                overlay_cursor,
                output,
            } => {
                create_frame(
                    state,
                    dh,
                    data_init,
                    frame,
                    &output,
                    None,
                    overlay_cursor != 0,
                );
            }
            zwlr_screencopy_manager_v1::Request::CaptureOutputRegion {
                frame,
                overlay_cursor,
                output,
                x,
                y,
                width,
                height,
            } => {
                create_frame(
                    state,
                    dh,
                    data_init,
                    frame,
                    &output,
                    Some(Rectangle::new((x, y).into(), (width, height).into())),
                    overlay_cursor != 0,
                );
            }
            zwlr_screencopy_manager_v1::Request::Destroy => {}
            _ => {}
        }
    }
}

/// 创建 frame 资源并立刻发 `buffer` 事件（告诉客户端要用什么格式的 shm buffer）
fn create_frame(
    state: &mut Mojia,
    dh: &DisplayHandle,
    data_init: &mut DataInit<'_, Mojia>,
    frame: New<ZwlrScreencopyFrameV1>,
    output: &WlOutput,
    region: Option<Rectangle<i32, Logical>>,
    include_cursor: bool,
) {
    let Some(output) = Output::from_resource(output) else {
        warn!("截图请求里的 wl_output 不认识，直接失败");
        return;
    };
    let Some(geo) = state.space.output_geometry(&output) else {
        warn!("输出没有几何，截图失败");
        return;
    };
    // 没有指定区域 = 整个输出（输出逻辑坐标从 0 开始）
    let region = region.unwrap_or_else(|| Rectangle::from_size(geo.size));

    let scale = output.current_scale().fractional_scale().max(1.0);
    let width = (region.size.w as f64 * scale).round().max(1.0) as u32;
    let height = (region.size.h as f64 * scale).round().max(1.0) as u32;
    let stride = width * 4;

    let _ = dh;
    let frame = data_init.init(
        frame,
        FrameData {
            region,
            output_size: geo.size,
            include_cursor,
            output: output.clone(),
        },
    );

    // shm 路径（grim 等工具默认用它）
    frame.buffer(wl_shm::Format::Argb8888, width, height, stride);
    // dmabuf 路径（省掉一次读回 + memcpy）
    frame.linux_dmabuf(
        smithay::backend::allocator::Fourcc::Argb8888 as u32,
        width,
        height,
    );
    debug!(width, height, stride, ?region, "创建截图 frame");
}

impl Dispatch<ZwlrScreencopyFrameV1, FrameData> for Mojia {
    fn request(
        state: &mut Self,
        _client: &Client,
        frame: &ZwlrScreencopyFrameV1,
        request: zwlr_screencopy_frame_v1::Request,
        data: &FrameData,
        _dh: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwlr_screencopy_frame_v1::Request::Copy { buffer } => {
                if let Err(err) = capture_into(state, frame, data, &buffer) {
                    // debug 级：DRM 后端还不支持截图，客户端（Shell 缩略图）
                    // 探测到失败后会自己停用，这里不需要每次都 warn
                    debug!(%err, "截图失败");
                    frame.failed();
                }
            }
            zwlr_screencopy_frame_v1::Request::CopyWithDamage { buffer } => {
                if let Err(err) = capture_into(state, frame, data, &buffer) {
                    debug!(%err, "截图失败（copy_with_damage）");
                    frame.failed();
                }
            }
            zwlr_screencopy_frame_v1::Request::Destroy => {}
            _ => {}
        }
    }
}

/// 真正干活：让后端把区域渲染成像素，再拷进客户端的 shm buffer
fn capture_into(
    state: &mut Mojia,
    frame: &ZwlrScreencopyFrameV1,
    data: &FrameData,
    buffer: &WlBuffer,
) -> Result<(), String> {
    let Some(backend) = state.backend.clone() else {
        return Err("没有后端".into());
    };

    // 客户端给的是 dmabuf 就直接渲进去，不用读回内存
    if let Ok(dmabuf) = smithay::wayland::dmabuf::get_dmabuf(buffer) {
        // 区域截图的 dmabuf 目标需要把 scene 偏移到区域原点（还没做）；
        // 先只支持"整输出"，避免把整幅画面塞进一个小 buffer 里画错。
        let full_output = data
            .output_size()
            .map(|size| data.region.loc == (0, 0).into() && data.region.size == size)
            .unwrap_or(false);
        if !full_output {
            return Err("dmabuf 目前只支持整输出截图（区域截图请用 shm）".into());
        }
        let dmabuf = dmabuf.clone();
        backend.capture_region_to_dmabuf(state, &data.output, data.region, &dmabuf)?;
        let elapsed = state.start_time.elapsed();
        let secs = elapsed.as_secs();
        frame.flags(zwlr_screencopy_frame_v1::Flags::empty());
        frame.ready(
            (secs >> 32) as u32,
            secs as u32,
            elapsed.subsec_nanos(),
        );
        debug!("截图完成（dmabuf）");
        return Ok(());
    }

    // 后端可能正好在渲染（借用冲突），这时候失败让客户端重试即可
    let capture = backend.capture_region(state, &data.output, data.region, data.include_cursor)?;

    // 时间戳：协议要 CLOCK_MONOTONIC 的秒 + 纳秒；用进程启动以来的时间近似
    let elapsed = state.start_time.elapsed();
    let secs = elapsed.as_secs();
    let nsecs = elapsed.subsec_nanos();

    // 注意：必须用 `with_buffer_contents_mut` —— 只读版本给的是只读映射，
    // 往里写会落到私有副本上（客户端永远看不到），这正是"截图数据正确但
    // Shell 拿到的缩略图是全黑"的根因。
    let result = smithay::wayland::shm::with_buffer_contents_mut(buffer, |ptr, len, info| {
        if info.width as usize != capture.width as usize
            || info.height as usize != capture.height as usize
        {
            return Err(format!(
                "客户端 buffer 尺寸不对：{}x{}，期望 {}x{}",
                info.width, info.height, capture.width, capture.height
            ));
        }
        let src_stride = capture.stride as usize;
        let dst_stride = info.stride as usize;
        let row_bytes = (capture.width as usize) * 4;
        if dst_stride < row_bytes {
            return Err("客户端 buffer stride 太小".into());
        }
        if len < dst_stride * capture.height as usize {
            return Err("客户端 buffer 太短".into());
        }
        let dst = ptr;
        for row in 0..capture.height as usize {
            unsafe {
                std::ptr::copy_nonoverlapping(
                    capture.pixels.as_ptr().add(row * src_stride),
                    dst.add(row * dst_stride),
                    row_bytes,
                );
            }
        }
        Ok(())
    });

    // `MOJIA_CAPTURE_DUMP=<目录>`：把拿到的像素原样存成 PPM。
    // 截图"成功"但内容是黑的/错位的，光看日志看不出来，落盘才看得见。
    if let Ok(dir) = std::env::var("MOJIA_CAPTURE_DUMP") {
        static COUNTER: std::sync::atomic::AtomicUsize =
            std::sync::atomic::AtomicUsize::new(0);
        let index = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::path::Path::new(&dir).join(format!("capture-{index}.ppm"));
        let mut out = Vec::with_capacity(capture.pixels.len() / 4 * 3 + 32);
        out.extend_from_slice(
            format!("P6\n{} {}\n255\n", capture.width, capture.height).as_bytes(),
        );
        for pixel in capture.pixels.chunks_exact(4) {
            // ARGB8888（小端 B,G,R,A）
            out.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
        }
        let _ = std::fs::create_dir_all(dir);
        match std::fs::write(&path, &out) {
            Ok(()) => debug!(path = %path.display(), "截图已落盘"),
            Err(err) => warn!(%err, "截图落盘失败"),
        }
    }

    match result {
        Ok(Ok(())) => {
            // YInvert 位不置：我们的像素已经是"从上到下"的正常顺序
            frame.flags(zwlr_screencopy_frame_v1::Flags::empty());
            frame.ready((secs >> 32) as u32, secs as u32, nsecs);
            debug!(width = capture.width, height = capture.height, "截图完成");
            Ok(())
        }
        Ok(Err(err)) => Err(err),
        Err(err) => Err(format!("取 shm buffer 失败：{err}")),
    }
}
