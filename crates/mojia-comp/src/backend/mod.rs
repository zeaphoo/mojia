//! 后端抽象。
//!
//! M0 只有 nested（winit）后端；M4 会加入 DRM/KMS 后端。
//! 上层代码只通过 [`BackendHandle`] 与后端交互（目前只有"请求重绘"），
//! 这样 `state` / `input` / `wm` 不需要知道具体后端类型。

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
}
