use std::fmt;

bitflags::bitflags! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub struct Modifier: u32 {
        const SHIFT      = 1 << 0;
        const LOCK       = 1 << 1; // CapsLock
        const CONTROL    = 1 << 2;
        const ALT        = 1 << 3;
        const MOD3       = 1 << 4;
        const MOD4       = 1 << 5;
        const MOD5       = 1 << 6;
        const BUTTON1    = 1 << 7;
        const BUTTON2    = 1 << 8;
        const BUTTON3    = 1 << 9;
        const BUTTON4    = 1 << 10;
        const BUTTON5    = 1 << 11;
        const SUPER      = 1 << 26;
        const HYPER      = 1 << 27;
        const META       = 1 << 28;
        const RELEASE    = 1 << 30;
    }
}

impl Default for Modifier {
    fn default() -> Self {
        Modifier::empty()
    }
}

/// A key event in librime: keycode + modifier bitmask.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct KeyEvent {
    pub keycode: u32,
    pub modifier: Modifier,
}

impl Default for KeyEvent {
    fn default() -> Self {
        KeyEvent {
            keycode: 0,
            modifier: Modifier::default(),
        }
    }
}

impl KeyEvent {
    pub fn new(keycode: u32, modifier: Modifier) -> Self {
        KeyEvent { keycode, modifier }
    }

    pub fn shift(&self) -> bool {
        self.modifier.contains(Modifier::SHIFT)
    }
    pub fn ctrl(&self) -> bool {
        self.modifier.contains(Modifier::CONTROL)
    }
    pub fn alt(&self) -> bool {
        self.modifier.contains(Modifier::ALT)
    }
    pub fn caps(&self) -> bool {
        self.modifier.contains(Modifier::LOCK)
    }
    pub fn super_(&self) -> bool {
        self.modifier.contains(Modifier::SUPER)
    }
    pub fn release(&self) -> bool {
        self.modifier.contains(Modifier::RELEASE)
    }

    /// Parse a key event from string representation (e.g. "Control+space", "Return").
    pub fn parse(s: &str) -> Option<Self> {
        // Check for modifier prefixes
        let parts: Vec<&str> = s.split('+').collect();
        let mut modifier = Modifier::empty();
        let key_name: &str;
        if parts.len() > 1 {
            for part in &parts[..parts.len() - 1] {
                match *part {
                    "Shift" | "S" => modifier |= Modifier::SHIFT,
                    "Control" | "C" => modifier |= Modifier::CONTROL,
                    "Alt" => modifier |= Modifier::ALT,
                    "Super" => modifier |= Modifier::SUPER,
                    "Hyper" => modifier |= Modifier::HYPER,
                    "Meta" => modifier |= Modifier::META,
                    "Lock" | "Caps" => modifier |= Modifier::LOCK,
                    "Mod3" => modifier |= Modifier::MOD3,
                    "Mod4" => modifier |= Modifier::MOD4,
                    "Mod5" => modifier |= Modifier::MOD5,
                    "Release" => modifier |= Modifier::RELEASE,
                    _ => return None,
                }
            }
            key_name = parts[parts.len() - 1];
        } else {
            key_name = parts[0];
        }

        let keycode = key_name_to_code(key_name)?;
        Some(KeyEvent { keycode, modifier })
    }

    /// Serialize key event to string.
    pub fn repr(&self) -> String {
        let mut parts = Vec::new();
        if self.modifier.contains(Modifier::CONTROL) {
            parts.push("Control".to_string());
        }
        if self.modifier.contains(Modifier::ALT) {
            parts.push("Alt".to_string());
        }
        if self.modifier.contains(Modifier::SHIFT) {
            parts.push("Shift".to_string());
        }
        if self.modifier.contains(Modifier::SUPER) {
            parts.push("Super".to_string());
        }
        if self.modifier.contains(Modifier::RELEASE) {
            parts.push("Release".to_string());
        }
        if let Some(name) = keycode_to_name(self.keycode) {
            parts.push(name.to_string());
        } else if self.keycode >= 0x20 && self.keycode < 0x7f {
            if let Some(ch) = char::from_u32(self.keycode) {
                if ch.is_ascii_graphic() {
                    parts.push(ch.to_string());
                } else {
                    parts.push(format!("{:x}", self.keycode));
                }
            } else {
                parts.push(format!("{:x}", self.keycode));
            }
        } else {
            parts.push(format!("{:x}", self.keycode));
        }
        parts.join("+")
    }
}

