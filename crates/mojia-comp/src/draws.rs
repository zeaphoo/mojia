//! 合成器自有的渲染元素（指针光标、未来的窗口阴影/圆角）。

use smithay::{
    backend::renderer::{
        element::{
            memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
            solid::SolidColorRenderElement,
            surface::WaylandSurfaceRenderElement,
            AsRenderElements, Kind,
        },
        ImportAll, ImportMem, Renderer, Texture,
    },
    input::pointer::CursorImageStatus,
    render_elements,
    utils::{Physical, Point, Scale},
};

/// 指针元素：要么画本地光标主题的图片，要么画客户端提供的 cursor surface。
pub struct PointerElement {
    buffer: Option<MemoryRenderBuffer>,
    hotspot: Point<i32, Physical>,
    /// 光标位图尺寸（`MemoryRenderBuffer` 不暴露 size，这里自己记）
    size: (i32, i32),
    status: CursorImageStatus,
}

impl Default for PointerElement {
    fn default() -> Self {
        Self {
            buffer: None,
            hotspot: Point::from((0, 0)),
            size: (32, 32),
            status: CursorImageStatus::default_named(),
        }
    }
}

impl PointerElement {
    pub fn set_status(&mut self, status: CursorImageStatus) {
        self.status = status;
    }

    pub fn set_buffer(
        &mut self,
        buffer: MemoryRenderBuffer,
        hotspot: Point<i32, Physical>,
        size: (i32, i32),
    ) {
        self.buffer = Some(buffer);
        self.hotspot = hotspot;
        self.size = (size.0.max(1), size.1.max(1));
    }

    /// 光标位图的物理尺寸（没有 buffer 时给个保守默认值）。
    ///
    /// 用途：夹住指针位置时按这个留出余量，让光标**整只**都在屏幕内。
    /// 否则光标推到右边缘就只剩一条 1px 的竖线（实测快照里就是 x=3839 一列像素），
    /// 用户看到的就是"撞到一堵墙、光标没了"。
    pub fn physical_size(&self) -> (i32, i32) {
        self.size
    }

    pub fn hotspot(&self) -> Point<i32, Physical> {
        match &self.status {
            CursorImageStatus::Surface(_) => Point::from((0, 0)),
            _ => self.hotspot,
        }
    }
}

render_elements! {
    /// 传给 `space::render_output` 的自定义元素集合（叠在普通窗口之上）。
    pub CustomRenderElements<R> where R: ImportAll + ImportMem;
    Pointer=PointerRenderElement<R>,
    Surface=WaylandSurfaceRenderElement<R>,
    /// 吸附预览：纯色半透明矩形
    Solid=SolidColorRenderElement,
    /// 内存位图（X11 标题栏文字）
    Memory=MemoryRenderBufferRenderElement<R>,
}

render_elements! {
    pub PointerRenderElement<R> where R: ImportAll + ImportMem;
    Surface=WaylandSurfaceRenderElement<R>,
    Memory=MemoryRenderBufferRenderElement<R>,
}

impl<T: Texture + Clone + Send + 'static, R> AsRenderElements<R> for PointerElement
where
    R: Renderer<TextureId = T> + ImportAll + ImportMem,
{
    type RenderElement = PointerRenderElement<R>;

    fn render_elements<E>(
        &self,
        renderer: &mut R,
        location: Point<i32, Physical>,
        scale: Scale<f64>,
        alpha: f32,
    ) -> Vec<E>
    where
        E: From<PointerRenderElement<R>>,
    {
        match &self.status {
            CursorImageStatus::Hidden => vec![],
            CursorImageStatus::Named(_) => match self.buffer.as_ref() {
                Some(buffer) => MemoryRenderBufferRenderElement::from_buffer(
                    renderer,
                    location.to_f64(),
                    buffer,
                    None,
                    None,
                    None,
                    Kind::Cursor,
                )
                .map(|element| vec![PointerRenderElement::<R>::from(element).into()])
                .unwrap_or_default(),
                None => vec![],
            },
            CursorImageStatus::Surface(surface) => {
                let elements: Vec<PointerRenderElement<R>> =
                    smithay::backend::renderer::element::surface::render_elements_from_surface_tree(
                        renderer,
                        surface,
                        location,
                        scale,
                        alpha,
                        Kind::Cursor,
                    );
                elements.into_iter().map(E::from).collect()
            }
        }
    }
}
