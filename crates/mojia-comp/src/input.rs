//! 输入分发：libinput/winit 事件 → Seat。
//!
//! 分发优先级（设计见 docs/02-architecture.md §9）：
//!   合成器内部 grab（拖动/缩放） > Shell（M2 起） > 客户端

use smithay::{
    backend::input::{
        AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, InputBackend, InputEvent,
        KeyState, KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent,
    },
    input::{
        keyboard::{keysyms, FilterResult, Keysym},
        pointer::{
            AxisFrame, ButtonEvent, Focus, GrabStartData as PointerGrabStartData, MotionEvent,
        },
    },
    utils::{Logical, Point, Rectangle, SERIAL_COUNTER},
};

use crate::{
    grabs::resize_grab::ResizeEdge,
    grabs::{MoveWindowGrab, ResizeWindowGrab},
    state::Mojia,
};

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;

impl Mojia {
    pub fn process_input_event<I: InputBackend>(&mut self, event: InputEvent<I>) {
        match event {
            InputEvent::Keyboard { event, .. } => {
                self.on_keyboard::<I>(&event);
            }
            InputEvent::PointerMotionAbsolute { event, .. } => {
                self.on_pointer_motion_absolute::<I>(&event);
            }
            InputEvent::PointerButton { event, .. } => {
                let button = event.button_code();
                let state = event.state();
                let time = event.time_msec();
                self.on_pointer_button(button, state, time);
            }
            InputEvent::PointerAxis { event, .. } => {
                self.on_pointer_axis::<I>(&event);
            }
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
        tracing::trace!(
            keycode = keycode.raw(),
            ?key_state,
            focused = keyboard.current_focus().is_some(),
            "键盘事件"
        );
        keyboard.input::<(), _>(self, keycode, key_state, serial, time, |state, modifiers, key| {
            let mod_active = state.mod_key.is_active(modifiers);
            tracing::trace!(
                ?modifiers,
                sym = key.modified_sym().raw(),
                mod_key = state.mod_key.label(),
                mod_active,
                "键盘 filter"
            );
            if key_state == KeyState::Pressed && mod_active {
                let sym = key.modified_sym();
                // 合成器级快捷键（M1 会换成可配置的 shortcut registry）
                if sym == Keysym::from(keysyms::KEY_q) {
                    state.close_focused();
                    return FilterResult::Intercept(());
                }
                if sym == Keysym::from(keysyms::KEY_Tab) {
                    state.focus_next_window();
                    return FilterResult::Intercept(());
                }
                if sym == Keysym::from(keysyms::KEY_Escape) {
                    tracing::info!("收到 Super+Escape，退出合成器");
                    state.loop_signal.stop();
                    return FilterResult::Intercept(());
                }
            }
            FilterResult::Forward
        });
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
        let serial = SERIAL_COUNTER.next_serial();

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

        if button_state == ButtonState::Pressed && !pointer.is_grabbed() {
            let location: Point<f64, Logical> = pointer.current_location();

            match self.window_under(location) {
                Some((window, _render_location)) => {
                    // 注意：element_under 返回的是"渲染位置"（含 CSD 阴影留白偏移），
                    // 窗口几何必须用 element_location，否则拖动会跳变
                    let Some(window_location) = self.space.element_location(&window) else {
                        return;
                    };
                    self.focus_window(Some(window.clone()));

                    let start_data = PointerGrabStartData {
                        focus: None,
                        button,
                        location,
                    };

                    // Super + 左键拖动 = 移动；Super + 右键拖动 = 从右下角缩放
                    let mod_active = self.mod_key.is_active(&modifiers);
                    if mod_active && button == BTN_LEFT {
                        tracing::debug!(location = ?location, "修饰键+左键：开始拖动窗口");
                        pointer.set_grab(
                            self,
                            MoveWindowGrab {
                                start_data,
                                window,
                                initial_window_location: window_location,
                            },
                            serial,
                            Focus::Clear,
                        );
                    } else if mod_active && button == BTN_RIGHT {
                        tracing::debug!(location = ?location, "修饰键+右键：开始缩放窗口");
                        let geometry = self
                            .space
                            .element_geometry(&window)
                            .unwrap_or_else(|| Rectangle::new(window_location, (400, 300).into()));
                        let grab = ResizeWindowGrab::start(
                            start_data,
                            window,
                            ResizeEdge::BOTTOM_RIGHT,
                            Rectangle::new(window_location, geometry.size),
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
            // 手指离开时显式 stop，客户端的惯性滚动才会停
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

    // ---------------------------------------------------------------- 待实现

    /// M0 未处理：触摸、手势、平板。留接口避免以后改动调用方。
    pub fn pointer_location(&self) -> Option<Point<f64, Logical>> {
        self.seat.get_pointer().map(|p| p.current_location())
    }
}
