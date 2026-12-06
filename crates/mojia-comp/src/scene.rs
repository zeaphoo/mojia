//! 自定义场景渲染。
//!
//! 之前我们用 `smithay::desktop::space::render_output` 一把梭——它把整屏交给 Space。
//! 但只要想做**每窗口变换**（缩略图、尺寸动画、打开动画），就必须自己做：
//!
//! 1. 按 z 序自己拼元素列表（背景层 → 窗口 → top/overlay 层 → 光标等自定义元素）
//! 2. 对需要变换的窗口，把它的元素包进 `RescaleRenderElement`（以窗口中心为原点缩放）
//! 3. 交给 `OutputDamageTracker::render_output` 做 damage 跟踪
//!
//! 这样做的好处是"窗口只是一组元素"，后面 Overview 的缩略图、
//! Dock 悬停预览都可以复用同一条路径。

use smithay::{
    backend::renderer::{
        element::{
            utils::RescaleRenderElement,
            AsRenderElements,
            surface::render_elements_from_surface_tree,
        },
        gles::GlesRenderer,
        ImportAll, ImportMem,
    },
    desktop::{layer_map_for_output, Window},
    output::Output,
    utils::{Point, Scale},
    wayland::shell::wlr_layer::Layer as WlrLayer,
};
use tracing::trace;

use crate::draws::CustomRenderElements;

smithay::backend::renderer::element::render_elements! {
    /// 一个输出上要画的全部元素
    pub SceneElement<R> where R: ImportAll + ImportMem;
    /// 不缩放（普通窗口、layer surface）
    Surface=smithay::backend::renderer::element::surface::WaylandSurfaceRenderElement<R>,
    /// 缩放后的窗口（打开动画 / 尺寸动画 / 缩略图）
    Scaled=RescaleRenderElement<smithay::backend::renderer::element::surface::WaylandSurfaceRenderElement<R>>,
    /// 只平移不缩放的窗口（1.0 倍时要单独处理，缩放公式会除零）
    Moved=smithay::backend::renderer::element::utils::RelocateRenderElement<
        smithay::backend::renderer::element::surface::WaylandSurfaceRenderElement<R>,
    >,
    /// 光标、吸附预览等
    Custom=CustomRenderElements<R>,
    /// 夜灯：整屏半透明暖色（近似，见 `mojia_wm::night_light`）
    Tint=smithay::backend::renderer::element::solid::SolidColorRenderElement,
}

/// 一个窗口在场景里的变换：画到哪个矩形（逻辑坐标，输出内）。
///
/// `None` = 用窗口自己的几何原样画。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowTransform {
    pub target: Option<mojia_geom::Rect>,
}

impl WindowTransform {
    pub const IDENTITY: WindowTransform = WindowTransform { target: None };

    pub fn to_rect(rect: mojia_geom::Rect) -> Self {
        WindowTransform { target: Some(rect) }
    }
}


