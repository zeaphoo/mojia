//! 后端抽象。
//!
//! M0 只有 nested（winit）后端；M4 会加入 DRM/KMS 后端。
//! 上层代码只通过 [`BackendHandle`] 与后端交互（目前只有"请求重绘"），
//! 这样 `state` / `input` / `wm` 不需要知道具体后端类型。

pub mod winit;

/// 后端句柄：供上层在"有东西变了"的时候请求一次重绘。
pub trait BackendHandle {
    fn request_repaint(&self);
}
