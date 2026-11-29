//! `zwlr_layer_shell_v1`：面板 / Dock / 桌面图标 / OSD 的载体。
//!
//! 关键点：
//! - layer surface 由 smithay 的 `LayerMap` 管理，`space::render_output` 会自动渲染
//! - `LayerMap::arrange()` 会算出 "非独占区域"（`non_exclusive_zone`），
//!   那就是窗口的**工作区**——面板/Dock 占了边之后，吸附和最大化必须用它

use smithay::{
    delegate_layer_shell,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    desktop::{layer_map_for_output, LayerSurface as DesktopLayerSurface},
    desktop::PopupKind,
    output::Output,
    reexports::wayland_server::protocol::wl_output,
    wayland::shell::{
        wlr_layer::{Layer, LayerSurface, WlrLayerShellHandler, WlrLayerShellState},
        xdg::PopupSurface,
    },
};
use tracing::{info, warn};

use crate::state::Mojia;

impl WlrLayerShellHandler for Mojia {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.layer_shell_state
    }

    fn new_layer_surface(
        &mut self,
        surface: LayerSurface,
        wl_output: Option<wl_output::WlOutput>,
        layer: Layer,
        namespace: String,
    ) {
        let output = wl_output
            .as_ref()
            .and_then(Output::from_resource)
            .or_else(|| self.space.outputs().next().cloned());

        let Some(output) = output else {
            warn!("没有输出，无法放置 layer surface");
            return;
        };

        info!(%namespace, ?layer, "新的 layer surface");

        // 注意：layer_map_for_output 返回 MutexGuard，作用域要短
        let mapped = {
            let mut map = layer_map_for_output(&output);
            let layer_surface = DesktopLayerSurface::new(surface, namespace);
            map.map_layer(&layer_surface).is_ok()
        };

        if !mapped {
            warn!("映射 layer surface 失败");
            return;
        }

        self.refresh_work_area();
    }

    fn new_popup(&mut self, _parent: LayerSurface, popup: PopupSurface) {
        // 面板/Dock 的菜单：根表面是 layer surface，同样要算约束区域
        tracing::debug!("layer surface 上的 popup");
        if let Err(err) = self.popups.track_popup(PopupKind::Xdg(popup)) {
            warn!(%err, "跟踪 layer popup 失败");
        }
    }

    fn layer_destroyed(&mut self, surface: LayerSurface) {
        let removed = self.space.outputs().find_map(|output| {
            let mut map = layer_map_for_output(output);
            let layer = map
                .layers()
                .find(|layer| layer.layer_surface() == &surface)
                .cloned();
            layer.map(|layer| {
                map.unmap_layer(&layer);
            })
        });

        if removed.is_some() {
            info!("layer surface 已销毁");
            self.popups.cleanup();
            self.refresh_work_area();
        }
        self.mark_dirty();
    }
}

delegate_layer_shell!(Mojia);

/// 在 `WlSurface::commit` 时调用。
///
/// 协议规定：layer surface 的**初始 configure 必须由合成器在客户端首次 commit 之后发出**。
/// smithay 的 `arrange()` 刻意不代发（否则会在 commit 之前发出错误尺寸），
/// 所以这里必须补上——漏掉的表现是"layer surface 建了、日志也有，但永远不出图"。
pub fn handle_commit(state: &mut Mojia, surface: &WlSurface) {
    use smithay::{
        desktop::WindowSurfaceType,
        wayland::{compositor::with_states, shell::wlr_layer::LayerSurfaceData},
    };

    let Some(layer) = state
        .space
        .layer_for_surface(surface, WindowSurfaceType::TOPLEVEL)
    else {
        return;
    };

    // 先算尺寸（arrange 会把结果放进 pending state，但不会自己发）
    state.refresh_work_area();

    let initial_configure_sent = with_states(layer.wl_surface(), |states| {
        states
            .data_map
            .get::<LayerSurfaceData>()
            .map(|data| data.lock().unwrap().initial_configure_sent)
            .unwrap_or(false)
    });

    tracing::trace!(namespace = layer.namespace(), "layer surface commit");

    if !initial_configure_sent {
        tracing::debug!(namespace = layer.namespace(), "发送 layer surface 初始 configure");
        let _ = &layer;
        layer.layer_surface().send_pending_configure();
        state.refresh_work_area();
    }

    // Overview 的 overlay 映射/提交后，把键盘焦点交给它（搜索框要能打字）
    if layer.namespace() == "mojia-overview" && state.overview_open {
        state.focus_overview_surface();
    }

    state.mark_dirty();
}