/// 渲染**单个窗口**（含 X11 服务端装饰），返回它的渲染元素。
///
/// 抽出来是为了两件事共用同一条代码路径：
/// 1. 正常场景（`scene_elements` 的第 2 步）；
/// 2. 窗口缩略图（`window_thumbnail_elements`）—— 缩略图**只该有那个窗口自己**，
///    不能把别的窗口、Shell 组件（Dock、面板、悬浮预览）一起截进去。
fn render_window_elements(
    renderer: &mut GlesRenderer,
    components: &crate::state::Mojia,
    window: &Window,
    location: smithay::utils::Point<i32, smithay::utils::Logical>,
    client: (i32, i32),
    window_transform: WindowTransform,
    scale: Scale<f64>,
) -> Vec<SceneElement<GlesRenderer>> {
    let mut elements: Vec<SceneElement<GlesRenderer>> = Vec::new();
    // `location` 是**可见窗口矩形**（xdg 的 window geometry）的左上角。
    //
    // 而 `Window::render_elements()` 画的是 **surface 缓冲**的左上角：带客户端装饰的
    // 窗口（GTK 的阴影）缓冲比窗口几何大一圈，`geometry().loc` 就是这个偏移。
    // 以前两者混用，于是窗口在屏幕上整体偏了 `geometry().loc`（4K 上 ~60px）：
    // 吸附到左半屏时左边留一条缝、右边被裁掉一块；缩略图也会带进阴影带。
    let geometry = window.geometry();
    let buffer_loc = smithay::utils::Point::<i32, smithay::utils::Logical>::from((
        location.x - geometry.loc.x,
        location.y - geometry.loc.y,
    ));
    let actual = mojia_geom::Rect::new(location.x, location.y, client.0, client.1);

    // X11 窗口的服务端装饰：先画标题栏，再画窗口本身
    if crate::decorations::needs_decoration(components, window) {
        let header_client = actual;
        // 这个函数拿到的 `location` 已经是相对输出原点的坐标，所以不再减 origin
        let header_loc = crate::convert::point_from_mj(
            crate::decorations::X11Frame::header_rect(header_client).loc(),
        );
        let header_loc = header_loc.to_physical_precise_round(scale);
        let entry = components.id_of(window).and_then(|id| components.entry(id));
        let title = entry.as_ref().map(|entry| entry.title.clone()).unwrap_or_default();
        let maximized = entry
            .as_ref()
            .map(|entry| {
                entry.managed.kind
                    == mojia_wm::WindowKind::Snapped(mojia_wm::SnapZone::Maximized)
            })
            .unwrap_or(false);
        let mut frame = crate::decorations::X11Frame::of(window);
        let (solids, memory) =
            frame.render(renderer, (actual.w, actual.h), &title, maximized, header_loc, scale);

        // 文字/图标先压进去、纯色块后压：这个列表的绘制顺序与压入顺序相反
        // （实测背景压在按钮之上就会把按钮盖住，反着来才对）
        elements.extend(
            memory
                .into_iter()
                .map(|element| SceneElement::Custom(CustomRenderElements::Memory(element))),
        );
        elements.extend(
            solids
                .into_iter()
                .map(|element| SceneElement::Custom(CustomRenderElements::Solid(element))),
        );
    }

    let target = window_transform.target.filter(|target| *target != actual);

    match target {
        None => {
            let rendered: Vec<_> = window.render_elements(
                renderer,
                buffer_loc.to_physical_precise_round(scale),
                scale,
                1.0,
            );
            // "窗口在 space 里但屏幕上看不见"时，这一条能一眼分辨是
            // 位置不对、尺寸是 0，还是客户端根本没提交 buffer（elements=0）。
            tracing::debug!(
                ?location,
                w = actual.w,
                h = actual.h,
                elements = rendered.len(),
                "渲染窗口"
            );
            elements.extend(rendered.into_iter().map(SceneElement::Surface));
        }
        Some(target) => {
            let factor = target.w as f64 / actual.w as f64;
            let actual_loc = Point::<i32, smithay::utils::Physical>::from((
                (actual.x as f64 * scale.x) as i32,
                (actual.y as f64 * scale.y) as i32,
            ));
            let target_loc = Point::<i32, smithay::utils::Physical>::from((
                (target.x as f64 * scale.x) as i32,
                (target.y as f64 * scale.y) as i32,
            ));

            let rendered: Vec<_> = window.render_elements(
                renderer,
                buffer_loc.to_physical_precise_round(scale),
                scale,
                1.0,
            );

            if (factor - 1.0).abs() < 0.001 {
                // 只平移
                elements.extend(rendered.into_iter().map(|element| {
                    SceneElement::Moved(
                        smithay::backend::renderer::element::utils::RelocateRenderElement::from_element(
                            element,
                            target_loc,
                            smithay::backend::renderer::element::utils::Relocate::Absolute,
                        ),
                    )
                }));
            } else {
                // 缩放：求一个原点 O 使得 loc' = target_loc
                //   target_loc = O + (actual_loc - O) * f
                //   O = (target_loc - actual_loc * f) / (1 - f)
                let origin = Point::<f64, smithay::utils::Physical>::from((
                    (target_loc.x as f64 - actual_loc.x as f64 * factor) / (1.0 - factor),
                    (target_loc.y as f64 - actual_loc.y as f64 * factor) / (1.0 - factor),
                ))
                .to_i32_round();

                trace!(factor, ?origin, ?target, "窗口缩放渲染");
                elements.extend(rendered.into_iter().map(|element| {
                    SceneElement::Scaled(RescaleRenderElement::from_element(
                        element, origin, factor,
                    ))
                }));
            }
        }
    }
    elements
}

