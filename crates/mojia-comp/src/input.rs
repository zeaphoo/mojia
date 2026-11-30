//! 输入分发：libinput/winit 事件 → Seat。
//!
//! 分发优先级（设计见 docs/02-architecture.md §9）：
//!   合成器内部 grab（拖动/缩放） > Shell（M2 起） > 客户端

use mojia_wm::SnapZone;
use smithay::{
    backend::input::{
        AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, InputBackend, InputEvent,
        KeyState, KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent,
    },
    input::{
        keyboard::{keysyms, FilterResult, Keysym, ModifiersState},
        pointer::{
            AxisFrame, ButtonEvent, Focus, GrabStartData as PointerGrabStartData, MotionEvent,
            RelativeMotionEvent,
        },
    },
    utils::{Logical, Point, SERIAL_COUNTER},
};

use crate::{
    convert,
    grabs::resize_grab::ResizeEdge,
    grabs::{MoveWindowGrab, ResizeWindowGrab},
    state::Mojia,
};

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;

impl Mojia {
    pub fn process_input_event<I: InputBackend>(&mut self, event: InputEvent<I>) {
        // 任何输入都重置空闲计时（包括锁定期间的输入：锁屏里动鼠标不该算"我走了"）
        self.last_activity = std::time::Instant::now();
        // 同时告诉 ext-idle-notify 的客户端"用户还在"
        self.notify_activity();
        match event {
            InputEvent::Keyboard { event, .. } => self.on_keyboard::<I>(&event),
            InputEvent::PointerMotionAbsolute { event, .. } => {
                self.on_pointer_motion_absolute::<I>(&event)
            }
            InputEvent::PointerButton { event, .. } => {
                let button = event.button_code();
                let state = event.state();
                let time = event.time_msec();
                self.on_pointer_button(button, state, time);
            }
            InputEvent::PointerAxis { event, .. } => self.on_pointer_axis::<I>(&event),
            _ => {}
        }
    }

    // ---------------------------------------------------------------- 键盘

    fn on_keyboard<I: InputBackend>(&mut self, event: &I::KeyboardKeyEvent) {
        let serial = SERIAL_COUNTER.next_serial();
        let time = event.time_msec();
        let key_state = event.state();
        let keycode = event.key_code();

        let keyboard = self.seat.get_keyboard().unwrap();
        keyboard.input::<(), _>(self, keycode, key_state, serial, time, |state, modifiers, key| {
            let sym = key.raw_latin_sym_or_raw_current_sym();

            // ---- 锁定期间：合成器快捷键全部失效，按键只喂给锁屏界面 ----
            // 注意这里是**空过滤**而不是拦截：密码要能打进密码框。
            // 也不特批"退出"快捷键 —— 锁屏能被键盘绕过的锁屏没有意义。
            if state.locked {
                tracing::debug!(?sym, ?key_state, "锁定中：按键转发给锁屏");
                return FilterResult::Forward;
            }

            // ---- 窗口切换器打开期间：键盘由合成器独占 ----
            if state.switcher.is_some() {
                if let Some(sym) = sym {
                    if key_state == KeyState::Released {
                        // 松开修饰键 = 提交（这是 Alt-Tab 的标准手感）
                        if state.mod_key.matches_keysym(sym) {
                            state.commit_switcher();
                            return FilterResult::Intercept(());
                        }
                        return FilterResult::Forward;
                    }
                    match sym.raw() {
                        keysyms::KEY_Escape => {
                            state.cancel_switcher();
                            return FilterResult::Intercept(());
                        }
                        keysyms::KEY_Return | keysyms::KEY_KP_Enter => {
                            state.commit_switcher();
                            return FilterResult::Intercept(());
                        }
                        keysyms::KEY_Tab => {
                            state.open_or_advance_switcher(!modifiers.shift);
                            return FilterResult::Intercept(());
                        }
                        _ => return FilterResult::Forward,
                    }
                }
                return FilterResult::Forward;
            }

            if key_state != KeyState::Pressed {
                return FilterResult::Forward;
            }

            // 客户端（虚拟机/远程桌面）请求独占键盘时，合成器快捷键一律让路
            if state.shortcuts_inhibited() {
                return FilterResult::Forward;
            }

            // 有 popup grab 时，Esc 由合成器负责关掉菜单
            // （不依赖客户端自己处理，也不允许它漏到下面的窗口）
            if key.modified_sym() == Keysym::from(keysyms::KEY_Escape) && state.active_popup.is_some()
            {
                tracing::debug!("Esc 关闭 popup");
                state.dismiss_active_popup();
                return FilterResult::Intercept(());
            }

            if !state.mod_key.is_active(modifiers) {
                // 走到这里说明按键该交给应用。但输入法一旦抓了键盘，
                // smithay 会把所有键都送给输入法 —— 包括 X11 应用这种
                // 根本没有 text-input-v3 的客户端。所以在没有"活跃的
                // text-input"时自己投递，别让按键凭空消失。
                if state.ime_swallows_keys() {
                    state.forward_key_past_ime(key, key_state, serial, time, modifiers);
                    return FilterResult::Intercept(());
                }
                return FilterResult::Forward;
            }
            // 用"未加 Shift 的符号"匹配，这样 Mod+Shift+1 也能命中数字
            let Some(sym) = key.raw_latin_sym_or_raw_current_sym() else {
                return FilterResult::Forward;
            };
            tracing::trace!(sym = sym.raw(), ?modifiers, "快捷键");
            if state.handle_shortcut(sym, modifiers) {
                FilterResult::Intercept(())
            } else if state.ime_swallows_keys() {
                state.forward_key_past_ime(key, key_state, serial, time, modifiers);
                FilterResult::Intercept(())
            } else {
                FilterResult::Forward
            }
        });
    }

