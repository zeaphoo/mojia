//! XWayland 支持：让 X11 应用（以及需要 X11 的工具）能跑在 mojia 上。
//!
//! 流程：`XWayland::spawn` 起一个 rootless 的 XWayland 进程 →
//! 事件循环收到 `XWaylandEvent::Ready` 后创建 `X11Wm`（内置的 X 窗口管理器，
//! 负责 ICCCM/EWMH 的基本语义）→ 之后每个 X11 窗口通过 `XwmHandler` 交给我们。
//!
//! 注意：X11 窗口没有 wl_surface commit，尺寸/位置要通过 `X11Surface::configure`
//! 下发，所以 `wm.rs` 里的 `configure_size` 也要照顾 X11（见那边的 `x11_surface`）。

use std::process::Stdio;

use smithay::{
    reexports::calloop::EventLoop,
    utils::{Logical, Size},
    xwayland::{X11Wm, XWayland, XWaylandEvent},
};
use tracing::{error, info, warn};

use crate::state::Mojia;

/// 启动 XWayland 并把它的 display number 记到环境里
pub fn start(
    event_loop: &mut EventLoop<'static, Mojia>,
    state: &mut Mojia,
) -> Result<(), Box<dyn std::error::Error>> {
    let display_handle = state.display_handle.clone();

    let (xwayland, client) = XWayland::spawn(
        &display_handle,
        None,
        std::iter::empty::<(String, String)>(),
        true,
        Stdio::null(),
        Stdio::null(),
        |_| (),
    )?;

    let handle = event_loop.handle();
    let loop_handle = handle.clone();
    handle.insert_source(xwayland, move |event, _, state| match event {
        XWaylandEvent::Ready {
            x11_socket,
            display_number,
        } => {
            info!(display_number, "XWayland 就绪");
            match X11Wm::start_wm(loop_handle.clone(), x11_socket, client.clone()) {
                Ok(wm) => {
                    state.xwm = Some(wm);
                    // 让子进程里的 X11 客户端默认连到我们
                    std::env::set_var("DISPLAY", format!(":{display_number}"));
                }
                Err(err) => error!(%err, "启动 X11 窗口管理器失败"),
            }
        }
        XWaylandEvent::Error => warn!("XWayland 启动失败"),
    })?;

    Ok(())
}

impl Mojia {
    /// X11 窗口的尺寸下发（Wayland 窗口用 xdg_shell 的 configure）
    pub fn configure_x11(&mut self, window: &smithay::desktop::Window, size: Size<i32, Logical>) {
        if let Some(surface) = window.x11_surface() {
            let mut geometry = surface.geometry();
            geometry.size = size;
            if let Err(err) = surface.configure(Some(geometry)) {
                warn!(%err, "配置 X11 窗口失败");
            }
        }
    }
}