/// 窗口缩略图：**只画这一个窗口**（含 X11 服务端装饰），缩放满 `target` 尺寸。
///
/// 为什么不复用 `scene_elements` + 裁剪：那样会把**画在窗口上面的东西一起截进去**
/// ——别的窗口、Dock、面板、甚至正在显示的那张预览浮层自己（截图里套截图）。
/// 缩略图要的是"这个窗口长什么样"，所以只渲染它自己的元素树。
pub fn window_thumbnail_elements(
    renderer: &mut GlesRenderer,
    state: &crate::state::Mojia,
    window: &Window,
    target: (i32, i32),
    scale: Scale<f64>,
) -> Vec<SceneElement<GlesRenderer>> {
    let client = window.geometry().size;
    let (client_w, client_h) = (client.w.max(1), client.h.max(1));
    // X11 的服务端装饰是我们画的：缩略图里也要有，否则 X11 应用看起来像没有标题栏
    let header = if crate::decorations::needs_decoration(state, window) {
        crate::decorations::HEADER_HEIGHT
    } else {
        0
    };
    // 可见矩形放在 (0, header) —— `geometry().loc`（阴影偏移）由
    // `render_window_elements` 内部处理
    let content_loc = smithay::utils::Point::<i32, smithay::utils::Logical>::from((0, header));
    let transform = WindowTransform::to_rect(mojia_geom::Rect::new(
        0,
        0,
        target.0.max(1),
        target.1.max(1),
    ));
    render_window_elements(
        renderer,
        state,
        window,
        content_loc,
        (client_w, client_h),
        transform,
        scale,
    )
}

/// 组装一个输出要渲染的元素。
///
/// **返回的是"前到后"（front-to-back）顺序**，这是 `OutputDamageTracker` 的要求：
/// 它按 `elements.iter().rev()` 从列表末尾往前画，并用遍历中累积的不透明区域判断
/// "后面的元素是不是被前面挡光了"。
///
/// 构建过程按"后到前"压（背景 → 窗口 → Shell 组件 → 顶层层 → 光标 → 夜灯），
/// 所以返回前统一 `reverse()` 一次。**这里踩过一个大坑**：以前直接把后到前的列表
/// 交给 tracker，叠放就整体反了——窗口压住 Dock、光标被窗口吃掉（用户原话
/// "光标还在下层"），而单独看背景/窗口时几乎看不出来，很容易被误诊成坐标问题。
///
/// `transform` 给出每个窗口的自定义变换（没有就是原样）。
pub fn scene_elements<F>(
    renderer: &mut GlesRenderer,
    output: &Output,
    output_geo: smithay::utils::Rectangle<i32, smithay::utils::Logical>,
    scale: Scale<f64>,
    state: &crate::state::Mojia,
    transform: F,
    custom: Vec<CustomRenderElements<GlesRenderer>>,
) -> Vec<SceneElement<GlesRenderer>>
where
    F: Fn(&Window) -> WindowTransform,
{
    let mut elements: Vec<SceneElement<GlesRenderer>> = Vec::new();
    let origin = output_geo.loc;
    let space = &state.space;
    let components = state;

    // ---- 熄屏：什么都不画（只剩清屏色）----
    //
    // DRM 后端这里其实不会走到（`dpms_off` 直接不渲染），但嵌套后端和
    // "DPMS 写失败退回"的路径要靠它 —— 否则屏幕会停在最后一帧，看起来
    // 像卡住了而不是熄屏。
    if state.screen_off {
        return Vec::new();
    }

    // ---- 0) 锁屏：只画锁屏界面，别的一概不画 ----
    //
    // 判据是 `state.locked`（合成器权威）而不是"有没有锁屏窗口"：锁屏进程崩了
    // 也必须保持锁定，此时什么都不画 = 黑屏，绝不能让下面的窗口露出来。
    if components.locked {
        if let Some(lock) = components.lock_component() {
            let location = crate::convert::point_from_mj(lock.rect.loc()) - origin;
            let location = location.to_physical_precise_round(scale);
            let rendered: Vec<_> = lock.window.render_elements(renderer, location, scale, 1.0);
            elements.extend(rendered.into_iter().map(SceneElement::Surface));
        }
        elements.extend(custom.into_iter().map(SceneElement::Custom));
        push_night_light(state, output, output_geo, scale, &mut elements);
        elements.reverse();
        return elements;
    }

    // ---- 1) 背景层 / 底部层（壁纸、桌面图标）----
    push_layers(
        renderer,
        output,
        origin,
        scale,
        &[WlrLayer::Background, WlrLayer::Bottom],
        &mut elements,
    );

    // ---- 2) 普通窗口，按 Space 的叠放顺序（跳过 Shell 组件）----
    for window in space.elements() {
        if components.is_component(window) {
            continue;
        }
        let Some(location) = space.element_location(window) else {
            tracing::debug!("窗口在 space 里但没有位置，跳过渲染");
            continue;
        };
        let location = location - origin;

        let client = window.geometry().size;
        elements.extend(render_window_elements(
            renderer,
            components,
            window,
            location,
            (client.w.max(1), client.h.max(1)),
            transform(window),
            scale,
        ));
    }

    // ---- 3) Shell 组件：按角色顺序画，永远在窗口之上 ----
    //
    // 多输出：每块屏可能都有自己的面板（标题里带 `#<连接器名>`）。
    // 画 A 屏时把 B 屏的组件也画进来，坐标会落在画面外 —— 更糟的是
    // 命中测试会以为它在 A 屏上。
    let output_name = output.name();
    let output_tail = crate::components::connector_name(&output_name);
    for role in COMPONENT_ORDER {
        for component in components.components.iter() {
            if component.role != role || !component.mapped || component.hidden {
                continue;
            }
            // `None` = 主输出上的组件，只在主输出上画
            let belongs_here = match &component.output {
                Some(name) => crate::components::same_connector(name, output_tail),
                None => components.space.outputs().next() == Some(output),
            };
            if !belongs_here {
                continue;
            }
            let location = (crate::convert::point_from_mj(component.rect.loc()) - origin)
                .to_physical_precise_round(scale);
            let rendered: Vec<_> = component.window.render_elements(renderer, location, scale, 1.0);
            elements.extend(rendered.into_iter().map(SceneElement::Surface));
        }
    }

    // ---- 4) 顶部层 / 覆盖层（第三方 layer-shell 客户端）----
    push_layers(
        renderer,
        output,
        origin,
        scale,
        &[WlrLayer::Top, WlrLayer::Overlay],
        &mut elements,
    );

    // ---- 4.5) 输入法候选窗 ----
    //
    // 它既不是窗口也不是 layer surface：位置每帧按父窗口 + 光标矩形重算，
    // 这样窗口拖动、滚动、切换焦点都不需要谁去通知我们"该重算了"。
    if let Some(popup) = &state.ime_popup {
        if popup.surface.alive() {
            if let Some(location) = popup.location(state) {
                let location = (location - origin).to_physical_precise_round(scale);
                let rendered = render_elements_from_surface_tree::<
                    GlesRenderer,
                    smithay::backend::renderer::element::surface::WaylandSurfaceRenderElement<
                        GlesRenderer,
                    >,
                >(
                    renderer,
                    popup.wl_surface(),
                    location,
                    scale,
                    1.0,
                    smithay::backend::renderer::element::Kind::Unspecified,
                );
                elements.extend(rendered.into_iter().map(SceneElement::Surface));
            }
        }
    }

    // ---- 5) 光标、吸附预览等 ----
    elements.extend(custom.into_iter().map(SceneElement::Custom));

    // ---- 6) 夜灯：最后压一层暖色（连光标一起变暖）----
    push_night_light(state, output, output_geo, scale, &mut elements);

    // 后到前 → 前到后（见函数注释：tracker 要的是前到后）
    elements.reverse();
    elements
}

