//! `zwp_input_method_v2` 客户端：把按键喂给 `Session`，把结果写回应用。
//!
//! ```text
//! 应用 ──text-input-v3──► 合成器 ──input-method-v2──► 本进程
//!    ▲                        │                          │
//!    └──── commit_string ─────┴──── set_preedit_string ───┘
//! ```
//!
//! 这个前端只做"协议翻译"和"候选窗"，所有输入法逻辑在 `mojia-ime-session`，
//! 和 IBus 前端共用同一份实现。

use std::os::fd::OwnedFd;

use wayland_client::{
    globals::{registry_queue_init, GlobalListContents},
    protocol::{wl_compositor, wl_registry, wl_seat, wl_shm, wl_surface},
    Connection, Dispatch, EventQueue, Proxy, QueueHandle,
};
use wayland_protocols_misc::zwp_input_method_v2::client::{
    zwp_input_method_keyboard_grab_v2 as grab, zwp_input_method_manager_v2 as im_manager,
    zwp_input_method_v2 as im, zwp_input_popup_surface_v2 as im_popup,
};
use xkbcommon::xkb::{Context as XkbContext, KeyDirection, Keymap, State as XkbState};

use mojia_ime_session::{Action, Session, View};

use crate::popup::CandidatePopup;

// IBus modifier bits; the core was written against IBus key events, so the
// Wayland frontend feeds it exactly the same shape.
const MOD_SHIFT: u32 = 1 << 0;
const MOD_LOCK: u32 = 1 << 1;
const MOD_CONTROL: u32 = 1 << 2;
const MOD_MOD1: u32 = 1 << 3;
const MOD_MOD4: u32 = 1 << 6;
const MOD_RELEASE: u32 = 1 << 30;

/// Wayland `zwp_text_input_v3.content_hint` bits we care about.
const PURPOSE_PASSWORD: u32 = 8;
const PURPOSE_PIN: u32 = 9;

pub struct App {
    session: Session,
    page_size: usize,

    im: im::ZwpInputMethodV2,
    /// 键盘抓取对象：必须一直持有，drop 掉就等于放弃键盘。
    #[allow(dead_code)]
    keyboard: Option<grab::ZwpInputMethodKeyboardGrabV2>,
    popup: Option<CandidatePopup>,

    #[allow(dead_code)]
    shm: wl_shm::WlShm,
    qh: QueueHandle<App>,

    xkb_context: XkbContext,
    xkb_keymap: Option<Keymap>,
    xkb_state: Option<XkbState>,
    /// Effective modifier bits as last reported by the compositor.
    mods: u32,

    /// Number of `done` events received: this is the serial `commit` expects.
    done_count: u32,
    /// Whether the compositor considers us active for a focused text field.
    activated: bool,
    /// Last snapshot sent, to avoid redundant commits on every key.
    last_view: View,
    exit: bool,
}

impl App {
    pub fn new(
        session: Session,
        conn: &Connection,
    ) -> anyhow::Result<(Self, EventQueue<Self>)> {
        let page_size = session.page_size();
        let (globals, queue) = registry_queue_init::<App>(conn)?;
        let qh = queue.handle();

        let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=9, ())?;
        let compositor: wl_compositor::WlCompositor = globals.bind(&qh, 4..=6, ())?;
        let shm: wl_shm::WlShm = globals.bind(&qh, 1..=2, ())?;
        let manager: im_manager::ZwpInputMethodManagerV2 = globals.bind(&qh, 1..=1, ())?;

        let im = manager.get_input_method(&seat, &qh, ());
        // 抓键盘是必须的：输入法要靠它拿到按键。没有活跃 text-input 时合成器
        // 会绕开抓取（见 mojia-comp/src/handlers/text_input.rs），所以这里
        // 装上就不用管了。
        let keyboard = im.grab_keyboard(&qh, ());

        let surface = compositor.create_surface(&qh, ());
        let popup_surface = im.get_input_popup_surface(&surface, &qh, ());