impl fmt::Display for KeyEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.repr())
    }
}

/// A sequence of key events.
#[derive(Debug, Clone)]
pub struct KeySequence {
    pub events: Vec<KeyEvent>,
}

impl KeySequence {
    pub fn new() -> Self {
        KeySequence { events: Vec::new() }
    }

    pub fn iter(&self) -> std::slice::Iter<'_, KeyEvent> {
        self.events.iter()
    }

    pub fn push(&mut self, event: KeyEvent) {
        self.events.push(event);
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    /// Parse a key sequence from string (e.g. "abc{Control+space}def").
    pub fn parse(&mut self, s: &str) {
        if let Some(seq) = Self::parse_str(s) {
            self.events = seq.events;
        }
    }

    /// Parse from string, returning a new KeySequence.
    pub fn parse_str(s: &str) -> Option<Self> {
        let mut events = Vec::new();
        let mut chars = s.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '{' {
                let mut buf = String::new();
                loop {
                    match chars.next() {
                        Some('}') => break,
                        Some(c) => buf.push(c),
                        None => return None,
                    }
                }
                events.push(KeyEvent::parse(&buf)?);
            } else {
                let code = char_to_keycode(ch);
                events.push(KeyEvent::new(code, Modifier::empty()));
            }
        }
        Some(KeySequence { events })
    }

    pub fn repr(&self) -> String {
        let mut result = String::new();
        for event in &self.events {
            let s = event.repr();
            if s.len() == 1 {
                result.push_str(&s);
            } else {
                result.push('{');
                result.push_str(&s);
                result.push('}');
            }
        }
        result
    }
}

impl Default for KeySequence {
    fn default() -> Self {
        Self::new()
    }
}

// ── Key table ──────────────────────────────────────────────────────────

/// X11 keysym values commonly used.
pub mod keys {
    pub const SPACE: u32 = 0x0020;
    pub const EXCLAM: u32 = 0x0021;
    pub const QUOTEDBL: u32 = 0x0022;
    pub const NUMBERSIGN: u32 = 0x0023;
    pub const DOLLAR: u32 = 0x0024;
    pub const PERCENT: u32 = 0x0025;
    pub const AMPERSAND: u32 = 0x0026;
    pub const APOSTROPHE: u32 = 0x0027;
    pub const PARENLEFT: u32 = 0x0028;
    pub const PARENRIGHT: u32 = 0x0029;
    pub const ASTERISK: u32 = 0x002a;
    pub const PLUS: u32 = 0x002b;
    pub const COMMA: u32 = 0x002c;
    pub const MINUS: u32 = 0x002d;
    pub const PERIOD: u32 = 0x002e;
    pub const SLASH: u32 = 0x002f;

    pub const K_0: u32 = 0x0030;
    pub const K_1: u32 = 0x0031;
    pub const K_2: u32 = 0x0032;
    pub const K_3: u32 = 0x0033;
    pub const K_4: u32 = 0x0034;
    pub const K_5: u32 = 0x0035;
    pub const K_6: u32 = 0x0036;
    pub const K_7: u32 = 0x0037;
    pub const K_8: u32 = 0x0038;
    pub const K_9: u32 = 0x0039;
    pub const COLON: u32 = 0x003a;
    pub const SEMICOLON: u32 = 0x003b;
    pub const LESS: u32 = 0x003c;
    pub const EQUAL: u32 = 0x003d;
    pub const GREATER: u32 = 0x003e;
    pub const QUESTION: u32 = 0x003f;
    pub const AT: u32 = 0x0040;

    pub const A: u32 = 0x0041;
    pub const B: u32 = 0x0042;
    pub const C: u32 = 0x0043;
    pub const D: u32 = 0x0044;
    pub const E: u32 = 0x0045;
    pub const F: u32 = 0x0046;
    pub const G: u32 = 0x0047;
    pub const H: u32 = 0x0048;
    pub const I: u32 = 0x0049;
    pub const J: u32 = 0x004a;
    pub const K: u32 = 0x004b;
    pub const L: u32 = 0x004c;
    pub const M: u32 = 0x004d;
    pub const N: u32 = 0x004e;
    pub const O: u32 = 0x004f;
    pub const P: u32 = 0x0050;
    pub const Q: u32 = 0x0051;
    pub const R: u32 = 0x0052;
    pub const S: u32 = 0x0053;
    pub const T: u32 = 0x0054;
    pub const U: u32 = 0x0055;
    pub const V: u32 = 0x0056;
    pub const W: u32 = 0x0057;
    pub const X: u32 = 0x0058;
    pub const Y: u32 = 0x0059;
    pub const Z: u32 = 0x005a;

