//! 快捷键：动作清单 + 加速键（accelerator）解析。
//!
//! 这一份被三个进程共用，**必须保持纯逻辑**（无 GTK、无 gio）：
//!
//! | 使用者 | 用途 |
//! |---|---|
//! | 设置中心 | 列出动作、显示当前键、录制新键前先校验 |
//! | `mojia-shell` | 读 `org.mojia.wm.keybindings` → 经 ctl-socket 下发 |
//! | `mojia-comp` | 匹配真实按键 → 执行动作（它不链接 GTK，所以解析器在这里） |
//!
//! 解析器覆盖 GNOME 会写进 dconf 的写法（`<Super>q`、`<Shift><Alt>Tab`、
//! `<Super>Page_Up`）；遇到它不认识的键名返回 `None`，调用方负责打日志/提示，
//! **不要猜**。

/// 修饰键位掩码。和合成器匹配用的是同一套，改动要两边一起改。
pub mod mods {
    pub const SHIFT: u8 = 1 << 0;
    pub const CTRL: u8 = 1 << 1;
    pub const ALT: u8 = 1 << 2;
    pub const SUPER: u8 = 1 << 3;
}

/// 一个加速键：修饰键掩码 + XKB keysym。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accelerator {
    pub mods: u8,
    pub key: u32,
}

impl Accelerator {
    pub fn has_modifier(&self) -> bool {
        self.mods & (mods::CTRL | mods::ALT | mods::SUPER) != 0
    }

    /// 不带修饰键也安全吗？
    ///
    /// 普通字母/数字**必须**带修饰键，否则打字就会被当成快捷键（`a` 关窗口）。
    /// 但 `Print` 和功能键本来就是"按一下做一件事"的，GNOME 的截图默认就是
    /// 裸 `<Print>` —— 这类键允许没有修饰键。
    pub fn modifierless_ok(&self) -> bool {
        self.key == 0xff61 // Print
            || (0xffbe..=0xffc9).contains(&self.key) // F1..F12
    }
}

/// 一个可绑定的动作。
///
/// 顺序就是设置界面的显示顺序；`id()` 同时是 gsettings 的键名与合成器 IPC 的
/// 动作名（只写一次）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyAction {
    CloseWindow,
    MinimizeWindow,
    SwitchWindows,
    SwitchWindowsBackward,
    ToggleOverview,
    LockScreen,
    QuitSession,
    /// 交互截图：拖选区截一块（Shell 负责界面，合成器只转发按键）
    Screenshot,
    SnapLeft,
    SnapRight,
    Maximize,
    Unmaximize,
    PrevWorkspace,
    NextWorkspace,
    /// 1..=9
    SwitchWorkspace(u8),
    /// 1..=9
    MoveToWorkspace(u8),
}

// 9 个工作区的元数据用静态表，避免运行时拼字符串（KeyDef 里全是 &'static str）。
const WS_SWITCH_IDS: [&str; 9] = [
    "switch-to-workspace-1",
    "switch-to-workspace-2",
    "switch-to-workspace-3",
    "switch-to-workspace-4",
    "switch-to-workspace-5",
    "switch-to-workspace-6",
    "switch-to-workspace-7",
    "switch-to-workspace-8",
    "switch-to-workspace-9",
];

const WS_MOVE_IDS: [&str; 9] = [
    "move-to-workspace-1",
    "move-to-workspace-2",
    "move-to-workspace-3",
    "move-to-workspace-4",
    "move-to-workspace-5",
    "move-to-workspace-6",
    "move-to-workspace-7",
    "move-to-workspace-8",
    "move-to-workspace-9",
];

const WS_SWITCH_KEY_IDS: [&str; 9] = [
    "keyboard.switch-to-workspace-1",
    "keyboard.switch-to-workspace-2",
    "keyboard.switch-to-workspace-3",
    "keyboard.switch-to-workspace-4",
    "keyboard.switch-to-workspace-5",
    "keyboard.switch-to-workspace-6",
    "keyboard.switch-to-workspace-7",
    "keyboard.switch-to-workspace-8",
    "keyboard.switch-to-workspace-9",
];

