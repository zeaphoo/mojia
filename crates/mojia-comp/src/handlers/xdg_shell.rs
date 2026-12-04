use smithay::{
    delegate_xdg_shell,
    desktop::{
        find_popup_root_surface, get_popup_toplevel_coords, PopupKeyboardGrab, PopupKind,
        PopupPointerGrab, PopupUngrabStrategy, Window, WindowSurfaceType,
    },
    input::{
        pointer::{Focus, GrabStartData as PointerGrabStartData},
        Seat,
    },
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel,
        wayland_server::{
            protocol::{wl_seat, wl_surface::WlSurface},
            Resource,
        },
    },
    utils::Serial,
    wayland::{
        compositor::with_states,
        shell::xdg::{
            PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState,
            XdgToplevelSurfaceData,
        },
    },
};
use tracing::{debug, info};

use crate::{
    convert,
    grabs::{resize_grab::ResizeEdge, MoveWindowGrab, ResizeWindowGrab},
    state::Mojia,
};
use mojia_wm::SnapZone;

impl XdgShellHandler for Mojia {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        info!("新窗口（app_id 在首次 commit 后才由客户端声明）");
        let window = Window::new_wayland_window(surface);
        self.register_window(window);
    }

    fn new_popup(&mut self, surface: PopupSurface, _positioner: PositionerState) {
        debug!("窗口上的新 popup");
        // 定位与初始 configure 在 handle_popup_commit 里做（那时才拿得到父表面）
        if let Err(err) = self.popups.track_popup(PopupKind::Xdg(surface)) {
            tracing::warn!(%err, "跟踪 popup 失败");
        }
    }

    fn reposition_request(&mut self, surface: PopupSurface, positioner: PositionerState, token: u32) {
        surface.with_pending_state(|state| {
            state.geometry = positioner.get_geometry();
            state.positioner = positioner;
        });
        self.unconstrain_popup(&surface);
        surface.send_repositioned(token);
    }

    fn move_request(&mut self, surface: ToplevelSurface, seat: wl_seat::WlSeat, serial: Serial) {
        let Some(seat) = Seat::from_resource(&seat) else {
            return;
        };
        let wl_surface = surface.wl_surface();

        let Some(start_data) = check_grab(&seat, wl_surface, serial) else {
            return;
        };
        let Some(pointer) = seat.get_pointer() else {
            return;
        };
        let Some(window) = self.window_for_surface(wl_surface) else {
            return;
        };
        let Some(initial_window_location) = self.space.element_location(&window) else {
            return;
        };

        self.focus_window(Some(window.clone()));

        tracing::debug!("客户端请求移动窗口（CSD 标题栏拖动）");
        let grab = MoveWindowGrab {
            start_data,
            window,
            initial_window_location,
        };
        pointer.set_grab(self, grab, serial, Focus::Clear);
    }

    fn resize_request(
        &mut self,
        surface: ToplevelSurface,
        seat: wl_seat::WlSeat,
        serial: Serial,
        edges: xdg_toplevel::ResizeEdge,
    ) {
        let Some(seat) = Seat::from_resource(&seat) else {
            return;
        };
        let wl_surface = surface.wl_surface();

        let Some(start_data) = check_grab(&seat, wl_surface, serial) else {
            return;
        };
        let Some(pointer) = seat.get_pointer() else {
            return;
        };
        let Some(window) = self.window_for_surface(wl_surface) else {
            return;
        };
        let Some(initial_location) = self.space.element_location(&window) else {
            return;
        };
        let initial_size = window.geometry().size;

        surface.with_pending_state(|state| {
            state.states.set(xdg_toplevel::State::Resizing);
        });
        surface.send_pending_configure();

        tracing::debug!(?edges, "客户端请求缩放窗口（CSD 边缘拖动）");
        let grab = ResizeWindowGrab::start(
            start_data,
            window,
            ResizeEdge::from(edges),
            smithay::utils::Rectangle::new(initial_location, initial_size),
        );
        pointer.set_grab(self, grab, serial, Focus::Clear);
    }

    fn maximize_request(&mut self, surface: ToplevelSurface) {
        let Some(window) = self.window_for_surface(surface.wl_surface()) else {
            return;
        };
        let Some(id) = self.id_of(&window) else {
            return;
        };
        debug!(id, "客户端请求最大化");
        surface.with_pending_state(|state| {
            state.states.set(xdg_toplevel::State::Maximized);
        });
        self.snap_window(id, SnapZone::Maximized);
    }

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        let Some(window) = self.window_for_surface(surface.wl_surface()) else {
            return;
        };
        let Some(id) = self.id_of(&window) else {
            return;
        };
        surface.with_pending_state(|state| {
            state.states.unset(xdg_toplevel::State::Maximized);
        });
        surface.send_pending_configure();
        self.unsnap_window(id);
    }

    fn fullscreen_request(
        &mut self,
        surface: ToplevelSurface,
        _output: Option<smithay::reexports::wayland_server::protocol::wl_output::WlOutput>,
    ) {
        let Some(window) = self.window_for_surface(surface.wl_surface()) else {
            return;
        };
        let Some(id) = self.id_of(&window) else {
            return;
        };
        let output = self.output_rect();

        surface.with_pending_state(|state| {
            state.states.set(xdg_toplevel::State::Fullscreen);
            state.size = Some(convert::size_from_mj(output.size()));
        });
        if let Some(entry) = self.entry_mut(id) {
            entry.managed.apply_fullscreen(output);
        }
        self.apply_geometry(id);
        self.focus_window(Some(window));
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        let Some(window) = self.window_for_surface(surface.wl_surface()) else {
            return;
        };
        let Some(id) = self.id_of(&window) else {
            return;
        };
        surface.with_pending_state(|state| {
            state.states.unset(xdg_toplevel::State::Fullscreen);
        });
        surface.send_pending_configure();
        self.unsnap_window(id);
    }

    /// 菜单/Tooltip 要求"这次弹出是模态的"：外面点一下只关菜单，不穿透到下面。
    ///
    /// 根表面既可能是普通窗口，也可能是我们 Shell 的 layer surface（面板菜单），
    /// 所以这里只用 `WlSurface` 做根，不关心它的 role。
    fn grab(&mut self, surface: PopupSurface, seat: wl_seat::WlSeat, serial: Serial) {
        debug!("收到 popup grab 请求");
        let Some(seat) = Seat::from_resource(&seat) else {
            debug!("grab: seat 无效");
            return;
        };
        let popup = PopupKind::Xdg(surface);
        let root = match find_popup_root_surface(&popup) {
            Ok(root) => root,
            Err(err) => {
                debug!(%err, "grab: 找不到根表面");
                return;
            }
        };

        let popup_for_state = popup.clone();
        let mut grab = match self.popups.grab_popup(root, popup, &seat, serial) {
            Ok(grab) => grab,
            Err(err) => {
                debug!(%err, "拒绝 popup grab");
                return;
            }
        };

        if let Some(keyboard) = seat.get_keyboard() {
            let previous = grab.previous_serial().unwrap_or(serial);
            if keyboard.is_grabbed() && !(keyboard.has_grab(serial) || keyboard.has_grab(previous))
            {
                grab.ungrab(PopupUngrabStrategy::All);
                return;
            }
            keyboard.set_focus(self, grab.current_grab(), serial);
            keyboard.set_grab(self, PopupKeyboardGrab::new(&grab), serial);
        }

        if let Some(pointer) = seat.get_pointer() {
            let previous = grab
                .previous_serial()
                .unwrap_or_else(|| grab.serial());
            if pointer.is_grabbed() && !(pointer.has_grab(serial) || pointer.has_grab(previous)) {
                grab.ungrab(PopupUngrabStrategy::All);
                return;
            }
            pointer.set_grab(self, PopupPointerGrab::new(&grab), serial, Focus::Keep);
        }

        self.active_popup = Some(popup_for_state);
        debug!("popup grab 已建立");
    }
}