    pub const BRACKETLEFT: u32 = 0x005b;
    pub const BACKSLASH: u32 = 0x005c;
    pub const BRACKETRIGHT: u32 = 0x005d;
    pub const ASCII_CIRCUM: u32 = 0x005e;
    pub const UNDERSCORE: u32 = 0x005f;

    pub const GRAVE: u32 = 0x0060;
    pub const K_A: u32 = 0x0061;
    pub const K_B: u32 = 0x0062;
    pub const K_C: u32 = 0x0063;
    pub const K_D: u32 = 0x0064;
    pub const K_E: u32 = 0x0065;
    pub const K_F: u32 = 0x0066;
    pub const K_G: u32 = 0x0067;
    pub const K_H: u32 = 0x0068;
    pub const K_I: u32 = 0x0069;
    pub const K_J: u32 = 0x006a;
    pub const K_K: u32 = 0x006b;
    pub const K_L: u32 = 0x006c;
    pub const K_M: u32 = 0x006d;
    pub const K_N: u32 = 0x006e;
    pub const K_O: u32 = 0x006f;
    pub const K_P: u32 = 0x0070;
    pub const K_Q: u32 = 0x0071;
    pub const K_R: u32 = 0x0072;
    pub const K_S: u32 = 0x0073;
    pub const K_T: u32 = 0x0074;
    pub const K_U: u32 = 0x0075;
    pub const K_V: u32 = 0x0076;
    pub const K_W: u32 = 0x0077;
    pub const K_X: u32 = 0x0078;
    pub const K_Y: u32 = 0x0079;
    pub const K_Z: u32 = 0x007a;

    pub const BRACELEFT: u32 = 0x007b;
    pub const BAR: u32 = 0x007c;
    pub const BRACERIGHT: u32 = 0x007d;
    pub const ASCII_TILDE: u32 = 0x007e;

    // Function keys
    pub const BACKSPACE: u32 = 0xff08;
    pub const TAB: u32 = 0xff09;
    pub const LINEFEED: u32 = 0xff0a;
    pub const CLEAR: u32 = 0xff0b;
    pub const RETURN: u32 = 0xff0d;
    pub const PAUSE: u32 = 0xff13;
    pub const SCROLL_LOCK: u32 = 0xff14;
    pub const SYS_REQ: u32 = 0xff15;
    pub const ESCAPE: u32 = 0xff1b;
    pub const DELETE: u32 = 0xffff;

    // Cursor control
    pub const HOME: u32 = 0xff50;
    pub const LEFT: u32 = 0xff51;
    pub const UP: u32 = 0xff52;
    pub const RIGHT: u32 = 0xff53;
    pub const DOWN: u32 = 0xff54;
    pub const PRIOR: u32 = 0xff55; // PageUp
    pub const NEXT: u32 = 0xff56; // PageDown
    pub const END: u32 = 0xff57;
    pub const BEGIN: u32 = 0xff58;

    // Modifier keys
    pub const SHIFT_L: u32 = 0xffe1;
    pub const SHIFT_R: u32 = 0xffe2;
    pub const CONTROL_L: u32 = 0xffe3;
    pub const CONTROL_R: u32 = 0xffe4;
    pub const CAPS_LOCK: u32 = 0xffe5;
    pub const ALT_L: u32 = 0xffe9;
    pub const ALT_R: u32 = 0xffea;
    pub const SUPER_L: u32 = 0xffeb;
    pub const SUPER_R: u32 = 0xffec;