const WS_MOVE_KEY_IDS: [&str; 9] = [
    "keyboard.move-to-workspace-1",
    "keyboard.move-to-workspace-2",
    "keyboard.move-to-workspace-3",
    "keyboard.move-to-workspace-4",
    "keyboard.move-to-workspace-5",
    "keyboard.move-to-workspace-6",
    "keyboard.move-to-workspace-7",
    "keyboard.move-to-workspace-8",
    "keyboard.move-to-workspace-9",
];

const WS_TITLES_ZH: [&str; 9] = [
    "工作区 1",
    "工作区 2",
    "工作区 3",
    "工作区 4",
    "工作区 5",
    "工作区 6",
    "工作区 7",
    "工作区 8",
    "工作区 9",
];

const WS_TITLES_EN: [&str; 9] = [
    "Workspace 1",
    "Workspace 2",
    "Workspace 3",
    "Workspace 4",
    "Workspace 5",
    "Workspace 6",
    "Workspace 7",
    "Workspace 8",
    "Workspace 9",
];

const WS_SWITCH_DEFAULTS: [&[&str]; 9] = [
    &["<Super>1"],
    &["<Super>2"],
    &["<Super>3"],
    &["<Super>4"],
    &["<Super>5"],
    &["<Super>6"],
    &["<Super>7"],
    &["<Super>8"],
    &["<Super>9"],
];

const WS_MOVE_DEFAULTS: [&[&str]; 9] = [
    &["<Shift><Super>1"],
    &["<Shift><Super>2"],
    &["<Shift><Super>3"],
    &["<Shift><Super>4"],
    &["<Shift><Super>5"],
    &["<Shift><Super>6"],
    &["<Shift><Super>7"],
    &["<Shift><Super>8"],
    &["<Shift><Super>9"],
];

/// GNOME 没有对应键的动作（首次继承时跳过它们，保留我们自己的默认值）。
/// 只用于测试/文档：真正判断以 `KeyAction::gnome_source()` 为准。
pub const ACTIONS_NOT_IN_GNOME: &[KeyAction] = &[KeyAction::LockScreen, KeyAction::QuitSession];

/// 全部动作，顺序即界面顺序。
pub const ACTIONS: &[KeyAction] = &[KeyAction::CloseWindow, KeyAction::MinimizeWindow, KeyAction::SwitchWindows, KeyAction::SwitchWindowsBackward, KeyAction::ToggleOverview, KeyAction::LockScreen, KeyAction::QuitSession, KeyAction::Screenshot, KeyAction::SnapLeft, KeyAction::SnapRight, KeyAction::Maximize, KeyAction::Unmaximize, KeyAction::PrevWorkspace, KeyAction::NextWorkspace, KeyAction::SwitchWorkspace(1), KeyAction::SwitchWorkspace(2), KeyAction::SwitchWorkspace(3), KeyAction::SwitchWorkspace(4), KeyAction::SwitchWorkspace(5), KeyAction::SwitchWorkspace(6), KeyAction::SwitchWorkspace(7), KeyAction::SwitchWorkspace(8), KeyAction::SwitchWorkspace(9), KeyAction::MoveToWorkspace(1), KeyAction::MoveToWorkspace(2), KeyAction::MoveToWorkspace(3), KeyAction::MoveToWorkspace(4), KeyAction::MoveToWorkspace(5), KeyAction::MoveToWorkspace(6), KeyAction::MoveToWorkspace(7), KeyAction::MoveToWorkspace(8), KeyAction::MoveToWorkspace(9)];

