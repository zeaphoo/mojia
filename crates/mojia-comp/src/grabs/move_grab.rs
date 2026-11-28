use smithay::{
    desktop::Window,
    input::pointer::{
        AxisFrame, ButtonEvent, GestureHoldBeginEvent, GestureHoldEndEvent, GesturePinchBeginEvent,
        GesturePinchEndEvent, GesturePinchUpdateEvent, GestureSwipeBeginEvent, GestureSwipeEndEvent,
        GestureSwipeUpdateEvent, GrabStartData as PointerGrabStartData, MotionEvent, PointerGrab,
        PointerInnerHandle, RelativeMotionEvent,
    },
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Point},
};

use crate::state::Mojia;

/// 拖动窗口：跟随指针位移，松开即结束。
pub struct MoveWindowGrab {
    pub start_data: PointerGrabStartData<Mojia>,
    pub window: Window,
    pub initial_window_location: Point<i32, Logical>,
}

impl PointerGrab<Mojia> for MoveWindowGrab {
    fn motion(
        &mut self,
        data: &mut Mojia,
        handle: &mut PointerInnerHandle<'_, Mojia>,
        _focus: Option<(WlSurface, Point<f64, Logical>)>,
        event: &MotionEvent,
    ) {
        // grab 期间不给任何客户端指针焦点
        handle.motion(data, None, event);

        let delta = event.location - self.start_data.location;
        let new_location = self.initial_window_location.to_f64() + delta;
        let new_location = new_location.to_i32_round();

        data.space.map_element(self.window.clone(), new_location, true);
        if let Some(id) = data.id_of(&self.window) {
            if let Some(entry) = data.entry_mut(id) {
                entry.managed.move_to(crate::convert::point_to_mj(new_location));
            }
        }

        // 光标贴近输出边缘时显示吸附预览
        data.update_snap_preview(crate::convert::point_to_mj(event.location.to_i32_round()));
        data.mark_dirty();
    }

    fn relative_motion(
        &mut self,
        data: &mut Mojia,
        handle: &mut PointerInnerHandle<'_, Mojia>,
        focus: Option<(WlSurface, Point<f64, Logical>)>,
        event: &RelativeMotionEvent,
    ) {
        handle.relative_motion(data, focus, event);
    }

    fn button(
        &mut self,
        data: &mut Mojia,
        handle: &mut PointerInnerHandle<'_, Mojia>,
        event: &ButtonEvent,
    ) {
        handle.button(data, event);

        if !handle.current_pressed().contains(&self.start_data.button) {
            // 注意顺序：unset_grab 会回调本 grab 的 `unset()`（那里会清预览），
            // 所以必须在 unset 之前把要吸附的区域取出来。
            let zone = data.clear_snap_preview();
            handle.unset_grab(self, data, event.serial, event.time, true);

            // 松手：有预览就吸附过去
            if let Some(zone) = zone {
                if let Some(id) = data.id_of(&self.window) {
                    tracing::debug!(?zone, "松手吸附");
                    data.snap_window(id, zone);
                }
            }
            data.mark_dirty();
        }
    }

    fn axis(
        &mut self,
        data: &mut Mojia,
        handle: &mut PointerInnerHandle<'_, Mojia>,
        details: AxisFrame,
    ) {
        handle.axis(data, details)
    }

    fn frame(&mut self, data: &mut Mojia, handle: &mut PointerInnerHandle<'_, Mojia>) {
        handle.frame(data);
    }

    fn gesture_swipe_begin(
        &mut self,
        data: &mut Mojia,
        handle: &mut PointerInnerHandle<'_, Mojia>,
        event: &GestureSwipeBeginEvent,
    ) {
        handle.gesture_swipe_begin(data, event)
    }

    fn gesture_swipe_update(
        &mut self,
        data: &mut Mojia,
        handle: &mut PointerInnerHandle<'_, Mojia>,
        event: &GestureSwipeUpdateEvent,
    ) {
        handle.gesture_swipe_update(data, event)
    }

    fn gesture_swipe_end(
        &mut self,
        data: &mut Mojia,
        handle: &mut PointerInnerHandle<'_, Mojia>,
        event: &GestureSwipeEndEvent,
    ) {
        handle.gesture_swipe_end(data, event)
    }

    fn gesture_pinch_begin(
        &mut self,
        data: &mut Mojia,
        handle: &mut PointerInnerHandle<'_, Mojia>,
        event: &GesturePinchBeginEvent,
    ) {
        handle.gesture_pinch_begin(data, event)
    }

    fn gesture_pinch_update(
        &mut self,
        data: &mut Mojia,
        handle: &mut PointerInnerHandle<'_, Mojia>,
        event: &GesturePinchUpdateEvent,
    ) {
        handle.gesture_pinch_update(data, event)
    }

    fn gesture_pinch_end(
        &mut self,
        data: &mut Mojia,
        handle: &mut PointerInnerHandle<'_, Mojia>,
        event: &GesturePinchEndEvent,
    ) {
        handle.gesture_pinch_end(data, event)
    }

    fn gesture_hold_begin(
        &mut self,
        data: &mut Mojia,
        handle: &mut PointerInnerHandle<'_, Mojia>,
        event: &GestureHoldBeginEvent,
    ) {
        handle.gesture_hold_begin(data, event)
    }

    fn gesture_hold_end(
        &mut self,
        data: &mut Mojia,
        handle: &mut PointerInnerHandle<'_, Mojia>,
        event: &GestureHoldEndEvent,
    ) {
        handle.gesture_hold_end(data, event)
    }

    fn start_data(&self) -> &PointerGrabStartData<Mojia> {
        &self.start_data
    }

    fn unset(&mut self, data: &mut Mojia) {
        // grab 被外部取消时也要把预览清掉
        data.clear_snap_preview();
    }
}
