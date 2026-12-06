//! 后端抽象。
//!
//! M0 只有 nested（winit）后端；M4 会加入 DRM/KMS 后端。
//! 上层代码只通过 [`BackendHandle`] 与后端交互（目前只有"请求重绘"），
//! 这样 `state` / `input` / `wm` 不需要知道具体后端类型。

pub mod drm;
pub mod winit;

/// 全后端只有一个 GLES 渲染器；函数签名里写全路径太长，这里给个短名字。
use smithay::backend::renderer::gles::GlesRenderer;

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

    /// 把**单个窗口**渲染并读回成 ARGB8888 像素（缩略图用）。
    ///
    /// 和 `capture_region` 的区别：只画这个窗口自己的元素树，别的窗口、Shell 组件
    /// （Dock/面板/预览浮层）都不进图。给 Dock 悬停预览和 Alt-Tab 用。
    fn capture_window(
        &self,
        state: &mut crate::state::Mojia,
        window: &smithay::desktop::Window,
        target: (i32, i32),
    ) -> Result<CaptureFrame, String>;

    /// 把**光标图像**渲染并读回成像素（cursor session 用）。
    fn capture_cursor(
        &self,
        state: &mut crate::state::Mojia,
        size: (i32, i32),
    ) -> Result<CaptureFrame, String>;

    /// 把**单个窗口**渲染进客户端给的 dmabuf（`ext-image-copy-capture` 用）。
    fn capture_window_to_dmabuf(
        &self,
        state: &mut crate::state::Mojia,
        window: &smithay::desktop::Window,
        dmabuf: &Dmabuf,
    ) -> Result<(), String>;

    /// 把输出上的某个区域渲染并读回成 ARGB8888 像素（截图用）。
    ///
    /// 返回 `(像素, 宽, 高, 行跨度)`。注意：**不能**直接读窗口后端的主帧缓冲，
    /// 那个只在渲染某一帧的过程中有效；这里渲染到离屏纹理再读回。
    ///
    /// `include_cursor`：`wlr-screencopy` 的 `overlay_cursor` 位。`grim` 默认不带，
    /// GNOME 的截图也不带 —— 截出来的图里有个冻住的光标是"这张图过期了"的错觉。
    ///
    /// `output`：截哪块屏（多输出时**必须**按名字挑，不能默认第一块）；
    /// `region` 是**这块输出内部的逻辑坐标**（`wlr-screencopy` 的语义就是这样）。
    fn capture_region(
        &self,
        state: &mut crate::state::Mojia,
        output: &smithay::output::Output,
        region: smithay::utils::Rectangle<i32, smithay::utils::Logical>,
        include_cursor: bool,
    ) -> Result<CaptureFrame, String>;

    /// 把区域直接渲染进客户端给的 dmabuf（省掉"读回 + memcpy"）。
    fn capture_region_to_dmabuf(
        &self,
        state: &mut crate::state::Mojia,
        output: &smithay::output::Output,
        region: smithay::utils::Rectangle<i32, smithay::utils::Logical>,
        dmabuf: &Dmabuf,
    ) -> Result<(), String>;

    /// 用户方向 ↔ 后端内部方向 的换算。
    ///
    /// **为什么需要**：DRM 后端必须让输出带一个"翻转"（GL 帧缓冲原点在左下，
    /// KMS 是自顶向下，见 docs/22 §56），也就是用户看到"正常"时，`Output` 上
    /// 挂的是 `Flipped180`。但对**用户和 wl_output 客户端**来说那必须是 `Normal`
    /// —— 否则 `wlr-randr` 会显示 flipped180，用户一点"正常"屏幕就倒过来。
    ///
    /// 所以约定：`OutputChange.transform` 与 `wl_output` 事件里都是**用户方向**，
    /// 由后端在真正落地时换算。这个映射是**自反的**（翻转两次等于没翻），
    /// 所以同一个函数两个方向都用。
    fn compensate_transform(&self, transform: smithay::utils::Transform) -> smithay::utils::Transform;

    /// 还有没有未完成的页翻转（诊断用：一直 true = vblank 没回来，画面已经卡住）
    fn pending_flip(&self) -> bool;

    /// 显示器电源（DPMS）。`on = false` 就是熄屏。
    ///
    /// DRM 后端写 connector 的 `DPMS` 属性（真关背光/信号）；嵌套后端做不到，
    /// 只能靠 scene 画黑（`state.screen_off` 让场景不画东西）。
    fn set_dpms(&self, state: &mut crate::state::Mojia, on: bool);

    /// 应用一批输出配置改动（分辨率/刷新率/位置/变换/缩放/开关）。
    ///
    /// 能改到什么程度是后端的责任：DRM 能真的重新 modeset（`DrmSurface::use_mode`），
    /// 嵌套后端只能改逻辑参数（分辨率由宿主窗口决定）。
    fn apply_output_changes(
        &self,
        state: &mut crate::state::Mojia,
        changes: &[OutputChange],
    ) -> Result<(), String>;
}

