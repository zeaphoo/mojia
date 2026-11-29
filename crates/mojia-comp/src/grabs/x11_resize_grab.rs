//! X11 窗口的边缘/角落缩放。
//!
//! Wayland 的缩放由 `ResizeWindowGrab` 处理（走 `xdg_toplevel` 的 configure +
//! `SurfaceCachedState` 的 min/max 约束）。X11 完全是另一条路：位置和尺寸都要
//! 我们通过 `XConfigureWindow` 下发，而且没有 xdg 那套 state。
//!
//! 所以这里单独一个 grab：按拖动增量算出新的 `managed.rect`，再交给
//! `apply_geometry()` → `configure_size()` → `x11_surface().configure()`。

use smithay::{
    input::pointer::{
        AxisFrame, ButtonEvent, GestureHoldBeginEvent, GestureHoldEndEvent, GesturePinchBeginEvent,
        GesturePinchEndEvent, GesturePinchUpdateEvent, GestureSwipeBeginEvent, GestureSwipeEndEvent,
        GestureSwipeUpdateEvent, GrabStartData as PointerGrabStartData, MotionEvent, PointerGrab,
        PointerInnerHandle, RelativeMotionEvent,
    },
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Point, Rectangle},
};

use crate::{grabs::resize_grab::ResizeEdge, state::Mojia};

/// 缩放下限：太小了没法再拖回来
const MIN_W: i32 = 80;
const MIN_H: i32 = 60;

pub struct X11ResizeGrab {
    start_data: PointerGrabStartData<Mojia>,
    window: smithay::desktop::Window,
    edges: ResizeEdge,
    initial: Rectangle<i32, Logical>,
}

impl X11ResizeGrab {
    pub fn start(
        start_data: PointerGrabStartData<Mojia>,
        window: smithay::desktop::Window,
        edges: ResizeEdge,
        initial: Rectangle<i32, Logical>,
    ) -> Self {
        Self {
            start_data,
            window,
            edges,
            initial,
        }
    }
}

impl PointerGrab<Mojia> for X11ResizeGrab {
    fn motion(
        &mut self,
        data: &mut Mojia,
        handle: &mut PointerInnerHandle<'_, Mojia>,
        _focus: Option<(WlSurface, Point<f64, Logical>)>,
        event: &MotionEvent,
    ) {
        handle.motion(data, None, event);

        let delta = event.location - self.start_data.location;
        let mut rect = self.initial;

        if self.edges.intersects(ResizeEdge::LEFT) {
            let dx = delta.x.round() as i32;
            rect.loc.x += dx;
            rect.size.w -= dx;
        } else if self.edges.intersects(ResizeEdge::RIGHT) {
            rect.size.w += delta.x.round() as i32;
        }

        if self.edges.intersects(ResizeEdge::TOP) {
            let dy = delta.y.round() as i32;
            rect.loc.y += dy;
            rect.size.h -= dy;
        } else if self.edges.intersects(ResizeEdge::BOTTOM) {
            rect.size.h += delta.y.round() as i32;
        }

        rect.size.w = rect.size.w.max(MIN_W);
        rect.size.h = rect.size.h.max(MIN_H);
        tracing::debug!(?rect, ?self.edges, "X11 缩放中");

        let Some(id) = data.id_of(&self.window) else {
            return;
        };
        if let Some(entry) = data.entry_mut(id) {
            entry.managed.rect = crate::convert::rect_to_mj(rect);
        }
        data.apply_geometry(id);
    }

    fn button(
        &mut self,
        data: &mut Mojia,
        handle: &mut PointerInnerHandle<'_, Mojia>,
        event: &ButtonEvent,
    ) {
        handle.button(data, event);
        if !handle.current_pressed().contains(&event.button) {
            handle.unset_grab(self, data, event.serial, event.time, true);
        }
    }

    fn unset(&mut self, _data: &mut Mojia) {}

    fn start_data(&self) -> &PointerGrabStartData<Mojia> {
        &self.start_data
    }

    fn frame(&mut self, _data: &mut Mojia, _handle: &mut PointerInnerHandle<'_, Mojia>) {}

    fn relative_motion(
        &mut self,
        data: &mut Mojia,
        handle: &mut PointerInnerHandle<'_, Mojia>,
        focus: Option<(WlSurface, Point<f64, Logical>)>,
        event: &RelativeMotionEvent,
    ) {
        handle.relative_motion(data, focus, event);
    }

    fn axis(&mut self, data: &mut Mojia, handle: &mut PointerInnerHandle<'_, Mojia>, details: AxisFrame) {
        handle.axis(data, details);
    }

    fn gesture_swipe_begin(
        &mut self,
        data: &mut Mojia,
        handle: &mut PointerInnerHandle<'_, Mojia>,
        event: &GestureSwipeBeginEvent,
    ) {
        handle.gesture_swipe_begin(data, event);
    }

    fn gesture_swipe_update(
        &mut self,
        data: &mut Mojia,
        handle: &mut PointerInnerHandle<'_, Mojia>,
        event: &GestureSwipeUpdateEvent,
    ) {
        handle.gesture_swipe_update(data, event);
    }

    fn gesture_swipe_end(
        &mut self,
        data: &mut Mojia,
        handle: &mut PointerInnerHandle<'_, Mojia>,
        event: &GestureSwipeEndEvent,
    ) {
        handle.gesture_swipe_end(data, event);
    }

    fn gesture_pinch_begin(
        &mut self,
        data: &mut Mojia,
        handle: &mut PointerInnerHandle<'_, Mojia>,
        event: &GesturePinchBeginEvent,
    ) {
        handle.gesture_pinch_begin(data, event);
    }

    fn gesture_pinch_update(
        &mut self,
        data: &mut Mojia,
        handle: &mut PointerInnerHandle<'_, Mojia>,
        event: &GesturePinchUpdateEvent,
    ) {
        handle.gesture_pinch_update(data, event);
    }

    fn gesture_pinch_end(
        &mut self,
        data: &mut Mojia,
        handle: &mut PointerInnerHandle<'_, Mojia>,
        event: &GesturePinchEndEvent,
    ) {
        handle.gesture_pinch_end(data, event);
    }

    fn gesture_hold_begin(
        &mut self,
        data: &mut Mojia,
        handle: &mut PointerInnerHandle<'_, Mojia>,
        event: &GestureHoldBeginEvent,
    ) {
        handle.gesture_hold_begin(data, event);
    }

    fn gesture_hold_end(
        &mut self,
        data: &mut Mojia,
        handle: &mut PointerInnerHandle<'_, Mojia>,
        event: &GestureHoldEndEvent,
    ) {
        handle.gesture_hold_end(data, event);
    }
}

impl std::fmt::Debug for X11ResizeGrab {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("X11ResizeGrab")
            .field("edges", &self.edges)
            .field("initial", &self.initial)
            .finish()
    }
}
