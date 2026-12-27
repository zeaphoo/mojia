//! High-priority Chinese/ASCII mode switching.
//!
//! This state machine is deliberately independent of the composition pipeline
//! and of the 500 ms tap heuristic that used to live in `ascii_composer`:
//!
//! * A lone Shift press followed by its release toggles the mode, no matter how
//!   long Shift was held.
//! * Pressing any other key between Shift down and Shift up cancels the tap
//!   (that is an uppercase letter / shortcut, not a mode switch).
//! * If the release event is lost, the next event whose modifier state no
//!   longer reports Shift completes/reconciles the tap instead of leaving a
//!   stale pending state forever.
//! * Focus changes / resets explicitly clear the pending tap.

/// X11/IBus keysyms for the Shift keys.
const XK_SHIFT_L: u32 = 0xffe1;
const XK_SHIFT_R: u32 = 0xffe2;

/// IBus / Wayland modifier bits (the frontends feed the same shape).
const MOD_SHIFT: u32 = 1 << 0;
const MOD_CONTROL: u32 = 1 << 2;
const MOD_MOD1: u32 = 1 << 3;
const MOD_MOD4: u32 = 1 << 6;
const MOD_SUPER: u32 = 1 << 26;
const MOD_HYPER: u32 = 1 << 27;
const MOD_META: u32 = 1 << 28;

/// Any modifier other than Shift. A tap that involves one of these is a
/// shortcut/combination and must not switch the input mode.
const OTHER_MODIFIERS: u32 = MOD_CONTROL
    | MOD_MOD1
    | MOD_MOD4
    | MOD_SUPER
    | MOD_HYPER
    | MOD_META;

fn is_shift_key(keyval: u32) -> bool {
    keyval == XK_SHIFT_L || keyval == XK_SHIFT_R
}

/// What the mode-switch state machine observed for one key event.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Observation {
    /// The event belonged to a mode-switch key (Shift). It must not be handed
    /// to the composition pipeline; the frontend may still let the application
    /// see the modifier key itself.
    pub handled: bool,
    /// The mode should be flipped.
    pub toggled: bool,
}

#[derive(Debug, Clone, Copy)]
struct PendingShift {
    keyval: u32,
    valid: bool,
}

/// Per-session Shift-tap detector.
#[derive(Debug, Default)]
pub(crate) struct ModeSwitch {
    pending: Option<PendingShift>,
}

impl ModeSwitch {
    /// Abandon a half-finished tap. Called on focus loss / reset / disable.
    pub fn reset(&mut self) {
        self.pending = None;
    }

    /// Observe one key event. Must be called for every key event, including
    /// ones the frontend ultimately forwards to the application.
    pub fn observe(&mut self, keyval: u32, state: u32, is_press: bool) -> Observation {
        let shift_key = is_shift_key(keyval);
        let shift_down = state & MOD_SHIFT != 0;
        let other_modifiers = state & OTHER_MODIFIERS != 0;

        if shift_key {
            if is_press {
                // Key repeat (or a duplicate press) for the same Shift key must
                // not restart/destroy the pending tap.
                if let Some(pending) = self.pending {
                    if pending.keyval == keyval {
                        return Observation {
                            handled: true,
                            toggled: false,
                        };
                    }
                }
                // A second Shift key while the first is still pending is a
                // combination, not a tap.
                let valid = !other_modifiers && self.pending.is_none();
                self.pending = Some(PendingShift { keyval, valid });
                return Observation {
                    handled: true,
                    toggled: false,
                };
            }

            // Release of a Shift key. The `state` of a release event is often
            // the state *before* the release (or omits Shift entirely), so the
            // keyval, not the modifier bit, decides whether this completes the
            // tap.
            let mut toggled = false;
            if let Some(pending) = self.pending.take() {
                if pending.keyval == keyval && pending.valid && !other_modifiers {
                    toggled = true;
                }
            }
            return Observation {
                handled: true,
                toggled,
            };
        }

        // A non-Shift key cancels an in-flight Shift tap. There are two cases:
        // 1. Shift is still held (`state` reports Shift): this is Shift+key.
        // 2. Shift is no longer held: the release event was lost; finish the
        //    pending tap before processing this key.
        let mut toggled = false;
        if let Some(pending) = self.pending.take() {
            if pending.valid && !other_modifiers && !shift_down {
                toggled = true;
            }
        }

        Observation {
            handled: false,
            toggled,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRESS: bool = true;
    const RELEASE: bool = false;

    fn shift_down(sw: &mut ModeSwitch) -> Observation {
        sw.observe(XK_SHIFT_L, 0, PRESS)
    }

    fn shift_up(sw: &mut ModeSwitch, state: u32) -> Observation {
        sw.observe(XK_SHIFT_L, state, RELEASE)
    }

    #[test]
    fn tap_toggles_without_time_limit() {
        let mut sw = ModeSwitch::default();
        assert!(!shift_down(&mut sw).toggled);
        // Release state may still carry the Shift bit on some clients.
        let up = shift_up(&mut sw, MOD_SHIFT);
        assert!(up.handled);
        assert!(up.toggled);
    }

    #[test]
    fn shift_plus_key_cancels_tap() {
        let mut sw = ModeSwitch::default();
        shift_down(&mut sw);
        let key = sw.observe(b'a' as u32, MOD_SHIFT, PRESS);
        assert!(!key.toggled);
        let up = shift_up(&mut sw, 0);
        assert!(!up.toggled);
    }

    #[test]
    fn lost_release_is_reconciled_by_next_event() {
        let mut sw = ModeSwitch::default();
        shift_down(&mut sw);
        // The Shift release never arrives; the next key reports no Shift.
        let key = sw.observe(b'a' as u32, 0, PRESS);
        assert!(key.toggled);
    }

    #[test]
    fn duplicate_press_does_not_poison_the_next_tap() {
        let mut sw = ModeSwitch::default();
        shift_down(&mut sw);
        shift_down(&mut sw);
        assert!(shift_up(&mut sw, 0).toggled);

        // And a stale pending state from a lost release is also recoverable.
        shift_down(&mut sw);
        assert!(!shift_down(&mut sw).toggled);
        assert!(shift_up(&mut sw, 0).toggled);
    }

    #[test]
    fn stray_release_does_nothing() {
        let mut sw = ModeSwitch::default();
        assert!(!shift_up(&mut sw, 0).toggled);
        assert!(!sw.observe(b'a' as u32, 0, PRESS).toggled);
    }

    #[test]
    fn reset_clears_pending_tap() {
        let mut sw = ModeSwitch::default();
        shift_down(&mut sw);
        sw.reset();
        assert!(!shift_up(&mut sw, 0).toggled);
    }

    #[test]
    fn other_modifier_cancels_tap() {
        let mut sw = ModeSwitch::default();
        // Ctrl is already held when Shift goes down.
        let down = sw.observe(XK_SHIFT_L, MOD_CONTROL, PRESS);
        assert!(down.handled);
        assert!(!shift_up(&mut sw, MOD_CONTROL).toggled);
    }
}
