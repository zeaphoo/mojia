//! 指针 grab：移动/缩放窗口期间，指针事件由合成器独占。

mod move_grab;
pub mod resize_grab;
mod x11_resize_grab;

pub use move_grab::MoveWindowGrab;
pub use resize_grab::ResizeWindowGrab;
pub use x11_resize_grab::X11ResizeGrab;