impl KeyAction {
    /// gsettings 键名，也是 IPC 里的动作名。
    pub fn id(self) -> &'static str {
        match self {
            Self::CloseWindow => "close-window",
            Self::MinimizeWindow => "minimize-window",
            Self::SwitchWindows => "switch-windows",
            Self::SwitchWindowsBackward => "switch-windows-backward",
            Self::ToggleOverview => "toggle-overview",
            Self::LockScreen => "lock-screen",
            Self::QuitSession => "quit-session",
            Self::Screenshot => "screenshot",
            Self::SnapLeft => "move-to-side-w",
            Self::SnapRight => "move-to-side-e",
            Self::Maximize => "toggle-maximized",
            Self::Unmaximize => "unmaximize",
            Self::PrevWorkspace => "switch-to-workspace-left",
            Self::NextWorkspace => "switch-to-workspace-right",
            Self::SwitchWorkspace(n) => WS_SWITCH_IDS[n.clamp(1, 9) as usize - 1],
            Self::MoveToWorkspace(n) => WS_MOVE_IDS[n.clamp(1, 9) as usize - 1],
        }
    }

    /// 在设置中心里的键 ID（`<pane>.<name>`）。
    pub fn key_id(self) -> &'static str {
        match self {
            Self::CloseWindow => "keyboard.close-window",
            Self::MinimizeWindow => "keyboard.minimize-window",
            Self::SwitchWindows => "keyboard.switch-windows",
            Self::SwitchWindowsBackward => "keyboard.switch-windows-backward",
            Self::ToggleOverview => "keyboard.toggle-overview",
            Self::LockScreen => "keyboard.lock-screen",
            Self::QuitSession => "keyboard.quit-session",
            Self::Screenshot => "keyboard.screenshot",
            Self::SnapLeft => "keyboard.move-to-side-w",
            Self::SnapRight => "keyboard.move-to-side-e",
            Self::Maximize => "keyboard.toggle-maximized",
            Self::Unmaximize => "keyboard.unmaximize",
            Self::PrevWorkspace => "keyboard.switch-to-workspace-left",
            Self::NextWorkspace => "keyboard.switch-to-workspace-right",
            Self::SwitchWorkspace(n) => WS_SWITCH_KEY_IDS[n.clamp(1, 9) as usize - 1],
            Self::MoveToWorkspace(n) => WS_MOVE_KEY_IDS[n.clamp(1, 9) as usize - 1],
        }
    }

    pub fn title_zh(self) -> &'static str {
        match self {
            Self::CloseWindow => "关闭窗口",
            Self::MinimizeWindow => "最小化窗口",
            Self::SwitchWindows => "切换窗口",
            Self::SwitchWindowsBackward => "反向切换窗口",
            Self::ToggleOverview => "概览",
            Self::LockScreen => "锁定屏幕",
            Self::QuitSession => "退出会话",
            Self::Screenshot => "截图",
            Self::SnapLeft => "左半屏",
            Self::SnapRight => "右半屏",
            Self::Maximize => "最大化",
            Self::Unmaximize => "还原 / 取消最大化",
            Self::PrevWorkspace => "上一个工作区",
            Self::NextWorkspace => "下一个工作区",
            Self::SwitchWorkspace(n) => WS_TITLES_ZH[n.clamp(1, 9) as usize - 1],
            Self::MoveToWorkspace(n) => {
                ["把窗口移到工作区 1", "把窗口移到工作区 2", "把窗口移到工作区 3",
                 "把窗口移到工作区 4", "把窗口移到工作区 5", "把窗口移到工作区 6",
                 "把窗口移到工作区 7", "把窗口移到工作区 8", "把窗口移到工作区 9"]
                    [n.clamp(1, 9) as usize - 1]
            }
        }
    }

    pub fn title_en(self) -> &'static str {
        match self {
            Self::CloseWindow => "Close Window",
            Self::MinimizeWindow => "Minimize Window",
            Self::SwitchWindows => "Switch Windows",
            Self::SwitchWindowsBackward => "Switch Windows Backward",
            Self::ToggleOverview => "Overview",
            Self::LockScreen => "Lock Screen",
            Self::QuitSession => "Quit Session",
            Self::Screenshot => "Screenshot",
            Self::SnapLeft => "Snap Left",
            Self::SnapRight => "Snap Right",
            Self::Maximize => "Maximize",
            Self::Unmaximize => "Restore",
            Self::PrevWorkspace => "Previous Workspace",
            Self::NextWorkspace => "Next Workspace",
            Self::SwitchWorkspace(n) => WS_TITLES_EN[n.clamp(1, 9) as usize - 1],
            Self::MoveToWorkspace(n) => WS_TITLES_EN[n.clamp(1, 9) as usize - 1],
        }
    }

    /// 在设置中心的哪个 section 里（窗口类 / 工作区类）。
    pub fn section(self) -> &'static str {
        match self {
            Self::SwitchWorkspace(_) | Self::MoveToWorkspace(_) => "workspace",
            _ => "window",
        }
    }

    /// 设置界面里的副标题（每个动作一句，别让 31 行都长一样）。
    pub fn subtitle_zh(self) -> &'static str {
        match self {
            Self::CloseWindow => "关闭当前聚焦的窗口。",
            Self::MinimizeWindow => "收起到 Dock；再点 Dock 图标回来。",
            Self::SwitchWindows => "按最近使用顺序切换；松开修饰键即确认。",
            Self::SwitchWindowsBackward => "反向循环。",
            Self::ToggleOverview => "打开/关闭概览（应用网格 + 窗口缩略图）。",
            Self::LockScreen => "锁定后需要密码才能回来。",
            Self::QuitSession => "退出整个合成器会话（调试用）。",
            Self::Screenshot => "拖一块区域截图；回车 = 整屏，Esc 取消。存到图片目录并复制到剪贴板。",
            Self::SnapLeft | Self::SnapRight => "吸附到半屏。",
            Self::Maximize => "最大化或还原。",
            Self::Unmaximize => "取消最大化 / 吸附。",
            Self::PrevWorkspace | Self::NextWorkspace => "循环切换前后工作区。",
            Self::SwitchWorkspace(_) => "切到该工作区。",
            Self::MoveToWorkspace(_) => "把当前窗口搬过去并跟过去。",
        }
    }

    pub fn subtitle_en(self) -> &'static str {
        match self {
            Self::CloseWindow => "Close the focused window.",
            Self::MinimizeWindow => "Hide it in the dock; click the dock icon to bring it back.",
            Self::SwitchWindows => "Most-recently-used order; release the modifier to confirm.",
            Self::SwitchWindowsBackward => "Cycle in reverse.",
            Self::ToggleOverview => "Open or close the overview (app grid + window thumbnails).",
            Self::LockScreen => "Requires a password to come back.",
            Self::QuitSession => "Quit the whole compositor session (debugging).",
            Self::Screenshot => "Drag to pick a region; Enter = whole screen, Esc cancels. Saves to Pictures and copies to the clipboard.",
            Self::SnapLeft | Self::SnapRight => "Snap to the half screen.",
            Self::Maximize => "Maximize or restore.",
            Self::Unmaximize => "Undo maximize / snap.",
            Self::PrevWorkspace | Self::NextWorkspace => "Cycle to the previous/next workspace.",
            Self::SwitchWorkspace(_) => "Switch to this workspace.",
            Self::MoveToWorkspace(_) => "Move the focused window there and follow it.",
        }
    }

    /// 默认快捷键（Super 系；`MOJIA_MOD_KEY` 会在解析时替换 Super）。
    pub fn default_accels(self) -> &'static [&'static str] {
        match self {
            Self::CloseWindow => &["<Super>q"],
            Self::MinimizeWindow => &["<Super>h"],
            Self::SwitchWindows => &["<Alt>Tab"],
            Self::SwitchWindowsBackward => &["<Shift><Alt>Tab"],
            Self::ToggleOverview => &["<Super>a"],
            Self::LockScreen => &["<Super>l"],
            Self::QuitSession => &["<Super>Escape"],
            // 裸 `Print`（不带尖括号）：GNOME 的写法，尖括号里只放修饰键
            Self::Screenshot => &["Print"],
            Self::SnapLeft => &["<Super>Left"],
            Self::SnapRight => &["<Super>Right"],
            Self::Maximize => &["<Super>Up"],
            Self::Unmaximize => &["<Super>Down"],
            Self::PrevWorkspace => &["<Super>Page_Up"],
            Self::NextWorkspace => &["<Super>Page_Down"],
            Self::SwitchWorkspace(n) => WS_SWITCH_DEFAULTS[n.clamp(1, 9) as usize - 1],
            Self::MoveToWorkspace(n) => WS_MOVE_DEFAULTS[n.clamp(1, 9) as usize - 1],
        }
    }

    /// 同义/同名的 GNOME 键（首次运行只继承**用户改过**的值，见 docs/22 §13.4）。
    pub fn gnome_source(self) -> Option<(&'static str, &'static str)> {
        const WM: &str = "org.gnome.desktop.wm.keybindings";
        const SHELL: &str = "org.gnome.shell.keybindings";
        Some(match self {
            Self::CloseWindow => (WM, "close"),
            Self::MinimizeWindow => (WM, "minimize"),
            Self::SwitchWindows => (WM, "switch-windows"),
            Self::SwitchWindowsBackward => (WM, "switch-windows-backward"),
            Self::Maximize => (WM, "toggle-maximized"),
            Self::Unmaximize => (WM, "unmaximize"),
            Self::SnapLeft => (WM, "move-to-side-w"),
            Self::SnapRight => (WM, "move-to-side-e"),
            Self::PrevWorkspace => (WM, "switch-to-workspace-left"),
            Self::NextWorkspace => (WM, "switch-to-workspace-right"),
            Self::SwitchWorkspace(n) => (WM, WS_SWITCH_IDS[n.clamp(1, 9) as usize - 1]),
            Self::MoveToWorkspace(n) => (WM, WS_MOVE_IDS[n.clamp(1, 9) as usize - 1]),
            Self::ToggleOverview => (SHELL, "toggle-overview"),
            // GNOME 的截图入口（`<Shift><Primary>s`）；我们默认用 `<Print>`
            Self::Screenshot => (SHELL, "show-screenshot-ui"),
            // GNOME 把这两个放在 gsd 的 media-keys / mutter 里，语义也对不上
            Self::LockScreen | Self::QuitSession => return None,
        })
    }

    pub fn from_id(id: &str) -> Option<Self> {
        ACTIONS.iter().copied().find(|action| action.id() == id)
    }
}