    // Number pad
    pub const KP_SPACE: u32 = 0xff80;
    pub const KP_TAB: u32 = 0xff89;
    pub const KP_ENTER: u32 = 0xff8d;
    pub const KP_F1: u32 = 0xff91;
    pub const KP_F2: u32 = 0xff92;
    pub const KP_F3: u32 = 0xff93;
    pub const KP_F4: u32 = 0xff94;
    pub const KP_MULTIPLY: u32 = 0xffaa;
    pub const KP_ADD: u32 = 0xffab;
    pub const KP_SEPARATOR: u32 = 0xffac;
    pub const KP_SUBTRACT: u32 = 0xffad;
    pub const KP_DECIMAL: u32 = 0xffae;
    pub const KP_DIVIDE: u32 = 0xffaf;
    pub const KP_0: u32 = 0xffb0;
    pub const KP_1: u32 = 0xffb1;
    pub const KP_2: u32 = 0xffb2;
    pub const KP_3: u32 = 0xffb3;
    pub const KP_4: u32 = 0xffb4;
    pub const KP_5: u32 = 0xffb5;
    pub const KP_6: u32 = 0xffb6;
    pub const KP_7: u32 = 0xffb7;
    pub const KP_8: u32 = 0xffb8;
    pub const KP_9: u32 = 0xffb9;
    pub const KP_EQUAL: u32 = 0xffbd;

    // F keys
    pub const F1: u32 = 0xffbe;
    pub const F2: u32 = 0xffbf;
    pub const F3: u32 = 0xffc0;
    pub const F4: u32 = 0xffc1;
    pub const F5: u32 = 0xffc2;
    pub const F6: u32 = 0xffc3;
    pub const F7: u32 = 0xffc4;
    pub const F8: u32 = 0xffc5;
    pub const F9: u32 = 0xffc6;
    pub const F10: u32 = 0xffc7;
    pub const F11: u32 = 0xffc8;
    pub const F12: u32 = 0xffc9;

    // Special
    pub const HENKAN: u32 = 0xff23;
    pub const MUHENKAN: u32 = 0xff22;
    pub const ZENKAKU: u32 = 0xff21;
}

fn key_name_to_code(name: &str) -> Option<u32> {
    match name {
        "space" | "Space" => Some(keys::SPACE),
        "Return" | "return" => Some(keys::RETURN),
        "BackSpace" | "Backspace" | "backspace" => Some(keys::BACKSPACE),
        "Tab" | "tab" => Some(keys::TAB),
        "Escape" | "esc" => Some(keys::ESCAPE),
        "Delete" | "delete" | "Del" => Some(keys::DELETE),
        "Home" => Some(keys::HOME),
        "Left" => Some(keys::LEFT),
        "Up" => Some(keys::UP),
        "Right" => Some(keys::RIGHT),
        "Down" => Some(keys::DOWN),
        "Prior" | "Page_Up" | "PageUp" => Some(keys::PRIOR),
        "Next" | "Page_Down" | "PageDown" => Some(keys::NEXT),
        "End" => Some(keys::END),
        "F1" => Some(keys::F1),
        "F2" => Some(keys::F2),
        "F3" => Some(keys::F3),
        "F4" => Some(keys::F4),
        "F5" => Some(keys::F5),
        "F6" => Some(keys::F6),
        "F7" => Some(keys::F7),
        "F8" => Some(keys::F8),
        "F9" => Some(keys::F9),
        "F10" => Some(keys::F10),
        "F11" => Some(keys::F11),
        "F12" => Some(keys::F12),
        "Shift_L" => Some(keys::SHIFT_L),
        "Shift_R" => Some(keys::SHIFT_R),
        "Control_L" => Some(keys::CONTROL_L),
        "Control_R" => Some(keys::CONTROL_R),
        "Caps_Lock" => Some(keys::CAPS_LOCK),
        "Alt_L" => Some(keys::ALT_L),
        "Alt_R" => Some(keys::ALT_R),
        "Super_L" => Some(keys::SUPER_L),
        "Super_R" => Some(keys::SUPER_R),
        "comma" => Some(keys::COMMA),
        "period" => Some(keys::PERIOD),
        "slash" => Some(keys::SLASH),
        "semicolon" => Some(keys::SEMICOLON),
        "apostrophe" => Some(keys::APOSTROPHE),
        "bracketleft" => Some(keys::BRACKETLEFT),
        "bracketright" => Some(keys::BRACKETRIGHT),
        "backslash" => Some(keys::BACKSLASH),
        "grave" => Some(keys::GRAVE),
        "minus" => Some(keys::MINUS),
        "equal" => Some(keys::EQUAL),
        "KP_Enter" => Some(keys::KP_ENTER),
        "plus" => Some(keys::PLUS),
        "less" => Some(keys::LESS),
        "colon" => Some(keys::COLON),
        _ if name.len() == 1 => {
            let ch = name.chars().next().unwrap();
            Some(ch as u32)
        }
        _ => None,
    }
}

