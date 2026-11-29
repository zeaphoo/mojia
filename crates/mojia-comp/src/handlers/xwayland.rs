//! XWayland 的协议处理：`XWaylandShellHandler`（wl_surface 关联）+ `XwmHandler`（X 窗口生命周期）。
//!
//! X11 窗口在 smithay 里被包成 `desktop::Window` 的 X11 变体，所以除了
//! "怎么下发尺寸/位置"之外，其余逻辑（焦点、吸附、工作区、渲染）和我们自己的
//! Wayland 窗口完全一致。

use smithay::{
    delegate_xwayland_shell,
    desktop::{Window, WindowSurfaceType},
    utils::{Logical, Rectangle},
    wayland::xwayland_shell::{XWaylandShellHandler, XWaylandShellState},
    reexports::wayland_server::{
        protocol::wl_surface::WlSurface,
        Resource as _,
    },
    xwayland::{
        xwm::{Reorder, ResizeEdge, X11Surface, XwmHandler, XwmId},
        X11Wm,
    },
};
use tracing::{debug, warn};

use crate::state::Mojia;

impl XWaylandShellHandler for Mojia {
    fn xwayland_shell_state(&mut self) -> &mut XWaylandShellState {
        &mut self.xwayland_shell_state
    }

    /// XWayland 把某个 X11 窗口和 wl_surface 关联好了。
    ///
    /// **必须实现**：不实现的话 `X11Surface::wl_surface()` 虽然是 smithay 自己填的
    /// （所以这里不需要再做什么），但关联时机可能晚于我们注册窗口——
    /// 这里至少打条日志，方便判断"为什么 X11 窗口没有键盘焦点"。
    fn surface_associated(
        &mut self,
        _xwm: XwmId,
        wl_surface: WlSurface,
        window: X11Surface,
    ) {
        debug!(
            window = ?window.window_id(),
            wl_surface = ?wl_surface.id().protocol_id(),
            "X11 窗口已关联 wl_surface"
        );

        // **关联是异步的**：`map_window_request` 里 `wl_surface()` 还是 None，
        // 那时注册窗口/设焦点只能设成 None（X11 窗口于是永远打不了字）。
        // 关联完成的这一刻，如果这个窗口正该有焦点，就把键盘焦点补上。
        let wrapped = self
            .space
            .elements()
            .find(|element| {
                element
                    .x11_surface()
                    .map(|candidate| candidate == &window)
                    .unwrap_or(false)
            })
            .cloned();
        let Some(wrapped) = wrapped else {
            return;
        };
        let should_focus = self
            .id_of(&wrapped)
            .map(|id| self.focus_stack.order_snapshot().first() == Some(&id))
            .unwrap_or(false);
        if should_focus {
            debug!("X11 窗口关联完成且应获焦点 → 补设键盘焦点");
            self.focus_window(Some(wrapped));
        }
    }
}



impl XwmHandler for Mojia {
    fn xwm_state(&mut self, _xwm: XwmId) -> &mut X11Wm {
        self.xwm.as_mut().expect("xwm 未初始化")
    }

    fn new_window(&mut self, _xwm: XwmId, _window: X11Surface) {}

    /// X11 窗口的标题/类名等属性变化：标题栏要跟着更新（不然标题永远是映射那一刻的）
    fn property_notify(
        &mut self,
        _xwm: XwmId,
        window: X11Surface,
        property: smithay::xwayland::xwm::WmWindowProperty,
    ) {
        use smithay::xwayland::xwm::WmWindowProperty;

        if !matches!(property, WmWindowProperty::Title | WmWindowProperty::Class) {
            return;
        }
        let title = window.title();
        let class = window.class();
        let Some(wrapped) = self
            .space
            .elements()
            .find(|element| {
                element
                    .x11_surface()
                    .map(|candidate| candidate == &window)
                    .unwrap_or(false)
            })
            .cloned()
        else {
            return;
        };
        let Some(id) = self.id_of(&wrapped) else {
            return;
        };
        let changed = self.entry_mut(id).map(|entry| {
            let changed = entry.title != title || entry.app_id != class;
            entry.title = title;
            entry.app_id = class;
            changed
        });
        if changed == Some(true) {
            tracing::debug!(id, "X11 窗口标题/类名变化");
            self.publish_state();
            self.mark_dirty();
        }
    }
    fn new_override_redirect_window(&mut self, _xwm: XwmId, _window: X11Surface) {}