// ---- 解析 ---------------------------------------------------------------

/// 键名（GNOME/GDK 的写法）→ XKB keysym。
///
/// 只收常见键：字母数字（单字符）+ 下面这张表。表外的键解析失败，
/// 设置中心会提示"暂不支持"，而不是写进去却不生效。
fn keysym_from_name(name: &str) -> Option<u32> {
    if name.chars().count() == 1 {
        let ch = name.chars().next()?;
        if ch.is_ascii_alphanumeric() {
            return Some(u32::from(ch.to_ascii_lowercase()));
        }
        if let Some(sym) = punctuation_keysym(ch) {
            return Some(sym);
        }
    }

    let sym = match name {
        "space" | "Space" => 0x0020,
        "Tab" => 0xff09,
        "BackSpace" => 0xff08,
        "Return" | "Enter" => 0xff0d,
        "Escape" | "Esc" => 0xff1b,
        "Delete" => 0xffff,
        "Insert" => 0xff63,
        "Home" => 0xff50,
        "End" => 0xff57,
        "Page_Up" | "Prior" => 0xff55,
        "Page_Down" | "Next" => 0xff56,
        "Left" => 0xff51,
        "Up" => 0xff52,
        "Right" => 0xff53,
        "Down" => 0xff54,
        "Print" => 0xff61,
        "Menu" => 0xff67,
        "F1" => 0xffbe, "F2" => 0xffbf, "F3" => 0xffc0, "F4" => 0xffc1,
        "F5" => 0xffc2, "F6" => 0xffc3, "F7" => 0xffc4, "F8" => 0xffc5,
        "F9" => 0xffc6, "F10" => 0xffc7, "F11" => 0xffc8, "F12" => 0xffc9,
        _ => return None,
    };
    Some(sym)
}