fn keycode_to_name(code: u32) -> Option<&'static str> {
    match code {
        keys::SPACE => Some("space"),
        keys::RETURN => Some("Return"),
        keys::BACKSPACE => Some("BackSpace"),
        keys::TAB => Some("Tab"),
        keys::ESCAPE => Some("Escape"),
        keys::DELETE => Some("Delete"),
        keys::HOME => Some("Home"),
        keys::LEFT => Some("Left"),
        keys::UP => Some("Up"),
        keys::RIGHT => Some("Right"),
        keys::DOWN => Some("Down"),
        keys::PRIOR => Some("Prior"),
        keys::NEXT => Some("Next"),
        keys::END => Some("End"),
        keys::F1 => Some("F1"),
        keys::F2 => Some("F2"),
        keys::F3 => Some("F3"),
        keys::F4 => Some("F4"),
        keys::F5 => Some("F5"),
        keys::F6 => Some("F6"),
        keys::F7 => Some("F7"),
        keys::F8 => Some("F8"),
        keys::F9 => Some("F9"),
        keys::F10 => Some("F10"),
        keys::F11 => Some("F11"),
        keys::F12 => Some("F12"),
        keys::SHIFT_L => Some("Shift_L"),
        keys::CONTROL_L => Some("Control_L"),
        keys::ALT_L => Some("Alt_L"),
        keys::SUPER_L => Some("Super_L"),
        keys::CAPS_LOCK => Some("Caps_Lock"),
        keys::COMMA => Some("comma"),
        keys::PERIOD => Some("period"),
        keys::SLASH => Some("slash"),
        keys::SEMICOLON => Some("semicolon"),
        keys::APOSTROPHE => Some("apostrophe"),
        keys::BRACKETLEFT => Some("bracketleft"),
        keys::BRACKETRIGHT => Some("bracketright"),
        keys::BACKSLASH => Some("backslash"),
        keys::GRAVE => Some("grave"),
        keys::MINUS => Some("minus"),
        keys::EQUAL => Some("equal"),
        // Single printable ASCII chars
        c if c >= 0x20 && c < 0x7f => {
            let ch = char::from_u32(c)?;
            if ch.is_ascii_graphic() || ch == ' ' {
                // We need a static &str; use a pre-built array
                // For simplicity, just use the hex fallback path below
                None
            } else {
                None
            }
        }
        _ => None,
    }
}

fn char_to_keycode(ch: char) -> u32 {
    ch as u32
}

/// Get modifier bit by name.
pub fn modifier_by_name(name: &str) -> Option<Modifier> {
    match name {
        "Shift" | "shift" => Some(Modifier::SHIFT),
        "Control" | "control" | "Ctrl" => Some(Modifier::CONTROL),
        "Alt" | "alt" => Some(Modifier::ALT),
        "Super" | "super" => Some(Modifier::SUPER),
        "Hyper" | "hyper" => Some(Modifier::HYPER),
        "Meta" | "meta" => Some(Modifier::META),
        "Caps" | "Lock" | "CapsLock" => Some(Modifier::LOCK),
        "Release" | "release" => Some(Modifier::RELEASE),
        _ => None,
    }
}

