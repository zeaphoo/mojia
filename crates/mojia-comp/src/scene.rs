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
    /// 围绕中心缩放后的窗口（打开动画 / 缩略图）
    Scaled=RescaleRenderElement<smithay::backend::renderer::element::surface::WaylandSurfaceRenderElement<R>>,
    /// 光标、吸附预览等
    Custom=CustomRenderElements<R>,
}

/// 一个窗口在场景里的变换
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowTransform {
    /// 以窗口中心为原点缩放，1.0 表示原样
    pub scale: f64,
}

impl WindowTransform {
    pub const IDENTITY: WindowTransform = WindowTransform { scale: 1.0 };

    pub fn is_identity(&self) -> bool {
        (self.scale - 1.0).abs() < 0.001
    }
}

/// 组装一个输出要渲染的元素。
///
/// `transform` 给出每个窗口的自定义变换（没有就是原样）。
pub fn scene_elements<F>(
    renderer: &mut GlesRenderer,
    output: &Output,
    output_geo: smithay::utils::Rectangle<i32, smithay::utils::Logical>,
    scale: Scale<f64>,
    space: &smithay::desktop::Space<Window>,
    transform: F,
    custom: Vec<CustomRenderElements<GlesRenderer>>,
) -> Vec<SceneElement<GlesRenderer>>
where
    F: Fn(&Window) -> WindowTransform,
{
    let mut elements: Vec<SceneElement<GlesRenderer>> = Vec::new();
    let origin = output_geo.loc;

    // ---- 1) 背景层 / 底部层（壁纸、桌面图标）----
    push_layers(
        renderer,
        output,
        origin,
        scale,
        &[WlrLayer::Background, WlrLayer::Bottom],
        &mut elements,
    );

    // ---- 2) 普通窗口，按 Space 的叠放顺序 ----
    for window in space.elements() {
        let Some(location) = space.element_location(window) else {
            continue;
        };
        let location = location - origin;

        let window_transform = transform(window);

        if window_transform.is_identity() {
            let rendered: Vec<_> = window.render_elements(
                renderer,
                location.to_physical_precise_round(scale),
                scale,
                1.0,
            );
            elements.extend(rendered.into_iter().map(SceneElement::Surface));
        } else {
            // 以窗口中心为原点缩放：loc' = center + (loc - center) * f
            let center = Point::<f64, smithay::utils::Logical>::from((
                location.x as f64 + window.geometry().size.w as f64 / 2.0,
                location.y as f64 + window.geometry().size.h as f64 / 2.0,
            ))
            .to_physical(scale)
            .to_i32_round();

            let rendered: Vec<_> = window.render_elements(
                renderer,
                location.to_physical_precise_round(scale),
                scale,
                1.0,
            );
            trace!(
                scale = window_transform.scale,
                ?center,
                count = rendered.len(),
                "窗口缩放渲染"
            );
            elements.extend(
                rendered
                    .into_iter()
                    .map(|element| {
                        SceneElement::Scaled(RescaleRenderElement::from_element(
                            element,
                            center,
                            window_transform.scale,
                        ))
                    }),
            );
        }
    }

    // ---- 3) 顶部层 / 覆盖层（顶栏、Dock、OSD、切换器、Overview）----
    push_layers(
        renderer,
        output,
        origin,
        scale,
        &[WlrLayer::Top, WlrLayer::Overlay],
        &mut elements,
    );

    // ---- 4) 光标、吸附预览等 ----
    elements.extend(custom.into_iter().map(SceneElement::Custom));

    elements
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