/// 夜灯叠加。近似实现（没有 gamma 通道），所以只是一层半透明暖色。
///
/// 尺寸取**输出自身的模式**（物理像素），不是 `output_geo`：后者是窗口在 space 里的
/// 几何，顶部留给面板的那 40px 不在其中——用它会得到"面板不变暖、下面的桌面变暖"。
fn push_night_light(
    state: &crate::state::Mojia,
    output: &Output,
    output_geo: smithay::utils::Rectangle<i32, smithay::utils::Logical>,
    scale: Scale<f64>,
    elements: &mut Vec<SceneElement<GlesRenderer>>,
) {
    use smithay::{
        backend::renderer::element::solid::SolidColorRenderElement,
        utils::{Physical, Rectangle},
    };

    // DRM 后端能改 CRTC 的 gamma 表时，暖色由硬件做（不改黑位、不改对比度）。
    // 那种情况下**不能再叠一层**，否则等于做两遍，画面会明显偏橙。
    if state.night_light_gamma {
        return;
    }
    let Some(tint) = mojia_wm::night_light::night_light_tint(state.night_light) else { return };
    let size = output
        .current_mode()
        .map(|mode| mode.size)
        .unwrap_or_else(|| output_geo.size.to_physical_precise_round(scale));
    let geometry = Rectangle::<i32, Physical>::from_size(size);
    elements.push(SceneElement::Tint(SolidColorRenderElement::new(
        smithay::backend::renderer::element::Id::new(),
        geometry,
        0,
        tint,
        smithay::backend::renderer::element::Kind::Unspecified,
    )));
}