/// 单字符键里非字母数字的那些（`<Super>,` 之类）。keysym 值就是 ASCII。
fn punctuation_keysym(ch: char) -> Option<u32> {
    const ALLOWED: &str = "-=[]\\;',./`";
    if ALLOWED.contains(ch) {
        Some(ch as u32)
    } else {
        None
    }
}

/// 解析一个加速键字符串（`<Shift><Super>1`）。
pub fn parse_accel(raw: &str) -> Option<Accelerator> {
    parse_accel_with_mod(raw, None)
}

/// 解析，并把 `<Super>` 换成指定修饰键（nested 开发时 `MOJIA_MOD_KEY=ctrl` 用）。
pub fn parse_accel_with_mod(raw: &str, super_as: Option<&str>) -> Option<Accelerator> {
    let raw = match super_as {
        Some(replacement) => replace_super(raw, replacement),
        None => raw.to_string(),
    };

    let mut rest = raw.as_str();
    let mut mask = 0u8;

    while let Some(stripped) = rest.strip_prefix('<') {
        let (token, after) = stripped.split_once('>')?;
        mask |= match token.to_ascii_lowercase().as_str() {
            "shift" => mods::SHIFT,
            "ctrl" | "control" | "primary" => mods::CTRL,
            "alt" | "mod1" => mods::ALT,
            "super" | "meta" | "logo" | "mod4" => mods::SUPER,
            _ => return None,
        };
        rest = after;
    }

    let key = keysym_from_name(rest)?;
    Some(Accelerator { mods: mask, key })
}