        let app = Self {
            session,
            page_size,
            im,
            keyboard: Some(keyboard),
            popup: Some(CandidatePopup::new(surface, popup_surface, shm.clone(), &qh)),
            shm,
            qh,
            xkb_context: XkbContext::new(xkbcommon::xkb::CONTEXT_NO_FLAGS),
            xkb_keymap: None,
            xkb_state: None,
            mods: 0,
            done_count: 0,
            activated: false,
            last_view: View::default(),
            exit: false,
        };
        Ok((app, queue))
    }

    pub fn run(mut self, mut queue: EventQueue<Self>) -> anyhow::Result<()> {
        loop {
            queue.blocking_dispatch(&mut self)?;
            if self.exit {
                return Ok(());
            }
        }
    }

    /// 处理一个硬件按键。
    fn on_key(&mut self, keycode: u32, pressed: bool) {
        if !self.activated {
            return;
        }
        let (Some(keymap), Some(state)) = (self.xkb_keymap.as_ref(), self.xkb_state.as_mut())
        else {
            tracing::debug!("尚未收到 keymap，丢弃按键");
            return;
        };
        let _ = keymap;
        let xkb_key = xkbcommon::xkb::Keycode::new(keycode + 8);
        let direction = if pressed {
            KeyDirection::Down
        } else {
            KeyDirection::Up
        };
        state.update_key(xkb_key, direction);
        let sym = state.key_get_one_sym(xkb_key);

        // Use the effective modifiers from the xkb state we just updated.
        // The compositor's `modifiers` event arrives *after* the key event,
        // so relying on the cached value made Shift presses/releases use the
        // previous event's modifier set. Lock is still taken from the
        // compositor-reported state because it is a server-side latch.
        let xkb_mods = state.serialize_mods(xkbcommon::xkb::STATE_MODS_EFFECTIVE);
        let mut mods = (xkb_mods & (MOD_SHIFT | MOD_CONTROL | MOD_MOD1 | MOD_MOD4))
            | (self.mods & MOD_LOCK);
        if !pressed {
            mods |= MOD_RELEASE;
        }
        let mode_before = self.session.mode().0;
        let action = self.session.key(sym.raw(), mods, pressed);
        let mode_changed = self.session.mode().0 != mode_before;
        match action {
            Action::Forward => {
                // 输入法不认这个键：把它交还应用。协议没有"转发按键"的请求，
                // 所以只能通过"空提交"让应用自己收不到 —— 真正的转发由合成器
                // 在 text-input 不可用时代劳（见 docs/18）。
                if mode_changed {
                    self.flush_ui();
                }
                tracing::trace!(keysym = sym.raw(), "输入法未处理，等待合成器转发");
            }
            Action::Consumed => self.flush_ui(),
            Action::Commit(text) => {
                self.im.set_preedit_string(String::new(), 0, 0);
                self.im.commit_string(text.clone());
                self.commit();
                self.flush_ui();
            }
        }
    }

    /// 把当前 UI 快照写给合成器（只发变化），必要时重画候选窗。
    fn flush_ui(&mut self) {
        let view = self.session.view();
        if view.preedit != self.last_view.preedit || view.preedit_visible != self.last_view.preedit_visible || view.caret != self.last_view.caret {
            let caret = byte_offset(&view.preedit, view.caret as usize) as i32;
            if view.preedit_visible && !view.preedit.is_empty() {
                self.im.set_preedit_string(view.preedit.clone(), caret, caret);
            } else {
                self.im.set_preedit_string(String::new(), 0, 0);
            }
            self.im.commit(self.done_count);
        }

        if view.items != self.last_view.items || view.cursor != self.last_view.cursor {
            if let Some(popup) = self.popup.as_mut() {
                popup.update(&view, self.page_size, &self.qh);
            }
        }
        self.last_view = view;
    }

    fn commit(&mut self) {
        self.im.commit(self.done_count);
    }

    fn reset(&mut self) {
        self.session.reset();
        self.im.set_preedit_string(String::new(), 0, 0);
        self.commit();
        if let Some(popup) = self.popup.as_mut() {
            popup.hide();
        }
        self.last_view = View::default();
    }
}

pub fn byte_offset(text: &str, chars: usize) -> usize {
    text.char_indices()
        .nth(chars)
        .map(|(index, _)| index)
        .unwrap_or(text.len())
}

