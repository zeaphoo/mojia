//! 一批"日常应用会用、但之前一个都没实现"的协议。
//!
//! 都是 smithay 已经实现好的 handler，我们只负责：建 global、实现回调、在合适的地方
//! 派发事件。放在一个文件里是因为每个都只有十来行，散开反而难找。
//!
//! | 协议 | 解决的现实问题 |
//! |---|---|
//! | `ext-idle-notify-v1` | 客户端要知道"用户空闲了"（锁屏、屏保、上报状态） |
//! | `idle-inhibit` | **看视频时不许锁屏**（这是之前的一个真 bug） |
//! | `pointer-constraints` + `relative-pointer` | 游戏/3D 软件的指针锁定与相对位移 |
//! | `keyboard-shortcuts-inhibit` | 虚拟机/远程桌面里快捷键不被宿主抢 |
//! | `primary-selection` | 终端里的中键粘贴 |
//! | `ext-data-control` + `wlr-data-control` | `wl-copy`/`wl-paste`、剪贴板管理器（不需要焦点）|
//! | `xdg-activation` | 点链接/从托盘唤起已有窗口时能真的提到前面 |
//! | `xdg-decoration` | 客户端询问装饰归属（我们一律回"你自己画"） |
//! | `xwayland-keyboard-grab` | X11 游戏抓键盘 |

use smithay::{
    input::pointer::PointerHandle,
    reexports::wayland_server::{protocol::wl_surface::WlSurface, Resource},
    wayland::{
        idle_inhibit::IdleInhibitHandler,
        idle_notify::IdleNotifierHandler,
        keyboard_shortcuts_inhibit::KeyboardShortcutsInhibitHandler,
        pointer_constraints::PointerConstraintsHandler,
        selection::primary_selection::PrimarySelectionHandler,
        shell::xdg::{decoration::XdgDecorationHandler, ToplevelSurface},
        xdg_activation::XdgActivationHandler,
    },
};

use crate::state::Mojia;

/// 创建这批协议需要的全局对象（在 main 里调用一次）
pub fn init(state: &mut Mojia, loop_handle: smithay::reexports::calloop::LoopHandle<'static, Mojia>) {
    use smithay::wayland::{
        idle_inhibit::IdleInhibitManagerState,
        idle_notify::IdleNotifierState,
        keyboard_shortcuts_inhibit::KeyboardShortcutsInhibitState,
        pointer_constraints::PointerConstraintsState,
        relative_pointer::RelativePointerManagerState,
        xwayland_keyboard_grab::XWaylandKeyboardGrabState,
    };

    init_data_control(state);

    let dh = state.display_handle.clone();
    state.idle_inhibit_manager = Some(IdleInhibitManagerState::new::<Mojia>(&dh));
    state.idle_notifier = Some(IdleNotifierState::new(&dh, loop_handle));
    state.pointer_constraints_state = Some(PointerConstraintsState::new::<Mojia>(&dh));
    state.relative_pointer_state = Some(RelativePointerManagerState::new::<Mojia>(&dh));
    state.keyboard_shortcuts_inhibit_state = Some(KeyboardShortcutsInhibitState::new::<Mojia>(&dh));
    state.xwayland_keyboard_grab_state = Some(XWaylandKeyboardGrabState::new::<Mojia>(&dh));
    tracing::info!("已启用：idle-notify / idle-inhibit / pointer-constraints / relative-pointer / \
                    keyboard-shortcuts-inhibit / primary-selection / xdg-activation / xdg-decoration / \
                    xwayland-keyboard-grab");
}

// ---------------------------------------------------------------- idle inhibit

/// 剪贴板管理（`ext-data-control-v1` + `zwlr-data-control-v1`）。
///
/// 这两个协议让**不需要键盘焦点**的客户端也能读写剪贴板 —— `wl-paste --watch`、
/// 剪贴板历史、密码管理器都靠它。没有它，`wl-copy` 直接连不上，终端里的
/// `Ctrl+Shift+C/V` 之外的复制粘贴全废。
///
/// 两份实现（新标准 `ext-`、老标准 `zwlr-`）都开：`wl-clipboard` 2.2 起
/// 优先 `ext-`，旧版本只认 `zwlr-`，两个都被 smithay 桥接到同一份
/// `wl_data_device` 状态上，所以**不会出现两份剪贴板**。
fn init_data_control(state: &mut Mojia) {
    use smithay::wayland::selection::{
        ext_data_control::{DataControlState as ExtState, DataControlHandler as ExtHandler},
        wlr_data_control::{DataControlHandler as WlrHandler, DataControlState as WlrState},
    };

    let dh = state.display_handle.clone();
    state.data_control_state = Some(ExtState::new::<Mojia, _>(
        &dh,
        Some(&state.primary_selection_state),
        |_| true,
    ));
    state.wlr_data_control_state = Some(WlrState::new::<Mojia, _>(
        &dh,
        Some(&state.primary_selection_state),
        |_| true,
    ));

    // 编译期断言：两个 trait 都实现过（缺一个这里就报错）
    fn _assert_traits<T: ExtHandler + WlrHandler>() {}
    _assert_traits::<Mojia>();

    tracing::info!("已启用：ext-data-control / wlr-data-control（wl-copy / wl-paste / 剪贴板管理器）");
}

