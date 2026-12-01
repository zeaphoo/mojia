//! 快捷键表：按键组合 → 动作。
//!
//! GTK 侧只负责把 `GdkEvent` 里的 keyval/state 转成 [`KeyPress`]，
//! 匹配逻辑留在这里，所以「哪些键位做什么」可以在没有窗口的环境里测。
//!
//! 两个必须坚持的点（和 gnome-terminal 一致）：
//! 1. `Ctrl+C` **不是复制**——它得留给 SIGINT；
//! 2. 复制/粘贴是 `Ctrl+Shift+C/V`。

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    NewTab,
    NewWindow,
    CloseTab,
    CloseWindow,
    Copy,
    Paste,
    SelectAll,
    Find,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Fullscreen,
    SwitchTabNext,
    SwitchTabPrev,
    DetachTab,
    Preferences,
    Quit,
}

impl Action {
    /// 配置/日志里用的稳定名字
    pub fn name(self) -> &'static str {
        match self {
            Self::NewTab => "new-tab",
            Self::NewWindow => "new-window",
            Self::CloseTab => "close-tab",
            Self::CloseWindow => "close-window",
            Self::Copy => "copy",
            Self::Paste => "paste",
            Self::SelectAll => "select-all",
            Self::Find => "find",
            Self::ZoomIn => "zoom-in",
            Self::ZoomOut => "zoom-out",
            Self::ZoomReset => "zoom-reset",
            Self::Fullscreen => "fullscreen",
            Self::SwitchTabNext => "switch-tab-next",
            Self::SwitchTabPrev => "switch-tab-prev",
            Self::DetachTab => "detach-tab",
            Self::Preferences => "preferences",
            Self::Quit => "quit",
        }
    }

    /// 对应窗口/应用层的 GAction 名字（`win.` / `app.` 前缀在外层加）
    ///
    /// `None` = 还没实现（T3 的搜索/全选），键位照旧被吃掉但什么也不做。
    pub fn action_name(self) -> Option<&'static str> {
        Some(match self {
            Self::NewTab => "win.new-tab",
            Self::NewWindow => "app.new-window",
            Self::CloseTab => "win.close-tab",
            Self::CloseWindow => "win.close-window",
            Self::Copy => "win.copy",
            Self::Paste => "win.paste",
            Self::ZoomIn => "win.zoom-in",
            Self::ZoomOut => "win.zoom-out",
            Self::ZoomReset => "win.zoom-reset",
            Self::Fullscreen => "win.fullscreen",
            Self::SwitchTabNext => "win.next-tab",
            Self::SwitchTabPrev => "win.prev-tab",
            Self::DetachTab => "win.detach-tab",
            Self::Preferences => "win.preferences",
            Self::Quit => "app.quit",
            Self::SelectAll => "win.select-all",
            Self::Find => "win.find",
        })
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "new-tab" => Self::NewTab,
            "new-window" => Self::NewWindow,
            "close-tab" => Self::CloseTab,
            "close-window" => Self::CloseWindow,
            "copy" => Self::Copy,
            "paste" => Self::Paste,
            "select-all" => Self::SelectAll,
            "find" => Self::Find,
            "zoom-in" => Self::ZoomIn,
            "zoom-out" => Self::ZoomOut,
            "zoom-reset" => Self::ZoomReset,
            "fullscreen" => Self::Fullscreen,
            "switch-tab-next" => Self::SwitchTabNext,
            "switch-tab-prev" => Self::SwitchTabPrev,
            "detach-tab" => Self::DetachTab,
            "preferences" => Self::Preferences,
            "quit" => Self::Quit,
            _ => return None,
        })
    }
}

/// 一个按键组合（键名统一小写 + 下划线，不含修饰键的布局差异）
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyPress {
    pub key: String,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub super_key: bool,
}

impl KeyPress {
    pub fn new(key: &str) -> Self {
        Self {
            key: normalize_key(key),
            ctrl: false,
            shift: false,
            alt: false,
            super_key: false,
        }
    }

    /// 转成 GTK 的 accelerator 写法，用来喂 `GtkShortcutTrigger`
    pub fn to_accel(&self) -> String {
        let mut accel = String::new();
        if self.ctrl {
            accel.push_str("<Control>");
        }
        if self.shift {
            accel.push_str("<Shift>");
        }
        if self.alt {
            accel.push_str("<Alt>");
        }
        if self.super_key {
            accel.push_str("<Super>");
        }
        // F1–F12 在 GDK 里是大写的
        if let Some(rest) = self.key.strip_prefix('f') {
            if let Ok(n) = rest.parse::<u8>() {
                accel.push('F');
                accel.push_str(&n.to_string());
                return accel;
            }
        }
        accel.push_str(gtk_key_name(&self.key));
        accel
    }

