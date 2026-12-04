//! 后端抽象。
//!
//! M0 只有 nested（winit）后端；M4 会加入 DRM/KMS 后端。
//! 上层代码只通过 [`BackendHandle`] 与后端交互（目前只有"请求重绘"），
//! 这样 `state` / `input` / `wm` 不需要知道具体后端类型。

pub mod drm;
pub mod winit;

use smithay::{
    backend::allocator::dmabuf::Dmabuf,
    wayland::dmabuf::ImportNotifier,
};

/// 后端句柄：上层只通过这些操作与后端交互，不关心后端类型。
pub trait BackendHandle {
    /// 请求一次重绘（下一帧）
    fn request_repaint(&self);

    /// 把客户端的 dmabuf 导入渲染器。结果通过 `notifier` 回给客户端。
    fn import_dmabuf(&self, dmabuf: &Dmabuf, notifier: ImportNotifier);

    /// 把输出上的某个区域渲染并读回成 ARGB8888 像素（截图用）。
    ///
    /// 返回 `(像素, 宽, 高, 行跨度)`。注意：**不能**直接读窗口后端的主帧缓冲，
    /// 那个只在渲染某一帧的过程中有效；这里渲染到离屏纹理再读回。
    fn capture_region(
        &self,
        state: &mut crate::state::Mojia,
        region: smithay::utils::Rectangle<i32, smithay::utils::Logical>,
    ) -> Result<CaptureFrame, String>;

    /// 把区域直接渲染进客户端给的 dmabuf（省掉"读回 + memcpy"）。
    fn capture_region_to_dmabuf(
        &self,
        state: &mut crate::state::Mojia,
        region: smithay::utils::Rectangle<i32, smithay::utils::Logical>,
        dmabuf: &Dmabuf,
    ) -> Result<(), String>;
}


// ===========================================================================
// 帧快照（`MOJIA_SNAPSHOT=<目录>`）
// ===========================================================================
//
// 为什么要有它：调 DRM 那几轮，我只能听"屏幕上下颠倒了""光标还在下面"这种描述，
// 结果在**一张过期画面上**连改了两轮参数（docs/22 §56.1）。有了快照，我把"这一帧
// 应该显示什么"直接写成文件，自己看——不用再让用户当人肉截图工具。
//
// 输出 PPM（P6）：零依赖，`python3 -c` 或 ImageMagick 都能转 PNG。

/// 在哪几帧抓快照。挑几个点：桌面刚起来、Shell 画好、交互之后。
const SNAPSHOT_FRAMES: [u64; 5] = [90, 150, 300, 600, 1200];

/// 这一帧要不要抓快照？要的话返回落盘路径。
/// 连续抓帧（`MOJIA_SNAPSHOT_EVERY=<间隔帧数>`）：环形覆盖 `snap-0..3.ppm`。
///
/// 为什么要有它：只在固定帧号抓，抓到的都是"用户还没动鼠标"的空桌面。
/// 环形缓冲意味着**任何时刻崩/退出，盘上留的都是最近几秒**。
fn snapshot_ring(frame: u64) -> Option<std::path::PathBuf> {
    let every: u64 = std::env::var("MOJIA_SNAPSHOT_EVERY").ok()?.trim().parse().ok()?;
    if every == 0 || !frame.is_multiple_of(every) {
        return None;
    }
    let dir = std::env::var_os("MOJIA_SNAPSHOT")?;
    let slot = (frame / every) % 4;
    Some(std::path::PathBuf::from(dir).join(format!("snap-{slot}.ppm")))
}

/// 启动时报告一次快照设置（"为什么没有快照"这类问题一眼可查）
pub(crate) fn log_snapshot_config() {
    tracing::info!(
        dir = ?std::env::var_os("MOJIA_SNAPSHOT"),
        every = ?std::env::var("MOJIA_SNAPSHOT_EVERY").ok(),
        frames = ?std::env::var("MOJIA_SNAPSHOT_FRAMES").ok(),
        "快照设置"
    );
}