impl smithay::wayland::selection::ext_data_control::DataControlHandler for Mojia {
    fn data_control_state(&self) -> &smithay::wayland::selection::ext_data_control::DataControlState {
        self.data_control_state
            .as_ref()
            .expect("ext-data-control 未初始化（init_data_control 没跑？）")
    }
}

impl smithay::wayland::selection::wlr_data_control::DataControlHandler for Mojia {
    fn data_control_state(&self) -> &smithay::wayland::selection::wlr_data_control::DataControlState {
        self.wlr_data_control_state
            .as_ref()
            .expect("wlr-data-control 未初始化（init_data_control 没跑？）")
    }
}

impl IdleInhibitHandler for Mojia {
    fn inhibit(&mut self, surface: WlSurface) {
        if !self.inhibited_surfaces.contains(&surface) {
            tracing::debug!("客户端请求禁止空闲（看视频/演示）");
            self.inhibited_surfaces.push(surface);
        }
        self.sync_idle_inhibit();
    }

    fn uninhibit(&mut self, surface: WlSurface) {
        self.inhibited_surfaces.retain(|item| item != &surface);
        self.sync_idle_inhibit();
    }
}

// ---------------------------------------------------------------- idle notify

impl IdleNotifierHandler for Mojia {
    fn idle_notifier_state(&mut self) -> &mut smithay::wayland::idle_notify::IdleNotifierState<Self> {
        self.idle_notifier.as_mut().expect("idle notifier 未初始化")
    }
}

// ---------------------------------------------------------------- 指针约束

impl PointerConstraintsHandler for Mojia {
    fn new_constraint(&mut self, surface: &WlSurface, pointer: &PointerHandle<Self>) {
        // 只有"当前有指针焦点的表面"才能激活约束，否则客户端可以偷偷锁指针
        let focused = pointer
            .current_focus()
            .map(|focus| &focus == surface)
            .unwrap_or(false);
        if !focused {
            return;
        }
        smithay::wayland::pointer_constraints::with_pointer_constraint(
            surface,
            pointer,
            |constraint| {
                let Some(constraint) = constraint else {
                    return;
                };
                if !constraint.is_active() {
                    constraint.activate();
                    tracing::debug!("激活指针约束（锁定/限制）");
                }
            },
        );
    }

    fn cursor_position_hint(
        &mut self,
        _surface: &WlSurface,
        pointer: &PointerHandle<Self>,
        location: smithay::utils::Point<f64, smithay::utils::Logical>,
    ) {
        // 客户端告诉我们"锁定前指针应该在哪儿"：直接把光标摆过去
        pointer.set_location(location);
        self.mark_dirty();
    }
}

// ------------------------------------------------ 键盘快捷键抑制（虚拟机用）

impl KeyboardShortcutsInhibitHandler for Mojia {
    fn keyboard_shortcuts_inhibit_state(
        &mut self,
    ) -> &mut smithay::wayland::keyboard_shortcuts_inhibit::KeyboardShortcutsInhibitState {
        self.keyboard_shortcuts_inhibit_state
            .as_mut()
            .expect("keyboard shortcuts inhibit 未初始化")
    }

    fn new_inhibitor(
        &mut self,
        inhibitor: smithay::wayland::keyboard_shortcuts_inhibit::KeyboardShortcutsInhibitor,
    ) {
        // 默认策略：直接激活（虚拟机/远程桌面期望如此）。
        // 更保守的做法是弹窗问用户，这里先不做。
        inhibitor.activate();
        let surface = inhibitor.wl_surface().clone();
        if !self.shortcut_inhibitors.contains(&surface) {
            self.shortcut_inhibitors.push(surface);
        }
        tracing::debug!(
            surface = ?inhibitor.wl_surface().id().protocol_id(),
            "客户端抑制了合成器快捷键（虚拟机/远程桌面）"
        );
    }

    fn inhibitor_destroyed(
        &mut self,
        inhibitor: smithay::wayland::keyboard_shortcuts_inhibit::KeyboardShortcutsInhibitor,
    ) {
        let surface = inhibitor.wl_surface().clone();
        self.shortcut_inhibitors.retain(|item| item != &surface);
    }
}

/// 当前键盘焦点是否被"禁止合成器快捷键"
impl Mojia {
    pub fn shortcuts_inhibited(&self) -> bool {
        use smithay::utils::IsAlive;
        let Some(focus) = self.seat.get_keyboard().and_then(|kbd| kbd.current_focus()) else {
            return false;
        };
        self.shortcut_inhibitors
            .iter()
            .any(|surface| surface.alive() && surface == &focus)
    }
}