/// 一条输出配置改动（来自 `wlr-output-management`，之后也来自设置中心）。
///
/// `mode: None` 表示"关掉这个输出"；其余字段 `None` 表示"保持不变"。
#[derive(Debug, Clone)]
pub struct OutputChange {
    /// 输出名（`Output::name()`，例如 `mojia-drm-HDMI-A-1`）
    pub output_name: String,
    pub enabled: bool,
    pub mode: Option<smithay::output::Mode>,
    pub position: Option<(i32, i32)>,
    pub transform: Option<smithay::utils::Transform>,
    pub scale: Option<f64>,
}

/// 和 `Flipped180` 复合：等价于"在翻转集里把旋转再加 180°"。
///
/// | 用户方向 | 内部方向 |
/// |---|---|
/// | `Normal` | `Flipped180` |
/// | `_90` | `Flipped270` |
/// | `_180` | `Flipped` |
/// | `_270` | `Flipped90` |
///
/// 带翻转的用户方向（`wlr-randr` 能设镜像）再翻一次就等于纯旋转，见下半张表。
/// 这个函数是**自反的**：`f(f(x)) == x`，所以报告方向和落地方向都能用它。
pub fn flip_compose(transform: smithay::utils::Transform) -> smithay::utils::Transform {
    use smithay::utils::Transform;
    match transform {
        Transform::Normal => Transform::Flipped180,
        Transform::_90 => Transform::Flipped270,
        Transform::_180 => Transform::Flipped,
        Transform::_270 => Transform::Flipped90,
        Transform::Flipped => Transform::_180,
        Transform::Flipped90 => Transform::_270,
        Transform::Flipped180 => Transform::Normal,
        Transform::Flipped270 => Transform::_90,
    }
}

impl crate::state::Mojia {
    /// 校验一批改动（`test` 请求用：**只检查、不落地**）。
    pub fn validate_output_changes(&mut self, changes: &[OutputChange]) -> Result<(), String> {
        if changes.is_empty() {
            return Err("这份配置里没有任何输出".into());
        }
        // 关掉最后一个输出 = 黑屏且无法用键盘救回来（敲 wlr-randr 的客户端就在
        // 那块屏上）。这里直接拒绝，而不是让用户重启。
        let total = self.space.outputs().count();
        let off = changes.iter().filter(|change| !change.enabled).count();
        if off >= total {
            return Err("不能关掉最后一个输出（这会黑屏且无法用键盘恢复）".to_string());
        }
        // 模式必须真的存在：客户端可能拿一个不属于这个头的 Mode 塞过来
        for change in changes {
            let Some(output) = self
                .space
                .outputs()
                .find(|output| output.name() == change.output_name)
                .cloned()
            else {
                return Err(format!("没有这个输出：{}", change.output_name));
            };
            if let Some(mode) = change.mode {
                if mode.size.w <= 0 || mode.size.h <= 0 {
                    return Err(format!("模式尺寸非法：{}x{}", mode.size.w, mode.size.h));
                }
                let known = output.modes().iter().any(|item| item.size == mode.size);
                if !known {
                    return Err(format!(
                        "{} 没有 {}x{} 这个模式",
                        change.output_name, mode.size.w, mode.size.h
                    ));
                }
            }
            if let Some(scale) = change.scale {
                if !(scale.is_finite() && scale > 0.0) {
                    return Err(format!("缩放非法：{scale}"));
                }
            }
        }
        Ok(())
    }