pub(crate) fn snapshot_path(frame: u64) -> Option<std::path::PathBuf> {
    if let Some(path) = snapshot_ring(frame) {
        return Some(path);
    }
    // `MOJIA_SNAPSHOT_FRAMES=3,5,8` 可以改抓哪几帧：nested 后端只在脏的时候渲染，
    // 帧号涨得很慢，默认那几帧可能永远等不到。
    let wanted = match std::env::var("MOJIA_SNAPSHOT_FRAMES") {
        Ok(spec) => spec
            .split(',')
            .filter_map(|part| part.trim().parse::<u64>().ok())
            .collect::<Vec<u64>>(),
        Err(_) => SNAPSHOT_FRAMES.to_vec(),
    };
    if !wanted.contains(&frame) {
        return None;
    }
    let dir = std::env::var_os("MOJIA_SNAPSHOT")?;
    Some(std::path::PathBuf::from(dir).join(format!("frame-{frame}.ppm")))
}

/// 把整屏（含光标、夜灯）画进离屏纹理并写文件。
///
/// 和正常渲染走**同一套元素列表**，所以看到的就是屏幕上的样子。
/// 调用方负责保证 EGL context 当前（DRM 要先 `make_current_with_surface`）。
pub(crate) fn snapshot_frame(
    renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
    state: &mut crate::state::Mojia,
    output: &smithay::output::Output,
    size: (i32, i32),
    path: &std::path::Path,
) -> Result<(), String> {
    render_snapshot(renderer, state, output, size, path, SnapshotMode::Manual)
}

/// 快照用哪条绘制路径。
///
/// `Manual` 自己按顺序画；`DamageTracker` 走和真实屏幕完全相同的 `render_output`。
/// 两张一比对就知道"屏幕真正画出来的"和"我们以为画出来的"是否一致
/// （见 `scripts/render-order-check.sh`）。
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum SnapshotMode {
    Manual,
    DamageTracker,
}