    /// 解析 `<Control><Shift>t` 或 `ctrl+shift+t` 两种写法
    pub fn parse(spec: &str) -> Self {
        let mut kp = Self::new("");
        let mut rest = spec.trim();
        let mut saw_angle = false;

        // 尖括号写法：<Control><Shift>t
        while let Some(stripped) = rest.strip_prefix('<') {
            match stripped.find('>') {
                Some(end) => {
                    kp.apply_modifier(&stripped[..end]);
                    rest = &stripped[end + 1..];
                    saw_angle = true;
                }
                None => break,
            }
        }

        if saw_angle {
            kp.key = normalize_key(rest);
        } else {
            // `ctrl+shift+t` 写法（键名是最后一个 `+` 之后的部分）
            let (mods, key) = match spec.rsplit_once('+') {
                Some((head, tail)) if !tail.trim().is_empty() => (head, tail),
                Some((head, _)) => (head, "+"),
                None => ("", spec),
            };
            for m in mods.split('+') {
                kp.apply_modifier(m);
            }
            kp.key = normalize_key(key);
        }

        kp
    }

    fn apply_modifier(&mut self, name: &str) {
        match name.trim().to_ascii_lowercase().as_str() {
            "control" | "ctrl" | "primary" => self.ctrl = true,
            "shift" => self.shift = true,
            "alt" | "mod1" => self.alt = true,
            "super" | "win" | "meta" => self.super_key = true,
            _ => {}
        }
    }
}

/// 键名归一化：大小写、空格、常见别名
///
/// UI 层把 `gdk::Key::name()`（"T" / "Page_Up" / "plus"）丢进来，
/// 匹配逻辑就能和配置文件里的写法对齐。
pub fn normalize_key(key: &str) -> String {
    let key = key.trim().to_ascii_lowercase();
    match key.as_str() {
        "pageup" | "page-up" | "prior" => "page_up".to_string(),
        "pagedown" | "page-down" | "next" => "page_down".to_string(),
        "esc" => "escape".to_string(),
        "enter" | "return" => "return".to_string(),
        "del" => "delete".to_string(),
        "+" | "equal" | "=" => "plus".to_string(),
        "-" | "underscore" => "minus".to_string(),
        _ => key,
    }
}

/// 内部统一的下划线小写写法 → GDK 的键名
fn gtk_key_name(key: &str) -> &str {
    match key {
        "page_up" => "Page_Up",
        "page_down" => "Page_Down",
        "escape" => "Escape",
        "return" => "Return",
        "insert" => "Insert",
        "delete" => "Delete",
        "home" => "Home",
        "end" => "End",
        "tab" => "Tab",
        "backspace" => "BackSpace",
        _ => key,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub key: KeyPress,
    pub action: Action,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownAction(pub String);

impl fmt::Display for UnknownAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "不认识的动作: {}", self.0)
    }
}

impl std::error::Error for UnknownAction {}

/// 一组绑定（后续由配置文件覆盖，语义同 gnome-terminal 的 keybindings）
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Keymap {
    bindings: Vec<Binding>,
}

impl Keymap {
    /// gnome-terminal 的默认键位
    pub fn gnome() -> Self {
        let mut map = Self::default();
        for (spec, action) in [
            ("<Control><Shift>t", Action::NewTab),
            ("<Control><Shift>n", Action::NewWindow),
            ("<Control><Shift>w", Action::CloseTab),
            ("<Control><Shift>q", Action::Quit),
            ("<Control><Shift>c", Action::Copy),
            ("<Control><Shift>v", Action::Paste),
            ("<Control><Shift>a", Action::SelectAll),
            ("<Control><Shift>f", Action::Find),
            ("<Control>plus", Action::ZoomIn),
            ("<Control>minus", Action::ZoomOut),
            ("<Control>0", Action::ZoomReset),
            ("<Control>page_down", Action::SwitchTabNext),
            ("<Control>page_up", Action::SwitchTabPrev),
            ("<Control><Shift>page_down", Action::SwitchTabNext),
            ("<Control><Shift>page_up", Action::SwitchTabPrev),
            ("<Control><Shift>d", Action::DetachTab),
            ("<Control>comma", Action::Preferences),
            ("F11", Action::Fullscreen),
        ] {
            map.bind(spec, action);
        }
        map
    }

    /// 加/改一条绑定（同键位后写覆盖先写）
    pub fn bind(&mut self, spec: &str, action: Action) {
        let key = KeyPress::parse(spec);
        if let Some(existing) = self.bindings.iter_mut().find(|b| b.key == key) {
            existing.action = action;
        } else {
            self.bindings.push(Binding { key, action });
        }
    }