    fn map_window_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Err(err) = window.set_mapped(true) {
            warn!(%err, "映射 X11 窗口失败");
            return;
        }

        debug!(
            window = ?window.window_id(),
            wl_surface = ?window.wl_surface().map(|s| s.id().protocol_id()),
            "X11 窗口的 wl_surface 关联状态"
        );
        let wrapped = Window::new_x11_window(window.clone());
        // 和 Wayland 窗口走同一套注册逻辑（cascade 位置 / 工作区 / 焦点）
        self.register_window(wrapped.clone());

        // X11 的尺寸/位置必须显式 configure
        if let Some(rect) = self.space.element_bbox(&wrapped) {
            if let Some(surface) = wrapped.x11_surface() {
                if let Err(err) = surface.configure(Some(rect)) {
                    warn!(%err, "配置 X11 窗口失败");
                }
            }
            if let Some(entry) = self.id_of(&wrapped).and_then(|id| self.entry_mut(id)) {
                entry.managed.rect = crate::convert::rect_to_mj(rect);
            }
        }

        debug!("X11 窗口已映射");
    }

    fn mapped_override_redirect_window(&mut self, _xwm: XwmId, window: X11Surface) {
        // 菜单、tooltip、DND 图标这类"应用自己定位"的窗口：原样放上去
        let location = window.geometry().loc;
        let wrapped = Window::new_x11_window(window);
        self.space.map_element(wrapped, location, true);
        self.mark_dirty();
    }

    fn unmapped_window(&mut self, _xwm: XwmId, window: X11Surface) {
        let target = self
            .space
            .elements()
            .find(|element| {
                element
                    .x11_surface()
                    .map(|surface| surface == &window)
                    .unwrap_or(false)
            })
            .cloned();
        if let Some(element) = target {
            self.space.unmap_elem(&element);
        }
        if !window.is_override_redirect() {
            let _ = window.set_mapped(false);
        }
        self.mark_dirty();
    }

    fn destroyed_window(&mut self, _xwm: XwmId, _window: X11Surface) {
        self.sync_windows();
    }

    fn configure_request(
        &mut self,
        _xwm: XwmId,
        window: X11Surface,
        _x: Option<i32>,
        _y: Option<i32>,
        w: Option<u32>,
        h: Option<u32>,
        _reorder: Option<Reorder>,
    ) {
        // 只接受尺寸变化，不允许窗口自己乱跑（位置由我们决定）
        let mut geometry = window.geometry();
        if let Some(w) = w {
            geometry.size.w = w as i32;
        }
        if let Some(h) = h {
            geometry.size.h = h as i32;
        }
        let _ = window.configure(geometry);
    }

    fn configure_notify(
        &mut self,
        _xwm: XwmId,
        window: X11Surface,
        geometry: Rectangle<i32, Logical>,
        _above: Option<u32>,
    ) {
        let target = self
            .space
            .elements()
            .find(|element| {
                element
                    .x11_surface()
                    .map(|surface| surface == &window)
                    .unwrap_or(false)
            })
            .cloned();
        if let Some(element) = target {
            self.space.map_element(element, geometry.loc, false);
        }
        let _ = WindowSurfaceType::TOPLEVEL;
        self.mark_dirty();
    }

    fn resize_request(
        &mut self,
        _xwm: XwmId,
        _window: X11Surface,
        _button: u32,
        _edge: ResizeEdge,
    ) {
        // TODO(M4.x): X11 客户端的交互式 resize（我们自己的 Mod+右键已经能改尺寸）
    }

    fn move_request(&mut self, _xwm: XwmId, _window: X11Surface, _button: u32) {
        // TODO(M4.x): X11 的交互式移动（同上）
    }
}

delegate_xwayland_shell!(Mojia);
