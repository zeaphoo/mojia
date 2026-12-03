//! 合成器侧的快捷键表：`(修饰键掩码, keysym) → 动作`。
//!
//! 三个来源，优先级从高到低：
//! 1. Shell 经 ctl-socket 下发的 `SetKeybindings`（来自 `org.mojia.wm.keybindings`）
//! 2. 没连 Shell 时的内置默认表（`KeyAction::default_accels()` + `--mod-key` 替换）
//!
//! 解析器在 `mojia-settings-core`（合成器不链接 GTK，Android 那边也一样）：
//! Shell、设置中心、合成器必须对"`<Super>q` 是哪个 keysym"有同一个答案。

use mojia_settings_core::keymap::{parse_accel_with_mod, Accelerator, KeyAction};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    pub accel: Accelerator,
    pub action: KeyAction,
}

#[derive(Debug, Clone, Default)]
pub struct Keymap {
    bindings: Vec<Binding>,
}

impl Keymap {
    /// 内置表：把每个动作的默认 accelerator 解析成 (mods, keysym)。
    ///
    /// `super_as` 是 nested 开发用的替换（`MOJIA_MOD_KEY=ctrl` → `<Super>` 换成 `<Control>`）。
    pub fn builtin(super_as: Option<&str>) -> Self {
        let mut keymap = Self::default();
        for action in mojia_settings_core::keymap::ACTIONS {
            for accel in action.default_accels() {
                match parse_accel_with_mod(accel, super_as) {
                    Some(parsed) => keymap.push(*action, parsed),
                    None => tracing::warn!(action = action.id(), accel, "内置快捷键解析失败"),
                }
            }
        }
        keymap
    }

    /// 从 Shell 下发的 `(动作 ID, accelerator 列表)` 构建。
    ///
    /// 返回解析失败的条目（Shell 会记日志；不猜、不静默丢弃）。
    pub fn from_wire(items: &[(String, Vec<String>)], super_as: Option<&str>) -> (Self, Vec<String>) {
        let mut keymap = Self::default();
        let mut rejected = Vec::new();

        for (action_id, accels) in items {
            let Some(action) = KeyAction::from_id(action_id) else {
                rejected.push(format!("{action_id}: 合成器不认识这个动作"));
                continue;
            };
            if accels.is_empty() {
                // 用户主动解绑：动作保留在表外，按"没绑定"处理
                continue;
            }
            for accel in accels {
                match parse_accel_with_mod(accel, super_as) {
                    Some(parsed) => keymap.push(action, parsed),
                    None => rejected.push(format!("{action_id}: 解析不了 {accel}")),
                }
            }
        }

        (keymap, rejected)
    }

    /// 插入一条；同一个 accelerator 已被占用时**后来的覆盖先来的**
    /// （与 gsettings 的"后写生效"一致，避免两个动作抢同一个键）。
    pub fn push(&mut self, action: KeyAction, accel: Accelerator) {
        self.bindings.retain(|binding| binding.accel != accel);
        self.bindings.push(Binding { accel, action });
    }

    pub fn lookup(&self, mods: u8, key: u32) -> Option<KeyAction> {
        self.bindings
            .iter()
            .find(|binding| binding.accel.mods == mods && binding.accel.key == key)
            .map(|binding| binding.action)
    }

    pub fn len(&self) -> usize {
        self.bindings.len()
    }
}

/// 媒体键：**没有修饰键**，不属于可配置的快捷键表，由 Shell 处理（调音量 + 画 OSD）。
///
/// 用裸 keysym 值而不是 smithay 的常量名：这些是 XKB 里稳定了二十年的值，
/// 而且一眼能看出对应哪个键。
pub fn media_key(raw: u32) -> Option<&'static str> {
    Some(match raw {
        0x1008_ff13 => "volume-up",   // XF86AudioRaiseVolume
        0x1008_ff11 => "volume-down", // XF86AudioLowerVolume
        0x1008_ff12 => "mute",        // XF86AudioMute
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mojia_settings_core::keymap::mods;

    #[test]
    fn builtin_table_contains_readme_shortcuts() {
        let keymap = Keymap::builtin(None);
        assert_eq!(keymap.lookup(mods::SUPER, u32::from(b'q')), Some(KeyAction::CloseWindow));
        assert_eq!(keymap.lookup(mods::ALT, 0xff09), Some(KeyAction::SwitchWindows));
        assert_eq!(
            keymap.lookup(mods::SUPER, u32::from(b'3')),
            Some(KeyAction::SwitchWorkspace(3))
        );
        assert_eq!(
            keymap.lookup(mods::SUPER | mods::SHIFT, u32::from(b'3')),
            Some(KeyAction::MoveToWorkspace(3))
        );
        assert!(keymap.len() >= 30, "内置表只有 {} 条", keymap.len());
    }

    #[test]
    fn mod_override_moves_super_bindings() {
        let keymap = Keymap::builtin(Some("Control"));
        assert_eq!(keymap.lookup(mods::SUPER, u32::from(b'q')), None);
        assert_eq!(keymap.lookup(mods::CTRL, u32::from(b'q')), Some(KeyAction::CloseWindow));
        // Alt+Tab 不受影响
        assert_eq!(keymap.lookup(mods::ALT, 0xff09), Some(KeyAction::SwitchWindows));
    }

    #[test]
    fn wire_overrides_and_unknown_actions_are_reported() {
        let items = vec![
            ("close-window".to_string(), vec!["<Control>x".to_string()]),
            ("no-such-action".to_string(), vec!["<Super>z".to_string()]),
            ("minimize-window".to_string(), vec!["<Super>y".to_string(), "bogus".to_string()]),
            // 解绑：空列表
            ("toggle-overview".to_string(), vec![]),
        ];
        let (keymap, rejected) = Keymap::from_wire(&items, None);

        assert_eq!(keymap.lookup(mods::CTRL, u32::from(b'x')), Some(KeyAction::CloseWindow));
        assert_eq!(keymap.lookup(mods::SUPER, u32::from(b'y')), Some(KeyAction::MinimizeWindow));
        // 只上报了不合法的条目：bogus 与未知动作
        assert_eq!(rejected.len(), 2, "{rejected:?}");
        assert!(rejected.iter().any(|msg| msg.contains("no-such-action")));
        assert!(rejected.iter().any(|msg| msg.contains("bogus")));
        // 空列表 = 解绑，不会退化成默认值
        assert_eq!(keymap.lookup(mods::SUPER, u32::from(b'a')), None);
    }

    #[test]
    fn media_keys_are_recognised_and_do_not_collide_with_bindings() {
        assert_eq!(media_key(0x1008_ff13), Some("volume-up"));
        assert_eq!(media_key(0x1008_ff11), Some("volume-down"));
        assert_eq!(media_key(0x1008_ff12), Some("mute"));
        assert_eq!(media_key(u32::from(b'q')), None);
        // 媒体键没有修饰键；快捷键表里的条目都带修饰键，所以不会撞
        let keymap = Keymap::builtin(None);
        assert_eq!(keymap.lookup(0, 0x1008_ff13), None);
    }

    #[test]
    fn last_binding_wins_when_two_actions_share_a_key() {
        let mut keymap = Keymap::default();
        let accel = mojia_settings_core::keymap::parse_accel("<Super>k").unwrap();
        keymap.push(KeyAction::CloseWindow, accel);
        keymap.push(KeyAction::LockScreen, accel);
        assert_eq!(keymap.lookup(mods::SUPER, u32::from(b'k')), Some(KeyAction::LockScreen));
        assert_eq!(keymap.len(), 1);
    }
}