    /// 从 `("action-name", "ctrl+shift+t")` 列表构建（配置文件用）
    pub fn from_pairs<S: AsRef<str>>(pairs: &[(S, S)]) -> Result<Self, UnknownAction> {
        let mut map = Self::gnome();
        for (action, keys) in pairs {
            let action = Action::from_name(action.as_ref())
                .ok_or_else(|| UnknownAction(action.as_ref().to_string()))?;
            map.bind(keys.as_ref(), action);
        }
        Ok(map)
    }

    pub fn action_for(&self, key: &KeyPress) -> Option<Action> {
        self.bindings
            .iter()
            .find(|b| b.key == *key)
            .map(|b| b.action)
    }

    pub fn bindings(&self) -> &[Binding] {
        &self.bindings
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(key: &str, ctrl: bool, shift: bool) -> KeyPress {
        KeyPress {
            key: key.into(),
            ctrl,
            shift,
            alt: false,
            super_key: false,
        }
    }

    #[test]
    fn parse_angle_bracket_form() {
        let kp = KeyPress::parse("<Control><Shift>t");
        assert_eq!(kp, press("t", true, true));

        let kp = KeyPress::parse("<Ctrl><Alt><Super>F11");
        assert!(kp.ctrl && kp.alt && kp.super_key && !kp.shift);
        assert_eq!(kp.key, "f11");
    }

    #[test]
    fn parse_plus_form() {
        let kp = KeyPress::parse("ctrl+shift+T");
        assert_eq!(kp, press("t", true, true));
    }

    #[test]
    fn key_aliases() {
        assert_eq!(KeyPress::parse("Page_Up").key, "page_up");
        assert_eq!(KeyPress::parse("ctrl+PageUp").key, "page_up");
        assert_eq!(KeyPress::parse("<Control>+").key, "plus");
    }

    #[test]
    fn accel_strings() {
        assert_eq!(
            KeyPress::parse("<Control><Shift>t").to_accel(),
            "<Control><Shift>t"
        );
        assert_eq!(
            KeyPress::parse("ctrl+Page_Up").to_accel(),
            "<Control>Page_Up"
        );
        assert_eq!(KeyPress::parse("F11").to_accel(), "F11");
        assert_eq!(KeyPress::parse("<Control>plus").to_accel(), "<Control>plus");
        assert_eq!(KeyPress::parse("<Control>0").to_accel(), "<Control>0");
    }

    #[test]
    fn default_bindings() {
        let map = Keymap::gnome();
        assert_eq!(
            map.action_for(&press("t", true, true)),
            Some(Action::NewTab)
        );
        assert_eq!(
            map.action_for(&press("w", true, true)),
            Some(Action::CloseTab)
        );
        assert_eq!(map.action_for(&press("c", true, true)), Some(Action::Copy));
        assert_eq!(map.action_for(&press("v", true, true)), Some(Action::Paste));
        assert_eq!(map.action_for(&press("f", true, true)), Some(Action::Find));
        assert_eq!(
            map.action_for(&press("f11", false, false)),
            Some(Action::Fullscreen)
        );
        assert_eq!(
            map.action_for(&press("plus", true, false)),
            Some(Action::ZoomIn)
        );
    }

    #[test]
    fn ctrl_c_is_not_copy() {
        let map = Keymap::gnome();
        assert_eq!(map.action_for(&press("c", true, false)), None);
        // Ctrl+V 同理，留给终端的字面输入
        assert_eq!(map.action_for(&press("v", true, false)), None);
    }

    #[test]
    fn rebinding_overrides() {
        let map = Keymap::from_pairs(&[("copy", "ctrl+insert")]).unwrap();
        assert_eq!(
            map.action_for(&press("insert", true, false)),
            Some(Action::Copy)
        );
        assert_eq!(map.action_for(&press("c", true, true)), Some(Action::Copy));
        assert_eq!(
            Keymap::from_pairs(&[("no-such-action", "ctrl+x")]).unwrap_err(),
            UnknownAction("no-such-action".into())
        );
    }

    #[test]
    fn action_names_map_to_gactions() {
        assert_eq!(Action::NewTab.action_name(), Some("win.new-tab"));
        assert_eq!(Action::Quit.action_name(), Some("app.quit"));
        assert_eq!(Action::Find.action_name(), Some("win.find"));
        assert_eq!(Action::SelectAll.action_name(), Some("win.select-all"));
    }

    #[test]
    fn action_names_roundtrip() {
        for action in [
            Action::NewTab,
            Action::Copy,
            Action::ZoomReset,
            Action::SwitchTabPrev,
            Action::Quit,
        ] {
            assert_eq!(Action::from_name(action.name()), Some(action));
        }
    }
}