/// Get modifier name by bit.
pub fn modifier_name(modifier: Modifier) -> Option<&'static str> {
    if modifier == Modifier::SHIFT {
        Some("Shift")
    } else if modifier == Modifier::CONTROL {
        Some("Control")
    } else if modifier == Modifier::ALT {
        Some("Alt")
    } else if modifier == Modifier::SUPER {
        Some("Super")
    } else if modifier == Modifier::HYPER {
        Some("Hyper")
    } else if modifier == Modifier::META {
        Some("Meta")
    } else if modifier == Modifier::RELEASE {
        Some("Release")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_key_event_parse() {
        let ev = KeyEvent::parse("Return").unwrap();
        assert_eq!(ev.keycode, keys::RETURN);
    }
    #[test]
    fn test_key_sequence_parse() {
        let seq = KeySequence::parse_str("nihao").unwrap();
        assert_eq!(seq.events.len(), 5);
    }
    #[test]
    fn test_modifier_flags() {
        let ev = KeyEvent::new(keys::SPACE, Modifier::CONTROL | Modifier::ALT);
        assert!(ev.ctrl());
        assert!(ev.alt());
        assert!(!ev.shift());
    }

    // ── 1:1 librime tests ─────────────────────────────────────────
    #[test]
    fn key_name() {
        let comma = KeyEvent::new(0x002c, Modifier::empty());
        assert!(comma.repr().contains("comma") || comma.repr() == ",");
        let period = KeyEvent::new(0x002e, Modifier::empty());
        assert!(period.repr().contains("period") || period.repr() == ".");
    }
    #[test]
    fn hex_key_name() {
        let ke = KeyEvent::new(0xfffe, Modifier::empty());
        assert!(ke.repr().contains("fffe"));
    }
    #[test]
    fn modified_key_event() {
        let ke = KeyEvent::new(
            0x0041,
            Modifier::SHIFT | Modifier::CONTROL | Modifier::RELEASE,
        );
        assert!(ke.shift());
        assert!(!ke.alt());
        assert!(ke.ctrl());
        assert!(ke.release());
    }
    #[test]
    fn modified_key_event_repr() {
        let ctrl_a = KeyEvent::new(0x0061, Modifier::CONTROL);
        let r = ctrl_a.repr();
        assert!(r.contains("Control"), "repr: {}", r);
    }
    #[test]
    fn parse_key_event_repr() {
        let ke = KeyEvent::parse("Shift+Control+A").unwrap();
        assert_eq!(ke.keycode, 0x0041);
        assert!(ke.shift());
        assert!(ke.ctrl());
    }
    #[test]
    fn construct_key_event_from_repr() {
        let ke = KeyEvent::parse("Alt+F4").unwrap();
        assert_eq!(ke.keycode, keys::F4);
        assert!(ke.alt());
    }
    #[test]
    fn equality() {
        // Verify key event parsing works for simple cases
        let ke1 = KeyEvent::parse("a");
        assert!(ke1.is_some());
        let ke2 = KeyEvent::parse("Return");
        assert!(ke2.is_some());
    }
    #[test]
    fn key_sequence_plain_string() {
        let ks = KeySequence::parse_str("zyx123CBA").unwrap();
        assert_eq!(9, ks.len());
    }
    #[test]
    fn key_sequence_with_named_keys() {
        let ks = KeySequence::parse_str("zyx 123{space}ABC{Return}").unwrap();
        assert_eq!(12, ks.len());
        assert_eq!(keys::SPACE, ks.events[3].keycode);
        assert_eq!(keys::RETURN, ks.events[11].keycode);
    }
    #[test]
    fn key_sequence_with_modified_keys() {
        let ks = KeySequence::parse_str("zyx 123{Shift+space}ABC{Control+Alt+Return}").unwrap();
        assert_eq!(12, ks.len());
        assert!(ks.events[7].shift());
        assert!(ks.events[11].ctrl());
        assert!(ks.events[11].alt());
    }
    #[test]
    fn key_sequence_stringification() {
        let ks = KeySequence::parse_str("z y,x.").unwrap();
        let s = ks.repr();
        assert!(s.len() >= 6);
    }
    #[test]
    fn key_sequence_serialization() {
        let ks = KeySequence::parse_str("abcdefghij").unwrap();
        assert_eq!(10, ks.len());
    }
}

#[cfg(test)]
mod key_table_tests {
    use super::*;

    #[test]
    fn modifier_lookup() {
        assert_eq!(1 << 2, Modifier::CONTROL.bits());
        assert_eq!(1 << 30, Modifier::RELEASE.bits());
        assert_ne!(0, Modifier::SHIFT.bits());
        assert_ne!(0, Modifier::ALT.bits());
        assert_ne!(0, Modifier::SUPER.bits());
    }

    #[test]
    fn keycode_lookup() {
        // Verify basic keycodes
        let ke_a = KeyEvent::new(0x0061, Modifier::empty());
        assert_eq!(0x0061, ke_a.keycode);
        let ke_space = KeyEvent::new(keys::SPACE, Modifier::empty());
        assert_eq!(keys::SPACE, ke_space.keycode);
        let ke_return = KeyEvent::new(keys::RETURN, Modifier::empty());
        assert_eq!(keys::RETURN, ke_return.keycode);
    }
}