pub(crate) fn render_snapshot(
    renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
    state: &mut crate::state::Mojia,
    output: &smithay::output::Output,
    size: (i32, i32),
    path: &std::path::Path,
    mode: SnapshotMode,
) -> Result<(), String> {
    use smithay::{
        backend::{
            allocator::Fourcc,
            renderer::{
                element::AsRenderElements, gles::GlesTexture, Bind, ExportMem, Offscreen,
            },
        },
        utils::{Buffer, Rectangle, Scale, Size},
    };

    let output_geo = state
        .space
        .output_geometry(output)
        .ok_or_else(|| "输出没有几何".to_string())?;
    let scale = Scale::from(1.0);
    let now = std::time::Instant::now();

    let cursor_pos = state
        .seat
        .get_pointer()
        .map(|pointer| pointer.current_location())
        .unwrap_or_default();
    let cursor_location =
        (cursor_pos.to_physical(scale) - state.pointer_element.hotspot().to_f64()).to_i32_round();

    let mut custom: Vec<crate::draws::CustomRenderElements<
        smithay::backend::renderer::gles::GlesRenderer,
    >> = Vec::new();
    custom.extend(state.pointer_element.render_elements(
        renderer,
        cursor_location,
        scale,
        1.0,
    ));

    let elements = crate::scene::scene_elements(
        renderer,
        output,
        output_geo,
        scale,
        state,
        |window| state.window_transform(window, now),
        custom,
    );

    let mut texture = <smithay::backend::renderer::gles::GlesRenderer as Offscreen<
        GlesTexture,
    >>::create_buffer(renderer, Fourcc::Abgr8888, Size::<i32, Buffer>::from(size))
    .map_err(|err| format!("创建离屏纹理失败：{err}"))?;

    if mode == SnapshotMode::DamageTracker {
        use smithay::backend::renderer::Bind;
        let mut framebuffer = renderer
            .bind(&mut texture)
            .map_err(|err| format!("绑定离屏纹理失败：{err}"))?;
        let mut tracker =
            smithay::backend::renderer::damage::OutputDamageTracker::from_output(output);
        tracker
            .render_output(
                renderer,
                &mut framebuffer,
                0,
                &elements,
                smithay::backend::renderer::Color32F::new(0.055, 0.059, 0.078, 1.0),
            )
            .map_err(|err| format!("渲染到离屏纹理失败：{err}"))?;
    } else {
        use smithay::backend::renderer::{
            element::{Element, RenderElement},
            Frame, Renderer,
        };

        let transform = output.current_transform().invert();
        let mut framebuffer = renderer
            .bind(&mut texture)
            .map_err(|err| format!("绑定离屏纹理失败：{err}"))?;
        let logical_size = Size::<i32, smithay::utils::Physical>::from(size);
        let mut frame = renderer
            .render(&mut framebuffer, logical_size, transform)
            .map_err(|err| format!("创建帧失败：{err}"))?;
        frame
            .clear(
                smithay::backend::renderer::Color32F::new(0.055, 0.059, 0.078, 1.0),
                &[Rectangle::from_size(logical_size)],
            )
            .map_err(|err| format!("清屏失败：{err}"))?;
        // `scene_elements` 返回前到后，手写绘制得从后往前画
        for element in elements.iter().rev() {
            let geometry = element.geometry(scale);
            if geometry.size.w <= 0 || geometry.size.h <= 0 {
                continue;
            }
            let damage = [Rectangle::from_size(geometry.size)];
            element
                .draw(&mut frame, element.src(), geometry, &damage, &[])
                .map_err(|err| format!("画元素失败：{err}"))?;
        }
        // 等 GPU 画完再读回，否则可能读到没画完的纹理
        frame
            .finish()
            .map_err(|err| format!("提交帧失败：{err}"))?
            .wait()
            .map_err(|err| format!("等待渲染完成失败：{err}"))?;
    }

    let physical = Rectangle::<i32, Buffer>::new((0, 0).into(), size.into());
    let mapping = renderer
        .copy_texture(&texture, physical, Fourcc::Argb8888)
        .map_err(|err| format!("读回像素失败：{err}"))?;
    let source = renderer
        .map_texture(&mapping)
        .map_err(|err| format!("映射像素失败：{err}"))?;

    // 转成"左上角是第一行"（GL 纹理原点在左下，和截图同一个坑）
    let width = physical.size.w as usize;
    let height = physical.size.h as usize;
    let row_bytes = width * 4;
    let mut out = Vec::with_capacity(row_bytes * height / 3 + 32);
    out.extend_from_slice(format!("P6\n{width} {height}\n255\n").as_bytes());
    for y in 0..height {
        let start = (height - 1 - y) * row_bytes;
        if start + row_bytes > source.len() {
            break;
        }
        for pixel in source[start..start + row_bytes].chunks_exact(4) {
            out.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
        }
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(path, &out).map_err(|err| format!("写文件失败：{err}"))?;
    Ok(())
}

/// 注册 linux-dmabuf 全局（winit 与 DRM 后端共用）。
pub(crate) fn init_dmabuf(
    renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
    display_handle: &smithay::reexports::wayland_server::DisplayHandle,
) -> (
    smithay::wayland::dmabuf::DmabufState,
    smithay::wayland::dmabuf::DmabufGlobal,
    Option<smithay::wayland::dmabuf::DmabufFeedback>,
) {
    use smithay::{
        backend::egl::EGLDevice,
        backend::renderer::ImportDma,
        wayland::dmabuf::{DmabufFeedbackBuilder, DmabufState},
    };
    use tracing::warn;

    let feedback = EGLDevice::device_for_display(renderer.egl_context().display())
        .and_then(|device| device.try_get_render_node())
        .map_err(|err| warn!(?err, "无法获取 EGL 渲染节点，dmabuf 退回 v3"))
        .ok()
        .flatten()
        .and_then(|node| {
            let formats = renderer.dmabuf_formats();
            DmabufFeedbackBuilder::new(node.dev_id(), formats)
                .build()
                .map_err(|err| warn!(?err, "构建 dmabuf feedback 失败，退回 v3"))
                .ok()
        });

    let mut dmabuf_state = DmabufState::new();
    let global = match feedback.clone() {
        Some(feedback) => dmabuf_state
            .create_global_with_default_feedback::<crate::state::Mojia>(display_handle, &feedback),
        None => dmabuf_state
            .create_global::<crate::state::Mojia>(display_handle, renderer.dmabuf_formats()),
    };
    (dmabuf_state, global, feedback)
}

/// 一帧截图的像素数据
pub struct CaptureFrame {
    pub pixels: Vec<u8>,
    pub width: i32,
    pub height: i32,
    /// 行字节数
    pub stride: i32,
}