/// 把 `<Super>` 换成别的修饰键（其余修饰键原样保留）。
pub fn replace_super(raw: &str, replacement: &str) -> String {
    raw.replace("<Super>", &format!("<{replacement}>"))
}

/// 规范写法：修饰键按 Shift→Ctrl→Alt→Super 排，字母统一小写。
/// 用于显示与"是否与别人冲突"的比较。
pub fn normalize_accel(raw: &str) -> Option<String> {
    let accel = parse_accel(raw)?;
    let key = keysym_to_name(accel.key)?;
    let mut out = String::new();
    if accel.mods & mods::SHIFT != 0 {
        out.push_str("<Shift>");
    }
    if accel.mods & mods::CTRL != 0 {
        out.push_str("<Control>");
    }
    if accel.mods & mods::ALT != 0 {
        out.push_str("<Alt>");
    }
    if accel.mods & mods::SUPER != 0 {
        out.push_str("<Super>");
    }
    out.push_str(&key);
    Some(out)
}

/// keysym → GNOME/GDK 风格的键名（`normalize_accel` 用）。
pub fn keysym_to_name(sym: u32) -> Option<String> {
    if (u32::from(b'a')..=u32::from(b'z')).contains(&sym)
        || (u32::from(b'0')..=u32::from(b'9')).contains(&sym)
    {
        return Some(char::from_u32(sym)?.to_string());
    }
    if sym == 0x20 {
        return Some("space".to_string());
    }
    // 其余可打印 ASCII（`<Super>,` 这种）
    if (0x21..=0x7e).contains(&sym) {
        return char::from_u32(sym).map(|ch| ch.to_string());
    }
    const NAMED: &[(u32, &str)] = &[
        (0xff09, "Tab"), (0xff08, "BackSpace"), (0xff0d, "Return"), (0xff1b, "Escape"),
        (0xffff, "Delete"), (0xff63, "Insert"), (0xff50, "Home"), (0xff57, "End"),
        (0xff55, "Page_Up"), (0xff56, "Page_Down"), (0xff51, "Left"), (0xff52, "Up"),
        (0xff53, "Right"), (0xff54, "Down"), (0xff61, "Print"), (0xff67, "Menu"),
        (0xffbe, "F1"), (0xffbf, "F2"), (0xffc0, "F3"), (0xffc1, "F4"),
        (0xffc2, "F5"), (0xffc3, "F6"), (0xffc4, "F7"), (0xffc5, "F8"),
        (0xffc6, "F9"), (0xffc7, "F10"), (0xffc8, "F11"), (0xffc9, "F12"),
    ];
    NAMED.iter().find(|(code, _)| *code == sym).map(|(_, name)| (*name).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_ids_are_unique() {
        let mut ids: Vec<&str> = ACTIONS.iter().map(|action| action.id()).collect();
        ids.sort_unstable();
        let count = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), count, "动作 ID 重复");
    }

    #[test]
    fn key_ids_are_unique_and_prefixed() {
        let mut ids: Vec<&str> = ACTIONS.iter().map(|action| action.key_id()).collect();
        assert!(ids.iter().all(|id| id.starts_with("keyboard.")));
        ids.sort_unstable();
        let count = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), count, "键 ID 重复");
    }

    #[test]
    fn every_action_round_trips_through_its_id() {
        for action in ACTIONS {
            assert_eq!(KeyAction::from_id(action.id()), Some(*action), "{}", action.id());
        }
    }

    #[test]
    fn default_accels_parse() {
        for action in ACTIONS {
            for accel in action.default_accels() {
                let parsed = parse_accel(accel)
                    .unwrap_or_else(|| panic!("{} 的默认键 {accel} 解析不了", action.id()));
                assert!(
                    parsed.has_modifier() || parsed.modifierless_ok(),
                    "{} 的默认键 {accel} 没有修饰键，也不是 Print/功能键",
                    action.id()
                );
            }
        }
    }

    #[test]
    fn parses_gnome_style_accels() {
        let accel = parse_accel("<Shift><Alt>Tab").unwrap();
        assert_eq!(accel.mods, mods::SHIFT | mods::ALT);
        assert_eq!(accel.key, 0xff09);

        let accel = parse_accel("<Super>Page_Up").unwrap();
        assert_eq!(accel.mods, mods::SUPER);
        assert_eq!(accel.key, 0xff55);

        let accel = parse_accel("<Ctrl><Super>1").unwrap();
        assert_eq!(accel.mods, mods::CTRL | mods::SUPER);
        assert_eq!(accel.key, u32::from(b'1'));
    }

    #[test]
    fn rejects_unknown_keys_and_bare_modifiers() {
        assert!(parse_accel("<Super>").is_none());
        assert!(parse_accel("<Hyper>q").is_none());
        assert!(parse_accel("<Super>Nope").is_none());
        assert!(parse_accel("q").is_some(), "无修饰键也能解析（调用方决定是否接受）");
    }

    #[test]
    fn normalize_is_canonical_and_stable() {
        assert_eq!(normalize_accel("<Super><Shift>1").as_deref(), Some("<Shift><Super>1"));
        assert_eq!(normalize_accel("<super>Q").as_deref(), Some("<Super>q"));
        assert_eq!(normalize_accel("<Control><Alt>t").as_deref(), Some("<Control><Alt>t"));
        // 规范化之后必须还能解析，且结果不变
        let once = normalize_accel("<Shift><Super>1").unwrap();
        assert_eq!(normalize_accel(&once).unwrap(), once);
    }

    #[test]
    fn mod_override_replaces_super_only() {
        let accel = parse_accel_with_mod("<Super>q", Some("Control")).unwrap();
        assert_eq!(accel.mods, mods::CTRL);
        let accel = parse_accel_with_mod("<Shift><Super>1", Some("Alt")).unwrap();
        assert_eq!(accel.mods, mods::SHIFT | mods::ALT);
        // 不带 <Super> 的键不受影响
        let accel = parse_accel_with_mod("<Control>q", Some("Alt")).unwrap();
        assert_eq!(accel.mods, mods::CTRL);
    }

    #[test]
    fn workspace_actions_cover_one_to_nine() {
        for index in 1..=9u8 {
            assert!(KeyAction::SwitchWorkspace(index).id().ends_with(&index.to_string()));
            assert!(KeyAction::MoveToWorkspace(index).key_id().contains("move-to-workspace"));
            assert!(KeyAction::SwitchWorkspace(index).default_accels()[0].contains(&index.to_string()));
        }
    }
}