delegate_xdg_shell!(Mojia);

fn check_grab(seat: &Seat<Mojia>, surface: &WlSurface, serial: Serial) -> Option<PointerGrabStartData<Mojia>> {
    let pointer = seat.get_pointer()?;

    // 该 surface 必须持有一次点击 grab
    if !pointer.has_grab(serial) {
        return None;
    }

    let start_data = pointer.grab_start_data()?;
    let (focus, _) = start_data.focus.as_ref()?;

    // 焦点必须来自同一个客户端，否则请求不可信
    if !focus.id().same_client_as(&surface.id()) {
        return None;
    }

    Some(start_data)
}

/// 在 `WlSurface::commit` 时调用：兜底补发 toplevel 的首个 configure。
///
/// **不靠 `space` 找窗口**：窗口可能正好被工作区可见性逻辑临时 unmap，
/// 那样 `space.elements()` 里找不到它，configure 就永远发不出去，客户端一直等，
/// 表现是屏幕上只有一个"点"（DRM 上撞到过）。这里直接从 surface 的数据里拿
/// toplevel。
pub fn handle_commit(windows: &[crate::wm::WindowEntry], surface: &WlSurface) {
    let toplevel = windows
        .iter()
        .find_map(|entry| entry.window.toplevel().cloned().filter(|t| t.wl_surface() == surface));
    let Some(toplevel) = toplevel else {
        return; // 不是 toplevel：popup 的 commit 处理在 Mojia::handle_popup_commit
    };

    let initial_configure_sent = with_states(surface, |states| {
        states
            .data_map
            .get::<XdgToplevelSurfaceData>()
            .map(|data| data.lock().unwrap().initial_configure_sent)
            .unwrap_or(false)
    });

    if !initial_configure_sent {
        toplevel.send_configure();
        tracing::debug!("补发初始 configure");
    }
}

