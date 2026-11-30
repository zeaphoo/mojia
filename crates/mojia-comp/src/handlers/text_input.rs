//! 输入法：`zwp_text_input_v3` + `zwp_input_method_v2` 服务端。
//!
//! # 这两条协议是怎么配合的
//!
//! ```text
//!   应用（GTK/Qt/Electron）              输入法进程（mojia-ime-wayland）
//!         │  zwp_text_input_v3                  │  zwp_input_method_v2
//!         │  enable / set_content_type /        │  activate / deactivate
//!         │  set_surrounding_text / commit      │  commit_string / preedit_string
//!         ▼                                     ▼
//!   ┌──────────────────────────────────────────────────────┐
//!   │ 合成器：text-input 焦点 == 键盘焦点；input-method     │
//!   │ 的 commit/preedit 直接写进聚焦的 text-input           │
//!   └──────────────────────────────────────────────────────┘
//! ```
//!
//! 合成器不解析任何输入法逻辑，它只做三件事：
//!
//! 1. **把键盘焦点和 text-input 焦点绑在一起**（smithay 在 `wl_keyboard.enter`
//!    里自动做），并在焦点变化时 `activate`/`deactivate` 输入法；
//! 2. **把键盘交给输入法**：IME `grab_keyboard` 后，按键不再发给应用，而是走
//!    `zwp_input_method_keyboard_grab_v2`；输入法处理完再通过 `commit_string`
//!    把结果写回应用 —— 这正是"拼音在输入法里、字符在应用里"的实现方式；
//! 3. **给候选窗一个位置**：IME 用 `get_input_popup_surface` 拿一个 popup surface，
//!    我们按照光标矩形（`text_input_rectangle`）把它摆在文字下面。
//!
//! 没有私有 IPC，没有"合成器替输入法渲染候选窗"的耦合：输入法是一个普通的
//! Wayland 客户端，和 fcitx5 / ibus 走的是同一套协议。

use smithay::{
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Point, Rectangle},
    wayland::input_method::{InputMethodHandler, PopupSurface},
};

use crate::state::Mojia;

/// 候选窗的水平和输出边缘留白（逻辑像素）
const POPUP_MARGIN: i32 = 4;

/// 输入法的候选窗（`zwp_input_popup_surface_v2`）。
///
/// 它不是一个窗口：没有标题栏、不进工作区、不进 Alt-Tab。
#[derive(Debug, Clone)]
pub struct ImePopup {
    pub surface: PopupSurface,
}

impl ImePopup {
    pub fn wl_surface(&self) -> &WlSurface {
        self.surface.wl_surface()
    }

    /// 候选窗左上角的**输出内逻辑坐标**。
    ///
    /// 位置 = 父窗口位置 + 父窗口几何偏移 + 光标矩形，再往下挪一个文字高度。
    /// 每帧重新算：窗口拖动/滚动时不需要谁去通知我们"该重算了"。
    pub fn location(&self, state: &Mojia) -> Option<Point<i32, Logical>> {
        let parent = self.surface.get_parent()?;
        let window = state.window_for_surface(&parent.surface)?;
        let window_loc = state.space.element_location(&window)?;
        let geometry = window.geometry();
        let rect = self.surface.text_input_rectangle();

        let mut location = window_loc - geometry.loc + parent.location.loc + rect.loc;
        // 贴着光标下沿，别压住正在输入的那一行
        location.y += rect.size.h.max(0) + POPUP_MARGIN;
        Some(location)
    }
}

impl InputMethodHandler for Mojia {
    fn new_popup(&mut self, surface: PopupSurface) {
        tracing::debug!("输入法候选窗已挂到当前焦点窗口");
        self.ime_popup = Some(ImePopup { surface });
        self.mark_dirty();
    }

    fn dismiss_popup(&mut self, surface: PopupSurface) {
        if self.ime_popup.as_ref().is_some_and(|popup| popup.surface == surface) {
            self.ime_popup = None;
            self.mark_dirty();
        }
    }

    fn popup_repositioned(&mut self, surface: PopupSurface) {
        // 迭代器/滚动都会让 text_input_rectangle 变化；位置每帧重算，
        // 这里只需要把新的 popup 句柄换进来并请求重绘。
        tracing::trace!(location = ?surface.location(), "候选窗位置更新");
        self.ime_popup = Some(ImePopup { surface });
        self.mark_dirty();
    }

    fn parent_geometry(&self, parent: &WlSurface) -> Rectangle<i32, Logical> {
        let Some(window) = self.window_for_surface(parent) else {
            return Rectangle::default();
        };
        let location = self.space.element_location(&window).unwrap_or_default();
        let geometry = window.geometry();
        Rectangle::new(location - geometry.loc, geometry.size)
    }
}

// 两个全局都在 `Mojia::new` 里创建（不需要 loop handle），delegate 宏在
// handlers/mod.rs 里声明。

impl Mojia {
    /// 输入法抓了键盘，但当前**没有活跃的 text-input**。
    ///
    /// 两种典型情况：X11（XWayland）应用根本没有 text-input-v3；焦点在应用里
    /// 一个非文本控件上。smithay 的键盘抓取是"装上就一直生效"，此时如果不干预，
    /// 按键会全部送给输入法然后被丢掉。所以由合成器直接投递给焦点表面。
    pub fn ime_swallows_keys(&self) -> bool {
        use smithay::wayland::{input_method::InputMethodSeat, text_input::TextInputSeat};

        if !self.seat.input_method().keyboard_grabbed() {
            return false;
        }
        let mut active = false;
        self.seat
            .text_input()
            .with_active_text_input(|_, _| active = true);
        !active
    }

    /// 绕开输入法的键盘抓取，直接把按键送给焦点表面。
    pub fn forward_key_past_ime(
        &mut self,
        key: smithay::input::keyboard::KeysymHandle<'_>,
        key_state: smithay::backend::input::KeyState,
        serial: smithay::utils::Serial,
        time: u32,
        modifiers: &smithay::input::keyboard::ModifiersState,
    ) {
        use smithay::input::keyboard::KeyboardTarget;

        let seat = self.seat.clone();
        let Some(focus) = seat.get_keyboard().and_then(|kbd| kbd.current_focus()) else {
            return;
        };
        // 先同步修饰键状态，再发按键：客户端拿到 KeyPress 时会读自己缓存的 mods。
        KeyboardTarget::<Mojia>::modifiers(&focus, &seat, self, *modifiers, serial);
        KeyboardTarget::<Mojia>::key(&focus, &seat, self, key, key_state, serial, time);
    }
}