fn push_layers(
    renderer: &mut GlesRenderer,
    output: &Output,
    origin: Point<i32, smithay::utils::Logical>,
    scale: Scale<f64>,
    layers: &[WlrLayer],
    out: &mut Vec<SceneElement<GlesRenderer>>,
) {
    // 注意：layer_map_for_output 返回 MutexGuard，作用域要短，不能跨 render 调用
    let collected: Vec<_> = {
        let map = layer_map_for_output(output);
        map.layers()
            .filter(|layer| layers.contains(&layer.layer()))
            .filter_map(|layer| {
                let geometry = map.layer_geometry(layer)?;
                Some((layer.clone(), geometry))
            })
            .collect()
    };

    for (layer, geometry) in collected {
        let location = (geometry.loc - origin).to_physical_precise_round(scale);
        let rendered: Vec<_> = layer.render_elements(renderer, location, scale, 1.0);
        out.extend(rendered.into_iter().map(SceneElement::Surface));
    }
}

/// 给这块输出上**所有**客户端表面发 frame callback。
///
/// 以前我们**从来没发过**。后果是致命但很隐蔽：GTK 的帧时钟（`GdkFrameClock`）
/// 就是等 `wl_surface.frame` 回调才允许重绘 —— 不发 → 客户端只画出**第一帧**
/// 就再也不更新。屏幕上桌面"看起来正常"（第一帧就在那儿），实际上时钟、CPU 指示
/// 全是冻的，合成器这边表现为 `frames` 不再增长、`needs_redraw=false`。
///
/// 真机上（4K + nvidia + dmabuf）这个坑比嵌套后端明显得多，所以一直没暴露。
pub fn send_frame_callbacks(
    state: &crate::state::Mojia,
    output: &smithay::output::Output,
    now: std::time::Instant,
) {
    // `send_frame` 收 `impl Into<Duration>`：直接给"会话启动以来的时长"，
    // smithay 内部会换成协议要的毫秒时间戳。
    let time = now.saturating_duration_since(state.start_time);
    use smithay::desktop::layer_map_for_output;

    let primary = |_surface: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
                   _states: &smithay::wayland::compositor::SurfaceData| {
        Some(output.clone())
    };
    // `throttle = ZERO`：不节流。我们本来就是"有脏才画"，再压一层没有意义，
    // 反而会让客户端等更久。
    for window in state.space.elements() {
        window.send_frame(output, time, Some(std::time::Duration::ZERO), primary);
    }
    // 组件（面板/Dock…）在 `space` 里也有，但 `elements()` 只给普通窗口的
    // 迭代顺序；这里补一遍，避免漏发。
    for component in &state.components {
        component
            .window
            .send_frame(output, time, Some(std::time::Duration::ZERO), primary);
    }
    for layer in layer_map_for_output(output).layers() {
        layer.send_frame(output, time, Some(std::time::Duration::ZERO), primary);
    }
}

/// 还有客户端在等 frame callback 吗（等 = 它想重绘，我们必须再出一帧）。
///
/// 判据是表面缓存状态里的 `frame_callbacks` 非空。只看根表面：GTK 的帧时钟挂在
/// 根表面上，subsurface 只是跟着走。
pub fn has_pending_frames(state: &crate::state::Mojia) -> bool {
    use smithay::{
        reexports::wayland_server::protocol::wl_surface::WlSurface,
        wayland::{
            compositor::{with_states, SurfaceAttributes},
            seat::WaylandFocus,
        },
    };

    fn waiting(surface: &WlSurface) -> bool {
        with_states(surface, |states| {
            let mut cached = states.cached_state.get::<SurfaceAttributes>();
            !cached.current().frame_callbacks.is_empty()
                || !cached.pending().frame_callbacks.is_empty()
        })
    }

    let check = |window: &smithay::desktop::Window| -> bool {
        window.wl_surface().map(|surface| waiting(&surface)).unwrap_or(false)
    };
    state.space.elements().any(check)
        || state.components.iter().any(|component| check(&component.window))
}

/// 组件的绘制顺序（下 → 上）
const COMPONENT_ORDER: [crate::components::ShellRole; 7] = [
    crate::components::ShellRole::Panel,
    crate::components::ShellRole::Dock,
    crate::components::ShellRole::Switcher,
    crate::components::ShellRole::Notifications,
    crate::components::ShellRole::Overview,
    // 截图覆盖层在概览之上、锁屏之下：锁屏时不该有人能截屏
    crate::components::ShellRole::Screenshot,
    crate::components::ShellRole::Lock,
];