    /// 合成器级快捷键。M1 还是硬编码表，M2 会换成可配置的 registry。
    fn handle_shortcut(&mut self, sym: Keysym, modifiers: &ModifiersState) -> bool {
        let raw = sym.raw();
        let shift = modifiers.shift;

        match raw {
            keysyms::KEY_q => self.close_focused(),
            keysyms::KEY_h => {
                if let Some(id) = self.focused_id() {
                    self.toggle_minimize(id);
                }
            }
            keysyms::KEY_Tab => self.open_or_advance_switcher(!shift),
            keysyms::KEY_a => self.toggle_overview(),
            keysyms::KEY_l => self.set_locked(true),
            keysyms::KEY_Escape => {
                tracing::info!("收到退出快捷键，合成器退出");
                self.loop_signal.stop();
            }
            keysyms::KEY_Left => self.snap_focused(SnapZone::LeftHalf),
            keysyms::KEY_Right => self.snap_focused(SnapZone::RightHalf),
            keysyms::KEY_Up => self.snap_focused(SnapZone::Maximized),
            keysyms::KEY_Down => self.unsnap_focused(),
            keysyms::KEY_Page_Up => self.cycle_workspace(false),
            keysyms::KEY_Page_Down => self.cycle_workspace(true),
            keysyms::KEY_1..=keysyms::KEY_9 => {
                let index = (raw - keysyms::KEY_1) as usize;
                if shift {
                    // Mod+Shift+N：把窗口搬到工作区 N 并跟过去
                    self.move_focused_to_workspace(index);
                } else {
                    self.switch_workspace(index);
                }
            }
            _ => return false,
        }
        true
    }

    // ---------------------------------------------------------------- 指针