// ---------------------------------------------------------------- 主选区

impl PrimarySelectionHandler for Mojia {
    fn primary_selection_state(&self) -> &smithay::wayland::selection::primary_selection::PrimarySelectionState {
        &self.primary_selection_state
    }
}

// ---------------------------------------------------------------- 激活协议

impl XdgActivationHandler for Mojia {
    fn activation_state(&mut self) -> &mut smithay::wayland::xdg_activation::XdgActivationState {
        &mut self.activation_state
    }

    fn request_activation(
        &mut self,
        _token: smithay::wayland::xdg_activation::XdgActivationToken,
        _token_data: smithay::wayland::xdg_activation::XdgActivationTokenData,
        surface: WlSurface,
    ) {
        // 客户端请求把某个表面提到前面：找到窗口并聚焦（跨工作区也会切过去）
        let Some(window) = self.window_for_surface(&surface) else {
            return;
        };
        if let Some(id) = self.id_of(&window) {
            if let Some(entry) = self.entry(id) {
                let workspace = entry.managed.workspace;
                if workspace != self.workspaces.active() {
                    self.switch_workspace(workspace);
                }
            }
        }
        self.focus_window(Some(window));
        tracing::debug!("xdg-activation：把窗口提到前面");
    }
}

// ---------------------------------------------------------------- 装饰协商

impl XdgDecorationHandler for Mojia {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        // 我们只给 **X11** 窗口画 SSD；Wayland 客户端请自己画（CSD）
        toplevel.with_pending_state(|state| {
            state.decoration_mode =
                Some(smithay::reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode::ClientSide);
        });
        if toplevel.is_initial_configure_sent() {
            toplevel.send_pending_configure();
        }
    }

    fn request_mode(
        &mut self,
        toplevel: ToplevelSurface,
        _mode: smithay::reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode,
    ) {
        // 无视请求，保持一致（客户端画）
        self.new_decoration(toplevel);
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        self.new_decoration(toplevel);
    }
}

// ---------------------------------------------------------------- X11 键盘抓取

// 用默认实现：`XWaylandKeyboardGrabHandler::grab` 直接 keyboard.set_grab，
// 正是我们想要的行为，不需要覆盖。
// `XWaylandKeyboardGrabHandler` 在 `smithay::wayland::xwayland_keyboard_grab` 下
impl smithay::wayland::xwayland_keyboard_grab::XWaylandKeyboardGrabHandler for Mojia {
    fn keyboard_focus_for_xsurface(&self, surface: &WlSurface) -> Option<WlSurface> {
        // X11 窗口的 wl_surface 与 Wayland 侧同一个类型：找到对应窗口并给它键盘焦点
        let window = self
            .space
            .elements()
            .find(|window| {
                window
                    .x11_surface()
                    .and_then(|x11| x11.wl_surface())
                    .map(|candidate| &candidate == surface)
                    .unwrap_or(false)
            })
            .cloned()?;
        use smithay::wayland::seat::WaylandFocus;
        window.wl_surface().map(|surface| surface.into_owned())
    }
}

/// 把"有没有客户端在抑制空闲"同步给 ext-idle-notify
///
/// 注意：抑制是**合成器层面**的概念。`ext-idle-notify` 的客户端只想"收到空闲通知"，
/// 而 `idle-inhibit` 的客户端要求"别算我空闲"。两件事都要，所以这里统一判断：
/// 只要还有活着的 inhibitor，就把 notifier 标记为 inhibited。
impl Mojia {
    pub fn sync_idle_inhibit(&mut self) {
        use smithay::utils::IsAlive;
        self.inhibited_surfaces.retain(|surface| surface.alive());
        let inhibited = !self.inhibited_surfaces.is_empty();
        if let Some(notifier) = self.idle_notifier.as_mut() {
            notifier.set_is_inhibited(inhibited);
        }
        if let Some(seat) = self.seat.get_keyboard().map(|_| self.seat.clone()) {
            if let Some(notifier) = self.idle_notifier.as_mut() {
                notifier.notify_activity(&seat);
            }
        }
        tracing::debug!(inhibited, "空闲抑制状态");
    }

    /// 给 ext-idle-notify 上报"有活动"
    pub fn notify_activity(&mut self) {
        if let Some(seat) = self.seat.get_keyboard().map(|_| self.seat.clone()) {
            if let Some(notifier) = self.idle_notifier.as_mut() {
                notifier.notify_activity(&seat);
            }
        }
    }

    /// 有客户端在抑制空闲吗（自动锁屏要让路）
    pub fn idle_inhibited(&mut self) -> bool {
        use smithay::utils::IsAlive;
        self.inhibited_surfaces.retain(|surface| surface.alive());
        !self.inhibited_surfaces.is_empty()
    }
}
