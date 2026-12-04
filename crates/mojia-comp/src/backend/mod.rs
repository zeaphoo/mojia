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

/// 一帧截图的像素数据
pub struct CaptureFrame {
    pub pixels: Vec<u8>,
    pub width: i32,
    pub height: i32,
    /// 行字节数
    pub stride: i32,
}