impl Mojia {
    /// popup 的 commit 处理。
    ///
    /// 必须在这里算约束区域并补发初始 configure，而不是在 `new_popup`：
    /// 客户端刚创建 popup 时还没提交过，`popup.parent()` 还读不到（会拿到 DeadResource），
    /// 协议也要求"初始 configure 在首次 commit 之后发"。
    pub(crate) fn handle_popup_commit(&mut self, surface: &WlSurface) {
        self.popups.commit(surface);

        let Some(popup) = self.popups.find_popup(surface) else {
            return;
        };
        let PopupKind::Xdg(xdg) = popup else {
            return;
        };
        if xdg.is_initial_configure_sent() {
            return;
        }

        self.unconstrain_popup(&xdg);
        if let Err(err) = xdg.send_configure() {
            tracing::warn!(%err, "popup 初始 configure 失败");
        }
    }

    /// popup 的可用区域，换算到 positioner 的坐标系里。
    ///
    /// positioner 的 anchor_rect 是**相对父表面**的，所以要从"输出矩形"里
    /// 依次减掉 popup 到顶层父表面的偏移、以及父表面在输出内的位置。
    ///
    /// 父表面既可能是普通窗口，也可能是 layer surface（面板/Dock 的菜单），
    /// 后者正是 M2 里面板 popover 打不开的原因——当时只处理了窗口。
    pub(crate) fn popup_constraint_rect(
        &self,
        popup: &PopupKind,
    ) -> Option<smithay::utils::Rectangle<i32, smithay::utils::Logical>> {
        use smithay::utils::{Logical, Rectangle};

        let root = match find_popup_root_surface(popup) {
            Ok(root) => root,
            Err(err) => {
                tracing::debug!(%err, "找不到 popup 的根表面");
                return None;
            }
        };
        let Some(output) = self.space.outputs().next().cloned() else {
            tracing::debug!("没有输出");
            return None;
        };
        let Some(output_geo) = self.space.output_geometry(&output) else {
            tracing::debug!("输出没有几何");
            return None;
        };
        let output_local = Rectangle::<i32, Logical>::from_size(output_geo.size);

        // 根表面在输出内的位置
        let root_loc = if let Some(window) = self.window_for_surface(&root) {
            self.space.element_location(&window)? - output_geo.loc
        } else {
            let map = smithay::desktop::layer_map_for_output(&output);
            let Some(layer) = map.layer_for_surface(&root, WindowSurfaceType::TOPLEVEL) else {
                tracing::debug!(layers = map.layers().count(), "根表面不是任何 layer surface");
                return None;
            };
            let Some(geometry) = map.layer_geometry(layer) else {
                tracing::debug!(namespace = layer.namespace(), "layer 还没有几何");
                return None;
            };
            geometry.loc
        };

        let mut target = output_local;
        target.loc -= get_popup_toplevel_coords(popup);
        target.loc -= root_loc;
        Some(target)
    }

    /// 约束 popup 位置（放不下就翻转/滑动），结果写进 pending 的 geometry。
    pub(crate) fn unconstrain_popup(&self, popup: &PopupSurface) {
        let kind = PopupKind::Xdg(popup.clone());
        let Some(target) = self.popup_constraint_rect(&kind) else {
            tracing::debug!("无法计算 popup 的约束区域（父表面未知？）");
            return;
        };

        popup.with_pending_state(|state| {
            state.geometry = state.positioner.get_unconstrained_geometry(target);
            tracing::debug!(
                target = ?target,
                geometry = ?state.geometry,
                anchor_rect = ?state.positioner.anchor_rect,
                positioner = ?state.positioner,
                "popup 约束结果"
            );
        });
    }
}