    fn on_pointer_motion_absolute<I: InputBackend>(&mut self, event: &I::PointerMotionAbsoluteEvent) {
        let Some(output) = self.space.outputs().next().cloned() else {
            return;
        };
        let Some(output_geo) = self.space.output_geometry(&output) else {
            return;
        };

        let location = event.position_transformed(output_geo.size) + output_geo.loc.to_f64();

        // X11 标题栏悬停高亮（关闭/最大化按钮变色）
        if !self.locked
            && self.update_header_hover(convert::point_to_mj(location.to_i32_round()))
        {
            self.mark_dirty();
        }

        // Dock 自动隐藏：贴到下边缘就唤出，离开就按策略收起
        if self.reveal_dock_if_needed(convert::point_to_mj(location.to_i32_round())) {
            // 唤出这一次移动不再往下传（否则会把焦点从 Dock 上抢走）
            return;
        }

        // Overview 里正在拖动缩略图：只更新位置，不转发给客户端
        if self.overview_drag.is_some() {
            self.update_overview_drag(convert::point_to_mj(location.to_i32_round()));
            return;
        }

        let serial = SERIAL_COUNTER.next_serial();

        // relative-pointer：用绝对位移算相对位移（nested 后端拿不到原始相对事件）
        let delta = location - self.last_pointer_location;
        self.last_pointer_location = location;
        if delta.x != 0.0 || delta.y != 0.0 {
            if let Some(pointer) = self.seat.get_pointer() {
                let under = self.surface_under(location);
                pointer.relative_motion(
                    self,
                    under.clone(),
                    &RelativeMotionEvent {
                        delta,
                        delta_unaccel: delta,
                        utime: (event.time_msec() as u64) * 1000,
                    },
                );
            }
        }

        let pointer = self.seat.get_pointer().unwrap();
        let under = self.surface_under(location);

        pointer.motion(
            self,
            under,
            &MotionEvent {
                location,
                serial,
                time: event.time_msec(),
            },
        );
        pointer.frame(self);
        self.mark_dirty();
    }

    fn on_pointer_button(&mut self, button: u32, button_state: ButtonState, time: u32) {
        let pointer = self.seat.get_pointer().unwrap();
        let serial = SERIAL_COUNTER.next_serial();
        let modifiers = self
            .seat
            .get_keyboard()
            .map(|keyboard| keyboard.modifier_state())
            .unwrap_or_default();

        tracing::debug!(grabbed = pointer.is_grabbed(), ?button_state, button, "指针按键");
        // ---- Overview 里的缩略图拖拽 ----
        if self.overview_open && !pointer.is_grabbed() {
            let location: Point<f64, Logical> = pointer.current_location();
            let pos = convert::point_to_mj(location.to_i32_round());
            match button_state {
                ButtonState::Pressed => {
                    if self.begin_overview_drag(pos) {
                        return;
                    }
                }
                ButtonState::Released => {
                    if self.overview_drag.is_some() {
                        self.finish_overview_drag(pos);
                        return;
                    }
                }
            }
        }

        // ---- 锁定期间：指针只转给锁屏表面 ----
        // 不做"点哪聚焦哪"——锁屏下面的窗口还在 Space 里（只是不渲染），
        // 让它抢到焦点就等于绕过了锁屏。
        if self.locked {
            pointer.button(
                self,
                &ButtonEvent {
                    button,
                    state: button_state,
                    serial,
                    time,
                },
            );
            pointer.frame(self);
            self.mark_dirty();
            return;
        }

        // ---- X11 标题栏：关闭 / 最大化 / 拖动（不是客户端表面，要自己命中测试）----
        if button_state == ButtonState::Pressed && !pointer.is_grabbed() && !self.locked {
            let location: Point<f64, Logical> = pointer.current_location();
            let pos = convert::point_to_mj(location.to_i32_round());
            match self.decoration_under(pos) {
                Some(crate::wm::DecorationHit::Button(window, hit)) => {
                    self.handle_header_click(&window, hit, button, location, serial);
                    return;
                }
                Some(crate::wm::DecorationHit::Resize(window, edge)) => {
                    self.start_x11_resize(&window, edge, button, location, serial);
                    return;
                }
                Some(crate::wm::DecorationHit::Drag(window)) => {
                    self.handle_header_click(
                        &window,
                        crate::decorations::HeaderHit::Titlebar,
                        button,
                        location,
                        serial,
                    );
                    return;
                }
                None => {}
            }
        }

        if button_state == ButtonState::Pressed && !pointer.is_grabbed() {
            let location: Point<f64, Logical> = pointer.current_location();
            let mod_active = self.mod_key.is_active(&modifiers);
            tracing::debug!(
                ?location,
                mod_active,
                under = ?self.hit_test(location).map(|hit| match hit {
                    crate::state::Hit::Window { .. } => "window",
                    crate::state::Hit::Layer { .. } => "layer",
                }),
                pointer_focus = ?pointer.current_focus().map(|s| format!("{s:?}")),
                "按下：命中测试"
            );

            match self.window_under(location) {
                Some((window, _render_location)) => {
                    self.focus_window(Some(window.clone()));

                    // 注意：element_under 返回"渲染位置"（含 CSD 阴影偏移），
                    // 窗口几何必须用 element_location。
                    let Some(window_location) = self.space.element_location(&window) else {
                        return;
                    };

                    let start_data = PointerGrabStartData {
                        focus: None,
                        button,
                        location,
                    };

                    if mod_active && button == BTN_LEFT {
                        // 吸附中的窗口先脱开（恢复原尺寸），再跟手拖动
                        let cursor = convert::point_to_mj(location.to_i32_round());
                        let initial = self
                            .begin_window_move(&window, cursor)
                            .unwrap_or(convert::point_to_mj(window_location));
                        tracing::debug!(?initial, "修饰键+左键：开始拖动窗口");
                        pointer.set_grab(
                            self,
                            MoveWindowGrab {
                                start_data,
                                window,
                                initial_window_location: convert::point_from_mj(initial),
                            },
                            serial,
                            Focus::Clear,
                        );
                    } else if mod_active && button == BTN_RIGHT {
                        // 缩放前先脱开吸附状态，否则几何会打架
                        if let Some(id) = self.id_of(&window) {
                            self.unsnap_window(id);
                        }
                        let rect = self
                            .id_of(&window)
                            .and_then(|id| self.entry(id).map(|entry| entry.managed.rect))
                            .unwrap_or_else(|| {
                                mojia_geom::Rect::new(
                                    window_location.x,
                                    window_location.y,
                                    window.geometry().size.w.max(1),
                                    window.geometry().size.h.max(1),
                                )
                            });
                        tracing::debug!(%rect, "修饰键+右键：开始缩放窗口");
                        let grab = ResizeWindowGrab::start(
                            start_data,
                            window,
                            ResizeEdge::BOTTOM_RIGHT,
                            convert::rect_from_mj(rect),
                        );
                        pointer.set_grab(self, grab, serial, Focus::Clear);
                    }
                }
                None => {
                    self.focus_window(None);
                }
            }
        }

        pointer.button(
            self,
            &ButtonEvent {
                button,
                state: button_state,
                serial,
                time,
            },
        );
        pointer.frame(self);
        self.mark_dirty();
    }