    /// 真正应用一批改动。
    pub fn apply_output_changes(&mut self, changes: &[OutputChange]) -> Result<(), String> {
        self.validate_output_changes(changes)?;
        let Some(backend) = self.backend.clone() else {
            return Err("没有后端（还没初始化）".into());
        };
        backend.apply_output_changes(self, changes)
    }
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

/// 快照 / 截图用哪条绘制路径。
///
/// `Manual` 自己按顺序画；`DamageTracker` 走和真实屏幕完全相同的 `render_output`。
/// 两张一比对就知道"屏幕真正画出来的"和"我们以为画出来的"是否一致
/// （见 `scripts/render-order-check.sh`）。
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum SnapshotMode {
    Manual,
    DamageTracker,
}

/// 把整个输出（含光标、夜灯）画进一块离屏纹理。
///
/// 快照和截图共用这一条路径 —— 它比 `OutputDamageTracker` 更可控：不依赖
/// "元素自上次提交以来的脏区"（新建的 tracker 会认为内存缓冲"没有脏区"，
/// 于是什么都不画，踩过）。
///
/// 调用方负责保证 EGL context 当前（DRM 要先 `make_current_with_surface`）。
pub(crate) fn render_scene_into_texture(
    renderer: &mut GlesRenderer,
    state: &mut crate::state::Mojia,
    output: &smithay::output::Output,
    size: (i32, i32),
    mode: SnapshotMode,
    draw_cursor: bool,
) -> Result<smithay::backend::renderer::gles::GlesTexture, String> {
    use smithay::{
        backend::{
            allocator::Fourcc,
            renderer::{
                element::AsRenderElements, gles::GlesTexture, Bind, Offscreen,
            },
        },
        utils::{Buffer, Rectangle, Scale, Size},
    };

    const CLEAR: [f32; 4] = [0.055, 0.059, 0.078, 1.0];

    let output_geo = state
        .space
        .output_geometry(output)
        .ok_or_else(|| "输出没有几何".to_string())?;
    let scale = Scale::from(output.current_scale().fractional_scale().max(1.0));
    let now = std::time::Instant::now();

    let cursor_pos = state
        .seat
        .get_pointer()
        .map(|pointer| pointer.current_location())
        .unwrap_or_default();
    let cursor_location =
        (cursor_pos.to_physical(scale) - state.pointer_element.hotspot().to_f64()).to_i32_round();

    let mut custom: Vec<crate::draws::CustomRenderElements<GlesRenderer>> = Vec::new();
    // 光标画不画由调用方定：`wlr-screencopy` 的 `overlay_cursor`、以及
    // `ext-image-copy-capture`（光标走**单独的 cursor session**，不该烤进帧里）。
    if draw_cursor {
        custom.extend(state.pointer_element.render_elements(
            renderer,
            cursor_location,
            scale,
            1.0,
        ));
    }

    let elements = crate::scene::scene_elements(
        renderer,
        output,
        output_geo,
        scale,
        state,
        |window| state.window_transform(window, now),
        custom,
    );

    let mut texture = <GlesRenderer as Offscreen<GlesTexture>>::create_buffer(
        renderer,
        Fourcc::Abgr8888,
        Size::<i32, Buffer>::from(size),
    )
    .map_err(|err| format!("创建离屏纹理失败：{err}"))?;

    if mode == SnapshotMode::DamageTracker {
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
                smithay::backend::renderer::Color32F::new(CLEAR[0], CLEAR[1], CLEAR[2], CLEAR[3]),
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
        let physical_size = Size::<i32, smithay::utils::Physical>::from(size);
        let mut frame = renderer
            .render(&mut framebuffer, physical_size, transform)
            .map_err(|err| format!("创建帧失败：{err}"))?;
        frame
            .clear(
                smithay::backend::renderer::Color32F::new(CLEAR[0], CLEAR[1], CLEAR[2], CLEAR[3]),
                &[Rectangle::from_size(physical_size)],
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

    Ok(texture)
}

/// 把纹理里的一块区域读回成"左上角是第一行"的 ARGB8888。
///
/// **y 要从底边量**：GL 纹理原点在左下，`copy_texture` 也按纹理坐标（自下而上）
/// 解释区域；只按"从上往下"的 y 去取，会取到画面另一头（踩过：窗口缩略图拿到的
/// 是一块空背景 + 一条边框线）。
fn read_texture_region(
    renderer: &mut GlesRenderer,
    texture: &smithay::backend::renderer::gles::GlesTexture,
    size: (i32, i32),
    region: smithay::utils::Rectangle<i32, smithay::utils::Logical>,
    scale: smithay::utils::Scale<f64>,
) -> Result<CaptureFrame, String> {
    use smithay::{
        backend::{allocator::Fourcc, renderer::ExportMem},
        utils::{Buffer, Rectangle},
    };

    let width_px = ((f64::from(region.size.w)) * scale.x).round().max(1.0) as i32;
    let height_px = ((f64::from(region.size.h)) * scale.y).round().max(1.0) as i32;
    let x_px = (f64::from(region.loc.x) * scale.x).round() as i32;
    let y_top = (f64::from(region.loc.y) * scale.y).round() as i32;
    let y_px = size.1 - (y_top + height_px);

    let physical = Rectangle::<i32, Buffer>::new(
        (x_px, y_px).into(),
        (width_px, height_px).into(),
    );
    let mapping = renderer
        .copy_texture(texture, physical, Fourcc::Argb8888)
        .map_err(|err| format!("读回像素失败：{err}"))?;
    let source = renderer
        .map_texture(&mapping)
        .map_err(|err| format!("映射像素失败：{err}"))?;

    let row_bytes = (physical.size.w as usize) * 4;
    let height = physical.size.h as usize;
    let mut pixels = vec![0u8; row_bytes * height];
    for y in 0..height {
        let src_row = height - 1 - y;
        let start = src_row * row_bytes;
        if start + row_bytes > source.len() {
            break;
        }
        let dst = y * row_bytes;
        pixels[dst..dst + row_bytes].copy_from_slice(&source[start..start + row_bytes]);
    }

    Ok(CaptureFrame {
        stride: physical.size.w * 4,
        width: physical.size.w,
        height: physical.size.h,
        pixels,
    })
}

/// 渲染整个输出的某个逻辑区域并读回成像素（`wlr-screencopy` 用）。
pub(crate) fn capture_region_frame(
    renderer: &mut GlesRenderer,
    state: &mut crate::state::Mojia,
    output: &smithay::output::Output,
    size: (i32, i32),
    region: smithay::utils::Rectangle<i32, smithay::utils::Logical>,
    draw_cursor: bool,
) -> Result<CaptureFrame, String> {
    let texture = render_scene_into_texture(
        renderer,
        state,
        output,
        size,
        SnapshotMode::Manual,
        draw_cursor,
    )?;
    let scale = smithay::utils::Scale::from(output.current_scale().fractional_scale().max(1.0));
    read_texture_region(renderer, &texture, size, region, scale)
}

/// 把**单个窗口**（不含其它窗口和 Shell 组件）画进一块离屏纹理。
///
/// 这是 Dock 悬停缩略图 / Alt-Tab 预览该用的路径：`wlr-screencopy` 只能截
/// "屏幕上的某块区域"，那块区域里有什么（遮挡它的窗口、Dock、预览浮层自己）
/// 就会原样带进去。
fn render_window_into_texture(
    renderer: &mut GlesRenderer,
    state: &mut crate::state::Mojia,
    window: &smithay::desktop::Window,
    target: (i32, i32),
) -> Result<smithay::backend::renderer::gles::GlesTexture, String> {
    use smithay::{
        backend::{
            allocator::Fourcc,
            renderer::{element::RenderElement, gles::GlesTexture, Bind, Offscreen},
        },
        utils::{Buffer, Physical, Rectangle, Scale, Size, Transform},
    };

    const CLEAR: [f32; 4] = [0.055, 0.059, 0.078, 1.0];
    let scale = Scale::from(1.0);
    let size = (target.0.max(1), target.1.max(1));

    let elements = crate::scene::window_thumbnail_elements(renderer, state, window, size, scale);
    if elements.is_empty() {
        return Err("窗口还没有可渲染的内容".into());
    }

    let mut texture = <GlesRenderer as Offscreen<GlesTexture>>::create_buffer(
        renderer,
        Fourcc::Abgr8888,
        Size::<i32, Buffer>::from(size),
    )
    .map_err(|err| format!("创建离屏纹理失败：{err}"))?;

    {
        use smithay::backend::renderer::{element::Element, Frame, Renderer};
        let physical_size = Size::<i32, Physical>::from(size);
        let mut framebuffer = renderer
            .bind(&mut texture)
            .map_err(|err| format!("绑定离屏纹理失败：{err}"))?;
        // 和整屏渲染用同一个变换：GL 帧缓冲原点在左下，Flipped180 抵消它，
        // 读回时再翻一次行；写进 dmabuf 时也按同一套约定（客户端拿到的是正像）。
        let mut frame = renderer
            .render(&mut framebuffer, physical_size, Transform::Flipped180)
            .map_err(|err| format!("创建帧失败：{err}"))?;
        frame
            .clear(
                smithay::backend::renderer::Color32F::new(CLEAR[0], CLEAR[1], CLEAR[2], CLEAR[3]),
                &[Rectangle::from_size(physical_size)],
            )
            .map_err(|err| format!("清屏失败：{err}"))?;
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
        frame
            .finish()
            .map_err(|err| format!("提交帧失败：{err}"))?
            .wait()
            .map_err(|err| format!("等待渲染完成失败：{err}"))?;
    }

    Ok(texture)
}

/// 渲染**单个窗口**并读回成像素（shm 路径）。
pub(crate) fn capture_window_frame(
    renderer: &mut GlesRenderer,
    state: &mut crate::state::Mojia,
    window: &smithay::desktop::Window,
    target: (i32, i32),
) -> Result<CaptureFrame, String> {
    use smithay::utils::{Logical, Scale, Size};

    let texture = render_window_into_texture(renderer, state, window, target)?;
    let size = (target.0.max(1), target.1.max(1));
    let region = smithay::utils::Rectangle::<i32, Logical>::from_size(Size::from(size));
    read_texture_region(renderer, &texture, size, region, Scale::from(1.0))
}

/// 渲染**光标图像**并读回成像素（`ext-image-copy-capture` 的 cursor session 用）。
///
/// 背景清成全透明：光标图像是带 alpha 的贴图，客户端会把它叠在自己画的光标上。
pub(crate) fn capture_cursor_frame(
    renderer: &mut GlesRenderer,
    state: &mut crate::state::Mojia,
    size: (i32, i32),
) -> Result<CaptureFrame, String> {
    use smithay::{
        backend::{
            allocator::Fourcc,
            renderer::{
                element::{AsRenderElements, Element, RenderElement},
                gles::GlesTexture,
                Bind, Frame, Offscreen, Renderer,
            },
        },
        utils::{Buffer, Logical, Physical, Point, Rectangle, Scale, Size, Transform},
    };

    let scale = Scale::from(1.0);
    let size = (size.0.max(1), size.1.max(1));
    let elements: Vec<crate::draws::CustomRenderElements<GlesRenderer>> = state
        .pointer_element
        .render_elements(renderer, Point::<i32, Physical>::from((0, 0)), scale, 1.0);
    if elements.is_empty() {
        return Err("光标没有图像（主题没加载？）".into());
    }

    let mut texture = <GlesRenderer as Offscreen<GlesTexture>>::create_buffer(
        renderer,
        Fourcc::Abgr8888,
        Size::<i32, Buffer>::from(size),
    )
    .map_err(|err| format!("创建离屏纹理失败：{err}"))?;

    {
        let physical_size = Size::<i32, Physical>::from(size);
        let mut framebuffer = renderer
            .bind(&mut texture)
            .map_err(|err| format!("绑定离屏纹理失败：{err}"))?;
        let mut frame = renderer
            .render(&mut framebuffer, physical_size, Transform::Normal)
            .map_err(|err| format!("创建帧失败：{err}"))?;
        // 全透明：光标图像是贴图，不能有底色
        frame
            .clear(
                smithay::backend::renderer::Color32F::new(0.0, 0.0, 0.0, 0.0),
                &[Rectangle::from_size(physical_size)],
            )
            .map_err(|err| format!("清屏失败：{err}"))?;
        for element in elements.iter().rev() {
            let geometry = element.geometry(scale);
            if geometry.size.w <= 0 || geometry.size.h <= 0 {
                continue;
            }
            let damage = [Rectangle::from_size(geometry.size)];
            element
                .draw(&mut frame, element.src(), geometry, &damage, &[])
                .map_err(|err| format!("画光标失败：{err}"))?;
        }
        frame
            .finish()
            .map_err(|err| format!("提交帧失败：{err}"))?
            .wait()
            .map_err(|err| format!("等待渲染完成失败：{err}"))?;
    }

    let region = Rectangle::<i32, Logical>::from_size(Size::from(size));
    read_texture_region(renderer, &texture, size, region, scale)
}

/// 把一块纹理整张贴进客户端给的 dmabuf。
fn blit_texture_into_dmabuf(
    renderer: &mut GlesRenderer,
    texture: &smithay::backend::renderer::gles::GlesTexture,
    dmabuf: &Dmabuf,
) -> Result<(), String> {
    use smithay::{
        backend::{
            allocator::Buffer as _,
            renderer::{Bind, Frame, Renderer, Texture},
        },
        utils::{Buffer, Physical, Rectangle, Size, Transform},
    };

    // 目标尺寸用客户端缓冲自己的尺寸
    let dst_size = Size::<i32, Physical>::from((
        dmabuf.width() as i32,
        dmabuf.height() as i32,
    ));
    let mut target = dmabuf.clone();
    let mut framebuffer = renderer
        .bind(&mut target)
        .map_err(|err| format!("绑定 dmabuf 失败：{err}"))?;
    let mut frame = renderer
        .render(&mut framebuffer, dst_size, Transform::Normal)
        .map_err(|err| format!("创建帧失败：{err}"))?;
    let src = Rectangle::<f64, Buffer>::from_size(texture.size().to_f64());
    let dst = Rectangle::<i32, Physical>::from_size(dst_size);
    frame
        .render_texture_from_to(texture, src, dst, &[dst], &[], Transform::Normal, 1.0, None, &[])
        .map_err(|err| format!("把纹理画进 dmabuf 失败：{err}"))?;
    frame
        .finish()
        .map_err(|err| format!("提交帧失败：{err}"))?
        .wait()
        .map_err(|err| format!("等待渲染完成失败：{err}"))?;
    Ok(())
}

/// 渲染**单个窗口**并写进客户端给的 dmabuf（`ext-image-copy-capture` 的 dmabuf 路径）。
pub(crate) fn capture_window_into_dmabuf(
    renderer: &mut GlesRenderer,
    state: &mut crate::state::Mojia,
    window: &smithay::desktop::Window,
    dmabuf: &Dmabuf,
) -> Result<(), String> {
    use smithay::backend::allocator::Buffer as _;

    // 目标尺寸 = 客户端缓冲尺寸（协议要求二者一致）
    let target = (dmabuf.width() as i32, dmabuf.height() as i32);
    let texture = render_window_into_texture(renderer, state, window, target)?;
    blit_texture_into_dmabuf(renderer, &texture, dmabuf)
}

/// 把整个输出渲染进客户端给的 dmabuf（省掉"读回 + memcpy"）。
///
/// 做法是"先渲到离屏纹理，再把纹理整张贴进 dmabuf"：比直接往 dmabuf 上画多一次
/// 全屏 blit，但能复用同一条已验证的渲染路径（顺序、变换、光标都不会两处不一致）。
pub(crate) fn capture_into_dmabuf(
    renderer: &mut GlesRenderer,
    state: &mut crate::state::Mojia,
    output: &smithay::output::Output,
    size: (i32, i32),
    dmabuf: &Dmabuf,
) -> Result<(), String> {
    // 不画光标：`ext-image-copy-capture` 的光标走单独的 cursor session
    let texture = render_scene_into_texture(renderer, state, output, size, SnapshotMode::Manual, false)?;
    blit_texture_into_dmabuf(renderer, &texture, dmabuf)
}

/// 把整屏（含光标、夜灯）画进离屏纹理并写文件。
pub(crate) fn snapshot_frame(
    renderer: &mut GlesRenderer,
    state: &mut crate::state::Mojia,
    output: &smithay::output::Output,
    size: (i32, i32),
    path: &std::path::Path,
) -> Result<(), String> {
    render_snapshot(renderer, state, output, size, path, SnapshotMode::Manual)
}

pub(crate) fn render_snapshot(
    renderer: &mut GlesRenderer,
    state: &mut crate::state::Mojia,
    output: &smithay::output::Output,
    size: (i32, i32),
    path: &std::path::Path,
    mode: SnapshotMode,
) -> Result<(), String> {
    use smithay::{
        backend::{allocator::Fourcc, renderer::ExportMem},
        utils::{Buffer, Rectangle},
    };

    // 快照是给人看"屏幕现在长什么样"的，光标要画进去
    let texture = render_scene_into_texture(renderer, state, output, size, mode, true)?;

    let physical = Rectangle::<i32, Buffer>::new((0, 0).into(), size.into());
    let mapping = renderer
        .copy_texture(&texture, physical, Fourcc::Argb8888)
        .map_err(|err| format!("读回像素失败：{err}"))?;
    let source = renderer
        .map_texture(&mapping)
        .map_err(|err| format!("映射像素失败：{err}"))?;

    // 转成"左上角是第一行"（GL 纹理原点在左下）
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
///
/// 顺带把"dmabuf 该在哪块设备上分配、支持哪些格式/修饰符"记进 state ——
/// `ext-image-copy-capture` 要把这两样广播给客户端。
/// `init_dmabuf` 的返回值里"客户端该在哪分配 dmabuf"那一项
pub(crate) type CaptureDmabufTargets = Option<(u64, Vec<smithay::backend::allocator::Format>)>;

pub(crate) fn init_dmabuf(
    renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
    display_handle: &smithay::reexports::wayland_server::DisplayHandle,
) -> (
    smithay::wayland::dmabuf::DmabufState,
    smithay::wayland::dmabuf::DmabufGlobal,
    Option<smithay::wayland::dmabuf::DmabufFeedback>,
    CaptureDmabufTargets,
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
    // 客户端要按"同一块设备 + 同一批格式"分配 dmabuf
    let capture_targets = feedback.as_ref().and_then(|_| {
        let node = EGLDevice::device_for_display(renderer.egl_context().display())
            .and_then(|device| device.try_get_render_node())
            .ok()
            .flatten()?;
        // 我们能作为**渲染目标**的格式（带 modifier）
        let formats: Vec<_> = renderer
            .egl_context()
            .display()
            .dmabuf_render_formats()
            .iter()
            .cloned()
            .collect();
        Some((node.dev_id(), formats))
    });

    (dmabuf_state, global, feedback, capture_targets)
}

/// 一帧截图的像素数据
pub struct CaptureFrame {
    pub pixels: Vec<u8>,
    pub width: i32,
    pub height: i32,
    /// 行字节数
    pub stride: i32,
}
