mod compositor;
pub(crate) mod protocols;
pub(crate) mod text_input;
pub(crate) mod screencopy;
mod dmabuf;
pub(crate) mod image_copy_capture;
pub(crate) mod output_management;
mod layer_shell;
mod xdg_shell;
mod xwayland;

use smithay::{
    delegate_data_device, delegate_output, delegate_seat,
    input::{pointer::CursorImageStatus, Seat, SeatHandler, SeatState},
    reexports::wayland_server::{protocol::wl_surface::WlSurface, Resource},
    wayland::{
        output::OutputHandler,
        selection::{
            data_device::{
                set_data_device_focus, ClientDndGrabHandler, DataDeviceHandler, DataDeviceState,
                ServerDndGrabHandler,
            },
            SelectionHandler,
        },
    },
};

use crate::state::Mojia;

impl SeatHandler for Mojia {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seat_state
    }

    fn cursor_image(&mut self, _seat: &Seat<Self>, image: CursorImageStatus) {
        self.cursor_status = image;
        self.pointer_element.set_status(self.cursor_status.clone());
        self.mark_dirty();
    }

    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        let dh = &self.display_handle;
        let client = focused.and_then(|surface| dh.get_client(surface.id()).ok());
        set_data_device_focus(dh, seat, client);
    }
}

delegate_seat!(Mojia);

impl SelectionHandler for Mojia {
    type SelectionUserData = ();
}

impl DataDeviceHandler for Mojia {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}

impl ClientDndGrabHandler for Mojia {}
impl ServerDndGrabHandler for Mojia {}

delegate_data_device!(Mojia);

impl OutputHandler for Mojia {}

delegate_output!(Mojia);

// ---- 一批日常应用会用到的协议：只做 delegate，逻辑在 protocols.rs ----
use smithay::{
    delegate_idle_inhibit, delegate_idle_notify, delegate_keyboard_shortcuts_inhibit,
    delegate_pointer_constraints, delegate_primary_selection, delegate_relative_pointer,
    delegate_xdg_activation, delegate_xdg_decoration, delegate_xwayland_keyboard_grab,
    delegate_ext_data_control,
};

delegate_idle_inhibit!(Mojia);
delegate_idle_notify!(Mojia);
delegate_pointer_constraints!(Mojia);
delegate_relative_pointer!(Mojia);
delegate_keyboard_shortcuts_inhibit!(Mojia);
delegate_primary_selection!(Mojia);
delegate_xdg_activation!(Mojia);
delegate_xdg_decoration!(Mojia);
delegate_xwayland_keyboard_grab!(Mojia);
// 剪贴板管理（不需要焦点的剪贴板读写）：wl-copy / wl-paste / 剪贴板管理器
delegate_ext_data_control!(Mojia);
// 老标准 `zwlr-data-control-v1`：smithay 的宏名就叫 `delegate_data_control`
// （不带 `wlr_` 前缀，和模块名不一致 —— 找它的时候别被绕进去）
smithay::delegate_data_control!(Mojia);

// ---- 输入法：text-input-v3 + input-method-v2 ----
use smithay::{delegate_input_method_manager, delegate_text_input_manager};

delegate_text_input_manager!(Mojia);
delegate_input_method_manager!(Mojia);