// ── 协议派发 ────────────────────────────────────────────────────────────

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for App {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: <wl_registry::WlRegistry as Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for App {
    fn event(
        _: &mut Self,
        _: &wl_seat::WlSeat,
        _: <wl_seat::WlSeat as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_compositor::WlCompositor, ()> for App {
    fn event(
        _: &mut Self,
        _: &wl_compositor::WlCompositor,
        _: <wl_compositor::WlCompositor as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_surface::WlSurface, ()> for App {
    fn event(
        _: &mut Self,
        _: &wl_surface::WlSurface,
        _: <wl_surface::WlSurface as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm::WlShm, ()> for App {
    fn event(
        state: &mut Self,
        _: &wl_shm::WlShm,
        event: <wl_shm::WlShm as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_shm::Event::Format { format } = event {
            tracing::debug!(?format, "wl_shm 支持的格式");
            let _ = &state.shm;
        }
    }
}

impl Dispatch<wayland_client::protocol::wl_shm_pool::WlShmPool, ()> for App {
    fn event(
        _: &mut Self,
        _: &wayland_client::protocol::wl_shm_pool::WlShmPool,
        _: <wayland_client::protocol::wl_shm_pool::WlShmPool as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wayland_client::protocol::wl_buffer::WlBuffer, ()> for App {
    fn event(
        _: &mut Self,
        _: &wayland_client::protocol::wl_buffer::WlBuffer,
        _: <wayland_client::protocol::wl_buffer::WlBuffer as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<im_manager::ZwpInputMethodManagerV2, ()> for App {
    fn event(
        _: &mut Self,
        _: &im_manager::ZwpInputMethodManagerV2,
        _: <im_manager::ZwpInputMethodManagerV2 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<im::ZwpInputMethodV2, ()> for App {
    fn event(
        state: &mut Self,
        _: &im::ZwpInputMethodV2,
        event: <im::ZwpInputMethodV2 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use im::Event;
        match event {
            Event::Activate => {
                tracing::info!("输入法激活");
                state.activated = true;
                state.session.reset();
                state.last_view = View::default();
            }
            Event::Deactivate => {
                tracing::info!("输入法停用");
                state.activated = false;
                state.reset();
            }
            Event::SurroundingText { text, cursor, anchor } => {
                tracing::trace!(len = text.len(), cursor, anchor, "附近文本");
            }
            Event::TextChangeCause { cause } => {
                tracing::trace!(?cause, "文本变化原因");
            }
            Event::ContentType { hint, purpose } => {
                // TODO: `hint` 是 bitfield，wayland-scanner 把它生成成
                // `WEnum<..>`，等确认生成形态后再加 HIDDEN_TEXT/SENSITIVE_DATA
                // 判断；purpose 覆盖了 GTK/Qt 的密码框这一主要场景。
                let _ = hint;
                let purpose = match purpose {
                    wayland_client::WEnum::Value(value) => value as u32,
                    wayland_client::WEnum::Unknown(raw) => raw,
                };
                let sensitive = purpose == PURPOSE_PASSWORD || purpose == PURPOSE_PIN;
                if state.session.set_sensitive(sensitive) {
                    tracing::info!("进入密码/PIN 字段：强制 ASCII 并丢弃未完成的组词");
                    state.reset();
                }
            }
            Event::Done => {
                state.done_count += 1;
            }
            Event::Unavailable => {
                tracing::warn!("合成器已经有一个输入法了（同一时间只允许一个）");
                state.exit = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<grab::ZwpInputMethodKeyboardGrabV2, ()> for App {
    fn event(
        state: &mut Self,
        _: &grab::ZwpInputMethodKeyboardGrabV2,
        event: <grab::ZwpInputMethodKeyboardGrabV2 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use grab::Event;
        match event {
            Event::Keymap { format, fd, size } => match format {
                wayland_client::WEnum::Value(format) => state.install_keymap(format, fd, size),
                wayland_client::WEnum::Unknown(raw) => {
                    tracing::warn!(raw, "未知的 keymap 格式")
                }
            },
            Event::Key { key, state: key_state, .. } => {
                let pressed = key_state == wayland_client::WEnum::Value(
                    wayland_client::protocol::wl_keyboard::KeyState::Pressed,
                );
                state.on_key(key, pressed);
            }
            Event::Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                ..
            } => {
                state.mods = mods_depressed | mods_latched | mods_locked;
            }
            Event::RepeatInfo { .. } => {}
            _ => {}
        }
    }
}

impl Dispatch<im_popup::ZwpInputPopupSurfaceV2, ()> for App {
    fn event(
        state: &mut Self,
        _: &im_popup::ZwpInputPopupSurfaceV2,
        event: <im_popup::ZwpInputPopupSurfaceV2 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let im_popup::Event::TextInputRectangle {
            x,
            y,
            width,
            height,
        } = event
        {
            if let Some(popup) = state.popup.as_mut() {
                popup.set_text_rect(x, y, width, height);
            }
        }
    }
}

impl App {
    fn install_keymap(&mut self, format: wl_keyboard::KeymapFormat, fd: OwnedFd, size: u32) {
        if format != wl_keyboard::KeymapFormat::XkbV1 {
            tracing::warn!(?format, "不支持的 keymap 格式");
            return;
        }
        let keymap = match unsafe {
            Keymap::new_from_fd(
                &self.xkb_context,
                fd,
                size as usize,
                xkbcommon::xkb::KEYMAP_FORMAT_TEXT_V1,
                xkbcommon::xkb::KEYMAP_COMPILE_NO_FLAGS,
            )
        } {
            Ok(Some(keymap)) => keymap,
            Ok(None) => {
                tracing::warn!("xkb keymap 解析失败");
                return;
            }
            Err(err) => {
                tracing::warn!(%err, "读取 keymap 失败");
                return;
            }
        };
        self.xkb_state = Some(XkbState::new(&keymap));
        self.xkb_keymap = Some(keymap);
        tracing::debug!("已安装键盘布局");
    }
}

use wayland_client::protocol::wl_keyboard;