    fn on_pointer_axis<I: InputBackend>(&mut self, event: &I::PointerAxisEvent) {
        let source = event.source();

        let horizontal = event
            .amount(Axis::Horizontal)
            .unwrap_or_else(|| event.amount_v120(Axis::Horizontal).unwrap_or(0.0) * 15.0 / 120.0);
        let vertical = event
            .amount(Axis::Vertical)
            .unwrap_or_else(|| event.amount_v120(Axis::Vertical).unwrap_or(0.0) * 15.0 / 120.0);

        let mut frame = AxisFrame::new(event.time_msec()).source(source);
        if horizontal != 0.0 {
            frame = frame.value(Axis::Horizontal, horizontal);
            if let Some(v120) = event.amount_v120(Axis::Horizontal) {
                frame = frame.v120(Axis::Horizontal, v120 as i32);
            }
        }
        if vertical != 0.0 {
            frame = frame.value(Axis::Vertical, vertical);
            if let Some(v120) = event.amount_v120(Axis::Vertical) {
                frame = frame.v120(Axis::Vertical, v120 as i32);
            }
        }
        if source == AxisSource::Finger {
            if event.amount(Axis::Horizontal) == Some(0.0) {
                frame = frame.stop(Axis::Horizontal);
            }
            if event.amount(Axis::Vertical) == Some(0.0) {
                frame = frame.stop(Axis::Vertical);
            }
        }

        let pointer = self.seat.get_pointer().unwrap();
        pointer.axis(self, frame);
        pointer.frame(self);
    }

}
