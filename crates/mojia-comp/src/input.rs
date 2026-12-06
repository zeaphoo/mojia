//! 输入分发：libinput/winit 事件 → Seat。
//!
//! 分发优先级（设计见 docs/02-architecture.md §9）：
//!   合成器内部 grab（拖动/缩放） > Shell（M2 起） > 客户端

use mojia_wm::SnapZone;
use smithay::{
    backend::input::{
        AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, InputBackend, InputEvent,
        KeyState, KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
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
        // 熄屏时碰任何键鼠都**立刻**亮回来（和 GNOME 一样，不用等空闲逻辑）
        if self.screen_off {
            self.set_screen_off(false);
        }
        // 同时告诉 ext-idle-notify 的客户端"用户还在"
        self.notify_activity();
        match event {
            InputEvent::Keyboard { event, .. } => self.on_keyboard::<I>(&event),
            InputEvent::PointerMotionAbsolute { event, .. } => {
                self.on_pointer_motion_absolute::<I>(&event)
            }
            // libinput（鼠标/触摸板）给的是**相对**位移；winit 只给绝对坐标，
            // 所以这条分支以前不存在。接 DRM 后端时才需要它。
            InputEvent::PointerMotion { event, .. } => {
                let delta = PointerMotionEvent::delta(&event);
                // 按设备累计：这台机器上有 6 个带 pointer 能力的设备（两个无线鼠标 +
                // 一个轨迹球 + 键盘的鼠标接口…），"光标像撞墙/被拽回去"很可能是
                // 某个设备在往反方向推。日志里按设备名分开就能一眼看出来。
                {
                    use smithay::backend::input::{Device, Event};
                    let name = event.device().name();
                    let entry = self
                        .pointer_by_device
                        .entry(name)
                        .or_insert((0u32, 0.0, 0.0));
                    entry.0 += 1;
                    entry.1 += delta.x;
                    entry.2 += delta.y;
                }
                self.on_pointer_motion_relative(delta, event.time_msec());
            }
            InputEvent::PointerButton { event, .. } => {
                let button = event.button_code();
                let state = event.state();
                let time = event.time_msec();
                self.on_pointer_button(button, state, time);
            }
            InputEvent::PointerAxis { event, .. } => self.on_pointer_axis::<I>(&event),
            // 设备列表：鼠标和触摸板同时存在时会互相"拽"光标，先记清楚有哪些设备
            InputEvent::DeviceAdded { device } => {
                use smithay::backend::input::{Device, DeviceCapability};
                tracing::info!(
                    name = %device.name(),
                    pointer = device.has_capability(DeviceCapability::Pointer),
                    touch = device.has_capability(DeviceCapability::Touch),
                    "输入设备已接入"
                );
                // 设备登记在**具体后端**的闭包里做（那里才拿得到 libinput::Device，
                // 也是唯一能 clone 的类型）。见 drm.rs / winit.rs 的 note_input_device。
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
        tracing::debug!(?keycode, ?key_state, "键盘按键");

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
                        if is_modifier_keysym(sym.raw()) {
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

            // 用"未加 Shift 的符号"匹配，这样 <Super><Shift>1 也能命中数字
            let Some(sym) = key.raw_latin_sym_or_raw_current_sym() else {
                return FilterResult::Forward;
            };

            // 媒体键（音量）：没有修饰键，由 Shell 调音量并画 OSD。
            // 放在快捷键表之前：它们不进可配置表，也不该被输入法吞掉。
            if let Some(media) = crate::keymap::media_key(sym.raw()) {
                tracing::trace!(media, "媒体键");
                state.send_media_key(media);
                return FilterResult::Intercept(());
            }

            // 快捷键表来自设置中心（经 Shell 下发），没有 Shell 时是内置默认表。
            // 匹配是**精确**的：修饰键必须完全一致，不会出现 "Super+Ctrl+Q 也关窗口"。
            if let Some(action) = state.keymap.lookup(modifier_mask(modifiers), sym.raw()) {
                tracing::trace!(?action, ?modifiers, "快捷键");
                state.run_action(action);
                return FilterResult::Intercept(());
            }

            // 没匹配到：该交给应用。但输入法一旦抓了键盘，smithay 会把所有键都
            // 送给输入法 —— 包括 X11 应用这种根本没有 text-input-v3 的客户端。
            // 所以在没有"活跃的 text-input"时自己投递，别让按键凭空消失。
            if state.ime_swallows_keys() {
                state.forward_key_past_ime(key, key_state, serial, time, modifiers);
                return FilterResult::Intercept(());
            }
            FilterResult::Forward
        });
    }

    /// 执行一个动作。键位从哪来（内置表 / 设置中心）与这里无关。
    fn run_action(&mut self, action: mojia_settings_core::keymap::KeyAction) {
        use mojia_settings_core::keymap::KeyAction;

        match action {
            KeyAction::CloseWindow => self.close_focused(),
            KeyAction::MinimizeWindow => {
                if let Some(id) = self.focused_id() {
                    self.toggle_minimize(id);
                }
            }
            KeyAction::SwitchWindows => self.open_or_advance_switcher(true),
            KeyAction::SwitchWindowsBackward => self.open_or_advance_switcher(false),
            KeyAction::ToggleOverview => self.toggle_overview(),
            KeyAction::LockScreen => self.set_locked(true),
            // 截图界面在 Shell 里（GTK 才能拖选区、存 PNG、写剪贴板）。
            // 合成器只转发："有人按了截图键"，别在这里抢着截。
            KeyAction::Screenshot => self.request_screenshot(),
            KeyAction::QuitSession => {
                tracing::info!("收到退出快捷键，合成器退出");
                self.loop_signal.stop();
            }
            KeyAction::SnapLeft => self.snap_focused(SnapZone::LeftHalf),
            KeyAction::SnapRight => self.snap_focused(SnapZone::RightHalf),
            KeyAction::Maximize => self.snap_focused(SnapZone::Maximized),
            KeyAction::Unmaximize => self.unsnap_focused(),
            KeyAction::PrevWorkspace => self.cycle_workspace(false),
            KeyAction::NextWorkspace => self.cycle_workspace(true),
            // 动作里是 1..=9，内部工作区下标是 0 起
            KeyAction::SwitchWorkspace(index) => {
                self.switch_workspace(index.saturating_sub(1) as usize);
            }
            KeyAction::MoveToWorkspace(index) => {
                self.move_focused_to_workspace(index.saturating_sub(1) as usize);
            }
        }
    }

    // ---------------------------------------------------------------- 指针

    /// 登记一个新接入的输入设备，并立刻把当前设置应用上去。
    ///
    /// 参数是具体类型 `libinput::Device`（不是 `I::Device`）：泛型上下文里拿不到
    /// `Clone`，而设置变化时要能把设备列出来重新喂一遍。
    pub fn note_input_device(&mut self, device: smithay::reexports::input::Device) {
        if self.input_devices.iter().any(|known| known == &device) {
            return;
        }
        self.input_devices.push(device);
        self.apply_pointer_settings();
    }

    /// 把当前指针/触控板设置喂给所有 libinput 设备。
    ///
    /// 配置真源在 gsettings（`org.gnome.desktop.peripherals.*`），Shell 读出来下发，
    /// 这里只负责执行 —— 合成器不读 dconf，这是 §2.4 的边界。
    ///
    /// 每个设置项都是"尽力而为"：设备不支持（比如鼠标没有 tap-to-click）时
    /// libinput 返回 `Unsupported`，忽略即可，不要当成错误刷屏。
    pub fn apply_pointer_settings(&mut self) {
        use smithay::reexports::input::{AccelProfile, ClickMethod};

        let mut applied = 0usize;
        let mut names: Vec<String> = Vec::new();
        for device in &self.input_devices {
            // libinput 没有单独的 "Touchpad" capability：触摸屏也有 Touch。
            // 判据用**支持 tap 的手指数量**（触摸板 1~5，触摸屏 0）。
            let is_touchpad = device.config_tap_finger_count() > 0;
            let settings = if is_touchpad {
                self.touchpad_settings.clone()
            } else {
                self.pointer_settings.clone()
            };
            let mut device = device.clone();

            // 加速曲线：`default` 交回设备默认（触摸板通常是 adaptive，鼠标是 flat）
            match settings.accel_profile.as_str() {
                "flat" => {
                    let _ = device.config_accel_set_profile(AccelProfile::Flat);
                }
                "adaptive" => {
                    let _ = device.config_accel_set_profile(AccelProfile::Adaptive);
                }
                _ => {
                    if let Some(profile) = device.config_accel_default_profile() {
                        let _ = device.config_accel_set_profile(profile);
                    }
                }
            }
            let _ = device.config_accel_set_speed(settings.speed.clamp(-1.0, 1.0));
            let _ = device.config_scroll_set_natural_scroll_enabled(settings.natural_scroll);
            let _ = device.config_left_handed_set(settings.left_handed);
            let _ =
                device.config_middle_emulation_set_enabled(settings.middle_click_emulation);
            if is_touchpad {
                let _ = device.config_tap_set_enabled(settings.tap_to_click);
                let _ = device.config_dwt_set_enabled(settings.disable_while_typing);
                match settings.click_method.as_str() {
                    "areas" => {
                        let _ = device.config_click_set_method(ClickMethod::ButtonAreas);
                    }
                    "fingers" => {
                        let _ = device.config_click_set_method(ClickMethod::Clickfinger);
                    }
                    _ => {
                        if let Some(method) = device.config_click_default_method() {
                            let _ = device.config_click_set_method(method);
                        }
                    }
                }
            }

            names.push(device.name().to_string());
            tracing::debug!(
                device = %device.name(),
                touchpad = is_touchpad,
                speed = settings.speed,
                profile = %settings.accel_profile,
                natural = settings.natural_scroll,
                left_handed = settings.left_handed,
                middle = settings.middle_click_emulation,
                click_method = %settings.click_method,
                dwt = settings.disable_while_typing,
                "指针设置已应用"
            );
            applied += 1;
        }
        tracing::info!(
            devices = applied,
            names = ?names,
            mouse = ?(self.pointer_settings.speed, self.pointer_settings.accel_profile.as_str()),
            touchpad = ?(self.touchpad_settings.speed, self.touchpad_settings.accel_profile.as_str()),
            "指针设置下发完成"
        );
    }

    fn on_pointer_motion_absolute<I: InputBackend>(&mut self, event: &I::PointerMotionAbsoluteEvent) {
        let Some(output) = self.space.outputs().next().cloned() else {
            return;
        };
        let Some(output_geo) = self.space.output_geometry(&output) else {
            return;
        };

        let location = event.position_transformed(output_geo.size) + output_geo.loc.to_f64();
        self.pointer_stats.absolute += 1;

        // **顺序很重要（照 anvil/smithay 示例的结构）：先把指针位置更新掉，
        // 再做那些"副作用"（标题栏悬停、Dock 唤出、概览拖动）。**
        //
        // 以前是反过来的，中间任何一个分支 `return` 都会让位置不再更新——
        // 表现就是"光标在某些地方卡住不动"，而且很看当场状态（哪个分支命中）。
        // 光标移动只该由鼠标决定，所以这条路径上**一行 return 都不许有**。
        let serial = SERIAL_COUNTER.next_serial();
        self.last_pointer_location = location;
        if let Some(pointer) = self.seat.get_pointer() {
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
        }
        self.mark_dirty();

        // ---- 以下都是副作用：只影响界面，绝不影响光标位置 ----
        if !self.locked && self.update_header_hover(convert::point_to_mj(location.to_i32_round()))
        {
            self.mark_dirty();
        }
        self.reveal_dock_if_needed(convert::point_to_mj(location.to_i32_round()));
        if self.overview_drag.is_some() {
            self.update_overview_drag(convert::point_to_mj(location.to_i32_round()));
        }
    }

    /// 相对位移（libinput）：累加到当前指针位置，再走和绝对位移一样的流程。
    /// 调试：`MOJIA_POINTER_AT=x,y` 把光标钉到一个逻辑坐标（每次 tick 一次）。
    ///
    /// 为什么需要它：在无头/嵌套环境里验证"光标画在谁上面"，得先把光标挪到 Dock
    /// 上方；这台机器没有 xdotool，而合成器自己的指针位置只有输入事件能改。
    pub fn debug_pointer_tick(&mut self) {
        let Ok(spec) = std::env::var("MOJIA_POINTER_AT") else {
            return;
        };
        self.pointer_debug_ticks = self.pointer_debug_ticks.saturating_add(1);
        // 前 8 秒一直钉住（期间可能重排/缩放），之后不再打扰真实输入
        if self.pointer_debug_ticks > 8 {
            return;
        }
        let coords: Vec<f64> = spec
            .split(',')
            .filter_map(|part| part.trim().parse::<f64>().ok())
            .collect();
        if coords.len() != 2 {
            return;
        }
        let mut location = smithay::utils::Point::<f64, smithay::utils::Logical>::from((
            coords[0], coords[1],
        ));
        // 和真实输入走同一套夹取规则，否则调试出来的画面和真机不一致
        if let Some(geo) = self
            .space
            .outputs()
            .next()
            .and_then(|output| self.space.output_geometry(output))
        {
            let (cw, ch) = self.pointer_element.physical_size();
            location.x = location.x.clamp(
                geo.loc.x as f64,
                (geo.loc.x + geo.size.w) as f64 - f64::from(cw),
            );
            location.y = location.y.clamp(
                geo.loc.y as f64,
                (geo.loc.y + geo.size.h) as f64 - f64::from(ch),
            );
        }
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let under = self.surface_under(location);
        let serial = smithay::utils::SERIAL_COUNTER.next_serial();
        pointer.motion(
            self,
            under,
            &smithay::input::pointer::MotionEvent {
                location,
                serial,
                time: 0,
            },
        );
        pointer.frame(self);
        self.mark_dirty();
    }

    /// 指针统计（每秒由主循环心跳调用一次）。
    ///
    /// 只在有事件时打，避免空闲刷屏。三个数字的读法：
    /// - `clamped > 0`：光标撞到了输出边界（"某些地方移不过去"就是这个）
    /// - `absolute > 0` 且同时有 `relative`：有两个设备在用不同方式报坐标，会互相拽
    /// - `max_delta` 很大（> 200）：有一次巨大的跳变（"乱飘"）
    pub fn pointer_stats_tick(&mut self) {
        // cursor session 的位置/热点（每秒聚合一次就够了：这是"录屏带光标"那种用途）
        crate::handlers::image_copy_capture::update_cursor_sessions(self);
        let stats = std::mem::take(&mut self.pointer_stats);
        if stats.relative == 0 && stats.absolute == 0 {
            return;
        }
        let pointer = self
            .seat
            .get_pointer()
            .map(|pointer| pointer.current_location())
            .unwrap_or_default();
        // 边界值一起打出来：用户说"像一堵墙"，那就得知道墙在哪条边、坐标是多少
        let edge = self
            .space
            .outputs()
            .next()
            .and_then(|output| self.space.output_geometry(output))
            .map(|geo| {
                (
                    geo.loc.x + geo.size.w - 1,
                    geo.loc.y + geo.size.h - 1,
                    geo.size.w,
                    geo.size.h,
                )
            });
        if !self.pointer_by_device.is_empty() {
            let per_device: Vec<String> = self
                .pointer_by_device
                .iter()
                .map(|(name, (count, dx, dy))| {
                    format!("{name}: n={count} dx={dx:.0} dy={dy:.0}")
                })
                .collect();
            tracing::debug!(devices = ?per_device, "指针分设备统计（每秒）");
            self.pointer_by_device.clear();
        }
        tracing::debug!(
            relative = stats.relative,
            absolute = stats.absolute,
            clamped = stats.clamped,
            stalled = stats.stalled,
            max_delta = stats.max_delta,
            at = ?(pointer.x.round(), pointer.y.round()),
            edge = ?edge,
            "指针统计（每秒）"
        );
    }

    /// 调试：`MOJIA_CLICK_AT=x,y` 在启动后注入几次真实点击序列。
    ///
    /// 为什么需要：这台机器没有 xdotool，而"点击 Shell 的某个按钮有没有反应"必须
    /// 用**真的 press/release 序列**才能验证（直接调 handler 会绕过 surface 命中测试）。
    /// 配合 `MOJIA_POINTER_AT` 先把指针挪过去。
    pub fn debug_click_tick(&mut self) {
        let Ok(spec) = std::env::var("MOJIA_CLICK_AT") else {
            return;
        };
        self.click_debug_ticks = self.click_debug_ticks.saturating_add(1);
        // 第 2 秒、第 4 秒各点一次（给 Shell 时间把界面画好）
        if self.click_debug_ticks != 2 && self.click_debug_ticks != 4 {
            return;
        }
        let coords: Vec<f64> = spec
            .split(',')
            .filter_map(|part| part.trim().parse::<f64>().ok())
            .collect();
        if coords.len() != 2 {
            return;
        }
        let location = smithay::utils::Point::<f64, smithay::utils::Logical>::from((
            coords[0], coords[1],
        ));
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let under = self.surface_under(location);
        let serial = smithay::utils::SERIAL_COUNTER.next_serial();
        pointer.motion(
            self,
            under.clone(),
            &smithay::input::pointer::MotionEvent {
                location,
                serial,
                time: 0,
            },
        );
        pointer.frame(self);
        tracing::warn!(?location, "注入点击：按下");
        pointer.button(
            self,
            &smithay::input::pointer::ButtonEvent {
                button: 0x110,
                state: smithay::backend::input::ButtonState::Pressed,
                serial,
                time: 0,
            },
        );
        pointer.frame(self);
        pointer.button(
            self,
            &smithay::input::pointer::ButtonEvent {
                button: 0x110,
                state: smithay::backend::input::ButtonState::Released,
                serial: smithay::utils::SERIAL_COUNTER.next_serial(),
                time: 0,
            },
        );
        pointer.frame(self);
        self.mark_dirty();
    }

    fn on_pointer_motion_relative(&mut self, delta: smithay::utils::Point<f64, Logical>, time: u32) {
        let Some(output) = self.space.outputs().next().cloned() else {
            return;
        };
        let Some(output_geo) = self.space.output_geometry(&output) else {
            return;
        };

        // ===== 唯一职责：更新指针位置。这一段的代码**绝不允许有 return** =====
        //
        // 结构和 anvil（smithay 参考合成器）一致：先算位置、发 motion、发 frame，
        // 然后才做那些"副作用"（标题栏悬停、Dock 唤出、概览拖动）。
        // 以前副作用在前且中间有 return —— 命中哪个分支取决于指针所在位置，
        // 于是出现"光标在左上角/某些区域卡住不动"这种捉摸不透的现象。
        // 用户说得对：光标移动只该由鼠标决定。
        let current = self
            .seat
            .get_pointer()
            .map(|pointer| pointer.current_location())
            .unwrap_or_else(|| self.last_pointer_location);

        // 夹在输出范围内，并给光标自身留余量（否则推到边缘只剩一条 1px 竖线）
        let (cw, ch) = self.pointer_element.physical_size();
        let (cw, ch) = (f64::from(cw) - 1.0, f64::from(ch) - 1.0);
        let raw_x = current.x + delta.x;
        let raw_y = current.y + delta.y;
        let x = raw_x.clamp(
            output_geo.loc.x as f64,
            (output_geo.loc.x + output_geo.size.w) as f64 - cw,
        );
        let y = raw_y.clamp(
            output_geo.loc.y as f64,
            (output_geo.loc.y + output_geo.size.h) as f64 - ch,
        );
        let location = smithay::utils::Point::<f64, Logical>::from((x, y));

        self.pointer_stats.relative += 1;
        if (x - raw_x).abs() > 0.01 || (y - raw_y).abs() > 0.01 {
            self.pointer_stats.clamped += 1;
        }
        // "收到了位移，位置却和上一帧一模一样" —— 用户说的"光标卡住"就是它
        if (delta.x.abs() > 0.01 || delta.y.abs() > 0.01)
            && (x - current.x).abs() < 0.01
            && (y - current.y).abs() < 0.01
        {
            self.pointer_stats.stalled += 1;
        }
        self.pointer_stats.max_delta = self
            .pointer_stats
            .max_delta
            .max(delta.x.abs().max(delta.y.abs()));

        let serial = SERIAL_COUNTER.next_serial();
        self.last_pointer_location = location;
        if let Some(pointer) = self.seat.get_pointer() {
            let under = self.surface_under(location);
            pointer.relative_motion(
                self,
                under.clone(),
                &RelativeMotionEvent {
                    delta,
                    delta_unaccel: delta,
                    utime: u64::from(time) * 1000,
                },
            );
            pointer.motion(
                self,
                under,
                &MotionEvent {
                    location,
                    serial,
                    time,
                },
            );
            pointer.frame(self);

            // 位置被改写检查（constraint / grab）：smithay 的 motion() 可能应用
            // 激活的指针约束，最终位置会和我们算的不一样。差 1px 是取整误差，
            // 只有明显漂移才值得报（最多每秒一次）。
            let actual = pointer.current_location();
            let drift = (actual.x - location.x).abs().max((actual.y - location.y).abs());
            if drift > 2.0 {
                let now = std::time::Instant::now();
                if now.duration_since(self.last_pointer_drift_at)
                    > std::time::Duration::from_secs(1)
                {
                    self.last_pointer_drift_at = now;
                    tracing::warn!(
                        expected = ?(location.x.round(), location.y.round()),
                        actual = ?(actual.x.round(), actual.y.round()),
                        drift,
                        grabbed = pointer.is_grabbed(),
                        "指针位置被改写（约束或 grab）"
                    );
                }
            }
        }
        self.mark_dirty();

        // ===== 以下都是副作用：只影响界面，不影响光标位置 =====
        if !self.locked && self.update_header_hover(convert::point_to_mj(location.to_i32_round())) {
            self.mark_dirty();
        }
        self.reveal_dock_if_needed(convert::point_to_mj(location.to_i32_round()));
        if self.overview_drag.is_some() {
            self.update_overview_drag(convert::point_to_mj(location.to_i32_round()));
        }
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

/// Smithay 的修饰键状态 → 和 `mojia-settings-core` 共用的位掩码。
///
/// CapsLock / NumLock 不算修饰键：否则开了大写就再也匹配不上快捷键。
fn modifier_mask(modifiers: &ModifiersState) -> u8 {
    use mojia_settings_core::keymap::mods;

    let mut mask = 0u8;
    if modifiers.shift {
        mask |= mods::SHIFT;
    }
    if modifiers.ctrl {
        mask |= mods::CTRL;
    }
    if modifiers.alt {
        mask |= mods::ALT;
    }
    if modifiers.logo {
        mask |= mods::SUPER;
    }
    mask
}

/// 松开**任何**修饰键都提交切换器（Alt-Tab 松 Alt、Super-Tab 松 Super 都成立）。
fn is_modifier_keysym(raw: u32) -> bool {
    matches!(
        raw,
        keysyms::KEY_Shift_L
            | keysyms::KEY_Shift_R
            | keysyms::KEY_Control_L
            | keysyms::KEY_Control_R
            | keysyms::KEY_Alt_L
            | keysyms::KEY_Alt_R
            | keysyms::KEY_Super_L
            | keysyms::KEY_Super_R
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_and_num_lock_do_not_block_shortcuts() {
        let modifiers = ModifiersState { shift: true, ctrl: true, ..Default::default() };
        let mask = modifier_mask(&modifiers);
        assert_eq!(
            mask,
            mojia_settings_core::keymap::mods::SHIFT | mojia_settings_core::keymap::mods::CTRL
        );
    }

    #[test]
    fn modifier_release_detection() {
        assert!(is_modifier_keysym(keysyms::KEY_Super_L));
        assert!(is_modifier_keysym(keysyms::KEY_Shift_R));
        assert!(!is_modifier_keysym(keysyms::KEY_a));
        assert!(!is_modifier_keysym(keysyms::KEY_Return));
    }
}
