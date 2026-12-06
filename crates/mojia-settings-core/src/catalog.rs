//! 键目录——**唯一**的键名/默认值/校验/归属来源。
//!
//! 合成器、Shell、设置 UI 都引用这里的 ID，字符串只写一次。
//! 加一个键之前先回答 [`KeyDef`] 的四个问题；`applied_by` 空的键不要进目录。
//!
//! 目前只有 S0 范围内的键（外观 6 个 + 时钟 4 个）。S1 会加
//! `org.mojia.shell` / `org.mojia.dock` / `org.mojia.wm` 的键（见 docs/22 §6）。

use std::sync::OnceLock;

use crate::key::{AppliedBy, ApplyScope, Backend, DefaultValue, KeyDef};
use crate::keymap::{ACTIONS, KeyAction};
use crate::value::{EnumChoice, Value, ValueType};

/// 层 1 的兼容 schema：外观/字体/时钟/空闲都复用 GNOME 的键（docs/01 DR-4）。
pub const SCHEMA_INTERFACE: &str = "org.gnome.desktop.interface";

/// 自有的 Dock 配置（`data/schemas/org.mojia.gschema.xml`）。
pub const SCHEMA_DOCK: &str = "org.mojia.dock";

/// 自有的快捷键（每个动作一个 `as` 键，见 `keymap::KeyAction`）。
pub const SCHEMA_KEYBINDINGS: &str = "org.mojia.wm.keybindings";

/// 自有的 Shell 行为（通知保留条数……）。
pub const SCHEMA_SHELL: &str = "org.mojia.shell";

/// 自有的输入法框架（启用哪些引擎）。
pub const SCHEMA_IME: &str = "org.mojia.ime";

/// GNOME 的工作区模式（动态 / 固定数量）。
pub const SCHEMA_MUTTER: &str = "org.gnome.mutter";

/// GNOME 的窗口管理器偏好（`num-workspaces`）。
pub const SCHEMA_WM_PREFERENCES: &str = "org.gnome.desktop.wm.preferences";

/// 自有的合成器设置（夜灯等）。
pub const SCHEMA_WM: &str = "org.mojia.wm";

/// 自有的会话级设置（语言/时区，`mojia-session` 启动时读）。
pub const SCHEMA_MOJIA_SESSION: &str = "org.mojia.session";

/// GNOME 的空闲/会话键（自动锁屏）。
pub const SCHEMA_SESSION: &str = "org.gnome.desktop.session";

/// GNOME 的通知键（`show-banners` 关掉 = 勿扰）。
pub const SCHEMA_NOTIFICATIONS: &str = "org.gnome.desktop.notifications";

/// GNOME 的鼠标/触控板键（设备级配置：速度、加速曲线、自然滚动、左手、轻触点击）。
///
/// 复用 GNOME 的键而不是自造：语义完全够用，而且用户原来的调优、其它工具
/// （gsd、调优脚本）的改动都能直接生效。合成器**不读** dconf —— Shell 读出来
/// 经控制面下发，再由 libinput 执行（§2.4 的边界）。
pub const SCHEMA_MOUSE: &str = "org.gnome.desktop.peripherals.mouse";
pub const SCHEMA_TOUCHPAD: &str = "org.gnome.desktop.peripherals.touchpad";

const GTK_APPS: &[AppliedBy] = &[AppliedBy::GtkApps];
const SHELL: &[AppliedBy] = &[AppliedBy::Shell];

const CLICK_METHODS: &[EnumChoice] = &[
    EnumChoice::new("default", "设备默认", "Default"),
    EnumChoice::new("areas", "按键区域", "Button Areas"),
    EnumChoice::new("fingers", "多指", "Finger Count"),
];

const MOUSE_ACCEL: &[EnumChoice] = &[
    EnumChoice::new("default", "设备默认", "Default"),
    EnumChoice::new("adaptive", "自适应", "Adaptive"),
    EnumChoice::new("flat", "平面", "Flat"),
];

/// 方向：给用户看的名字是"正常/左转/倒置/右转"，值就是 wl_output 的旋转角。
///
/// 注意：DRM 后端内部还要再做一次"翻转补偿"（GL 帧缓冲原点在左下，
/// 见 docs/22 §56），那是后端的事，用户和 wl_output 客户端看到的都是这里的值。
const DISPLAY_TRANSFORMS: &[EnumChoice] = &[
    EnumChoice::new("normal", "正常（横屏）", "Normal"),
    EnumChoice::new("90", "左转 90°（竖屏）", "Rotate 90°"),
    EnumChoice::new("180", "倒置 180°", "Upside down"),
    EnumChoice::new("270", "右转 90°（竖屏）", "Rotate 270°"),
];

const DISPLAY_SCALES: &[EnumChoice] = &[
    EnumChoice::new("1.0", "100%", "100%"),
    EnumChoice::new("1.25", "125%", "125%"),
    EnumChoice::new("1.5", "150%", "150%"),
    EnumChoice::new("2.0", "200%", "200%"),
];

const COLOR_SCHEMES: &[EnumChoice] = &[
    EnumChoice::new("default", "跟随系统", "Default"),
    EnumChoice::new("prefer-light", "浅色", "Light"),
    EnumChoice::new("prefer-dark", "深色", "Dark"),
];

const DOCK_AUTOHIDE: &[EnumChoice] = &[
    EnumChoice::new("never", "不隐藏", "Never"),
    EnumChoice::new("intelligent", "有窗口时隐藏", "When covered"),
    EnumChoice::new("always", "总是隐藏", "Always"),
];

const SEARCH_MODES: &[EnumChoice] = &[
    EnumChoice::new("contains", "包含关键字", "Contains"),
    EnumChoice::new("subsequence", "按顺序包含（宽松）", "Subsequence"),
];

const CLOCK_FORMATS: &[EnumChoice] = &[
    EnumChoice::new("24h", "24 小时", "24-hour"),
    EnumChoice::new("12h", "12 小时", "12-hour"),
];

/// 带生效范围的宏（`NextSession` 用于"会话启动时读"的键）。
macro_rules! key_scoped {
    ($scope:expr, $schema:expr, $id:expr, $pane:expr, $section:expr, $key:expr, $value:expr, $default:expr, $applied:expr,
     $title_zh:expr, $title_en:expr, $sub_zh:expr, $sub_en:expr, [$($kw:expr),* $(,)?]) => {
        KeyDef {
            id: $id,
            pane: $pane,
            section: $section,
            backend: Backend::Gsettings,
            schema: $schema,
            key: $key,
            fallback: None,
            value: $value,
            default: $default,
            scope: $scope,
            applied_by: $applied,
            title_zh: $title_zh,
            title_en: $title_en,
            subtitle_zh: $sub_zh,
            subtitle_en: $sub_en,
            keywords: &[$($kw),*],
        }
    };
}

/// 立即生效的键（schema 可换）。
macro_rules! key_in {
    ($schema:expr, $($rest:tt)*) => {
        key_scoped!(ApplyScope::Immediate, $schema, $($rest)*)
    };
}

/// 下次会话才生效的键（会话启动器读的）。
macro_rules! key_next {
    ($schema:expr, $($rest:tt)*) => {
        key_scoped!(ApplyScope::NextSession, $schema, $($rest)*)
    };
}

/// 简写：绝大多数键都是"层 1 + 立即生效"。
macro_rules! key {
    ($($rest:tt)*) => {
        key_in!(SCHEMA_INTERFACE, $($rest)*)
    };
}

/// 手写的键（快捷键那一批由 `keymap::ACTIONS` 生成，见 [`keyboard_keys`]）。
static STATIC_KEYS: &[KeyDef] = &[
    // ---- 桌面与面板 › Dock ------------------------------------------------
    key_in!(
        SCHEMA_DOCK,
        "desktop.dock-enabled", "desktop", "dock", "enabled",
        ValueType::Bool, DefaultValue::Bool(true), &[AppliedBy::Shell],
        "显示 Dock", "Show Dock",
        "关掉之后 Dock 不再出现，窗口可以用满整屏。",
        "Turns the dock off; windows get the full screen back.",
        ["dock", "bar", "taskbar", "任务栏", "码头", "显示", "隐藏"]
    ),
    key_in!(
        SCHEMA_DOCK,
        "desktop.dock-autohide", "desktop", "dock", "autohide",
        ValueType::Enum(DOCK_AUTOHIDE), DefaultValue::Str("intelligent"),
        &[AppliedBy::Shell, AppliedBy::Comp],
        "自动隐藏", "Auto-hide",
        "不隐藏（常驻）/ 有窗口时隐藏 / 总是隐藏。改完立刻生效，不用重启 Shell。",
        "Never, when covered by windows, or always. Applies immediately.",
        ["dock", "autohide", "hide", "隐藏", "自动隐藏", "任务栏"]
    ),
    key_in!(
        SCHEMA_DOCK,
        "desktop.dock-pinned", "desktop", "dock", "pinned",
        ValueType::StrList, DefaultValue::StrList(&[]), &[AppliedBy::Shell],
        "固定应用", "Pinned Apps",
        "按顺序存放 .desktop 文件名；在 Dock 上拖拽重排、右键固定/移除改的也是这里。",
        "Ordered .desktop ids. Drag-to-reorder and the dock's context menu edit the same key.",
        ["dock", "pinned", "favorite", "固定", "收藏", "应用"]
    ),
    // ---- 输入法（框架） --------------------------------------------------
    key_next!(
        SCHEMA_IME,
        "ime.enabled", "ime", "native", "enabled-engines",
        ValueType::StrList, DefaultValue::StrList(&["mojia"]),
        &[AppliedBy::Session],
        "启用输入法", "Input Method",
        "会话启动时按这份清单拉起前端；关掉后重启会话生效。候选数/模糊音等属于每个引擎自己的首选项。",
        "The session launches these engines at login. Per-engine options stay with the engine.",
        ["input method", "ime", "engine", "ibus", "pinyin", "输入法", "输入源", "引擎", "拼音"]
    ),
    // ---- 电源 ------------------------------------------------------------
    key_in!(
        SCHEMA_SESSION,
        "power.idle-delay", "power", "power", "idle-delay",
        ValueType::Int { min: 0, max: 3600, step: 60 }, DefaultValue::Int(0),
        &[AppliedBy::Shell, AppliedBy::Comp],
        "自动锁屏", "Automatic Lock",
        "空闲这么久之后锁屏（回来要密码）。0 = 从不。dconf 里是 uint32 秒。",
        "Lock the screen after this much idle time (needs the password to return). 0 = never.",
        ["lock", "idle", "timeout", "screen saver", "锁屏", "空闲", "自动锁", "息屏"]
    ),
    // ---- 通知 ------------------------------------------------------------
    key_in!(
        SCHEMA_NOTIFICATIONS,
        "notifications.banners", "notifications", "notifications", "show-banners",
        ValueType::Bool, DefaultValue::Bool(true), &[AppliedBy::Shell],
        "通知横幅", "Notification Banners",
        "关掉就相当于勿扰：不弹气泡，通知仍然记进历史（顶栏铃铛里能看到）。",
        "Off is do-not-disturb: no popups, but notifications are still collected in the history.",
        ["notification", "banner", "dnd", "do not disturb", "通知", "横幅", "勿扰", "打扰"]
    ),
    key_in!(
        SCHEMA_SHELL,
        "notifications.retention", "notifications", "notifications", "notifications-retention",
        ValueType::Int { min: 1, max: 1000, step: 10 }, DefaultValue::Int(100),
        &[AppliedBy::Shell],
        "历史保留条数", "History Size",
        "通知中心最多记多少条，超过就丢最旧的。",
        "How many notifications the history keeps; oldest are dropped first.",
        ["notification", "history", "retention", "通知", "历史", "保留", "条数"]
    ),
    // ---- 搜索 › 范围 ------------------------------------------------------
    key_in!(
        SCHEMA_SHELL,
        "search.apps", "search", "scope", "search-apps",
        ValueType::Bool, DefaultValue::Bool(true), &[AppliedBy::Shell],
        "搜索应用", "Search Apps",
        "在概览里按名称和 desktop id 找应用。关掉之后概览只搜设置。",
        "Match installed applications by name and desktop id.",
        ["search", "overview", "apps", "搜索", "概览", "应用", "查找"]
    ),
    key_in!(
        SCHEMA_SHELL,
        "search.settings", "search", "scope", "search-settings",
        ValueType::Bool, DefaultValue::Bool(true), &[AppliedBy::Shell],
        "搜索设置项", "Search Settings",
        "把设置目录里的每一行也当成结果，回车/点击直接打开对应面板并高亮该项。",
        "Include settings entries as results; opening one jumps to the pane and highlights it.",
        ["search", "settings", "pane", "搜索", "设置", "面板", "跳转"]
    ),
    key_in!(
        SCHEMA_SHELL,
        "search.mode", "search", "scope", "search-mode",
        ValueType::Enum(SEARCH_MODES), DefaultValue::Str("contains"),
        &[AppliedBy::Shell],
        "匹配方式", "Matching",
        "包含关键字（默认）／按顺序包含：后者能容忍少打几个字母，但更容易误命中。",
        "Substring (default) or subsequence matching, which tolerates missing letters.",
        ["search", "match", "fuzzy", "搜索", "匹配", "模糊"]
    ),
    key_in!(
        SCHEMA_SHELL,
        "search.limit", "search", "scope", "search-limit",
        ValueType::Int { min: 3, max: 30, step: 1 }, DefaultValue::Int(12),
        &[AppliedBy::Shell],
        "设置结果上限", "Result Limit",
        "一次最多列几条设置结果；超出部分请直接在设置中心里搜。",
        "How many settings results the overview lists at most.",
        ["search", "limit", "results", "搜索", "上限", "条数"]
    ),
    // ---- 显示器 › 排列与缩放 ----------------------------------------------
    key_in!(
        SCHEMA_WM,
        "display.resolution", "display", "layout", "display-resolution",
        ValueType::Str, DefaultValue::Str("auto"), &[AppliedBy::Comp, AppliedBy::Shell],
        "分辨率", "Resolution",
        "「自动」= 用显示器的首选模式（不改）。改这里会真的重新 modeset（DRM 后端）；         嵌套后端改不了分辨率，会拒绝并说明原因。",
        "Auto means the monitor's preferred mode. Changing it triggers a real modeset on DRM; \
         the nested backend refuses and says why.",
        ["resolution", "mode", "1920x1080", "refresh", "分辨率", "刷新率", "模式"]
    ),
    key_in!(
        SCHEMA_WM,
        "display.transform", "display", "layout", "display-transform",
        ValueType::Enum(DISPLAY_TRANSFORMS), DefaultValue::Str("normal"),
        &[AppliedBy::Comp, AppliedBy::Shell],
        "方向", "Orientation",
        "整屏旋转。竖屏显示器选「左转 90°」；触摸板/鼠标坐标会跟着转。",
        "Rotate the whole output. Pick 90° for a portrait monitor; input follows the rotation.",
        ["rotate", "portrait", "landscape", "orientation", "旋转", "竖屏", "横屏", "方向"]
    ),
    key_in!(
        SCHEMA_WM,
        "display.scale", "display", "layout", "display-scale",
        ValueType::Enum(DISPLAY_SCALES), DefaultValue::Str("1.0"),
        &[AppliedBy::Comp, AppliedBy::Shell],
        "缩放", "Scale",
        "界面整体放大。150% 适合 4K；分数缩放会让不支持它的老应用变模糊。",
        "Scale the whole UI. 150% suits 4K; apps without fractional scaling get blurry.",
        ["scale", "hidpi", "fractional", "zoom", "缩放", "放大", "高分屏"]
    ),
    // ---- 色彩 › 夜灯 ------------------------------------------------------
    key_in!(
        SCHEMA_WM,
        "color.night-light-enabled", "color", "night-light", "night-light-enabled",
        ValueType::Bool, DefaultValue::Bool(false), &[AppliedBy::Comp, AppliedBy::Shell],
        "夜灯", "Night Light",
        "把屏幕调暖（降低冷色）。DRM 后端改 CRTC 的 gamma 查找表（不改黑位）；         winit 后端退回叠加一层暖色。",
        "Warm the screen. The DRM backend rewrites the CRTC gamma ramp (black stays black); \
         the winit backend falls back to a warm overlay.",
        ["night light", "nightlight", "warm", "temperature", "夜灯", "护眼", "色温", "暖色"]
    ),
    key_in!(
        SCHEMA_WM,
        "color.night-light-temperature", "color", "night-light", "night-light-temperature",
        ValueType::Int { min: 1000, max: 6500, step: 100 }, DefaultValue::Int(2700),
        &[AppliedBy::Comp, AppliedBy::Shell],
        "色温", "Temperature",
        "越低越暖（K）。2700K 是烛光偏暖，4000K 微暖，6500K ≈ 不开。夜灯关掉时这一项不生效。",
        "Lower is warmer. 2700K is candle-warm, 4000K slightly warm, 6500K ≈ off.",
        ["temperature", "kelvin", "warm", "色温", "夜灯", "开尔文"]
    ),
    // ---- 鼠标与触控板 › 指针 ----------------------------------------------
    key_in!(
        SCHEMA_MOUSE,
        "mouse.speed", "mouse", "mouse", "speed",
        ValueType::Double { min: -1.0, max: 1.0, step: 0.05 }, DefaultValue::Double(0.0),
        &[AppliedBy::Comp, AppliedBy::Shell],
        "指针速度", "Pointer Speed",
        "合成器通过 libinput 的 `config_accel_set_speed` 应用：-1 最慢，0 默认，+1 最快。",
        "Applied through libinput's config_accel_set_speed: -1 slowest, 0 default, +1 fastest.",
        ["speed", "pointer", "mouse", "速度", "鼠标", "指针"]
    ),
    key_in!(
        SCHEMA_MOUSE,
        "mouse.accel-profile", "mouse", "mouse", "accel-profile",
        ValueType::Enum(MOUSE_ACCEL), DefaultValue::Str("default"),
        &[AppliedBy::Comp, AppliedBy::Shell],
        "加速曲线", "Acceleration Profile",
        "自适应按移动速度加速（默认手感）；平面是恒定倍数；默认交回设备自己的选择。",
        "Adaptive accelerates with speed; flat is a constant factor; default keeps the device default.",
        ["accel", "acceleration", "profile", "加速", "曲线", "鼠标"]
    ),
    key_in!(
        SCHEMA_MOUSE,
        "mouse.natural-scroll", "mouse", "mouse", "natural-scroll",
        ValueType::Bool, DefaultValue::Bool(false), &[AppliedBy::Comp, AppliedBy::Shell],
        "自然滚动", "Natural Scrolling",
        "向自己方向推滚轮 = 内容向下（触屏习惯）。",
        "Push the wheel toward you to scroll content down (touch-style).",
        ["scroll", "natural", "滚动", "自然", "反向"]
    ),
    key_in!(
        SCHEMA_MOUSE,
        "mouse.left-handed", "mouse", "mouse", "left-handed",
        ValueType::Bool, DefaultValue::Bool(false), &[AppliedBy::Comp, AppliedBy::Shell],
        "左手模式", "Left-Handed",
        "交换主次键（libinput 的 left-handed 配置）。",
        "Swap primary and secondary buttons (libinput left-handed).",
        ["left", "handed", "button", "左手", "主次键", "左右"]
    ),
    key_in!(
        SCHEMA_MOUSE,
        "mouse.middle-click-emulation", "mouse", "mouse", "middle-click-emulation",
        ValueType::Bool, DefaultValue::Bool(false), &[AppliedBy::Comp, AppliedBy::Shell],
        "中键模拟", "Middle Click Emulation",
        "同时按左右键 = 中键（没有中键的鼠标用）。libinput 的 middle-button-emulation。",
        "Press both buttons for a middle click (for mice without one).",
        ["middle", "emulation", "中键", "模拟", "鼠标"]
    ),
    // ---- 鼠标与触控板 › 触控板 --------------------------------------------
    key_in!(
        SCHEMA_TOUCHPAD,
        "mouse.tap-to-click", "mouse", "touchpad", "tap-to-click",
        ValueType::Bool, DefaultValue::Bool(true), &[AppliedBy::Comp, AppliedBy::Shell],
        "轻触点击", "Tap to Click",
        "手指轻点即点击，不用按下去。",
        "Tap the pad to click instead of pressing.",
        ["tap", "click", "touchpad", "轻触", "触摸板", "点击"]
    ),
    key_in!(
        SCHEMA_TOUCHPAD,
        "mouse.touchpad-speed", "mouse", "touchpad", "speed",
        ValueType::Double { min: -1.0, max: 1.0, step: 0.05 }, DefaultValue::Double(0.0),
        &[AppliedBy::Comp, AppliedBy::Shell],
        "触摸板速度", "Touchpad Speed",
        "和鼠标分开设置（libinput 是按设备应用的）。",
        "Configured separately from the mouse (libinput applies it per device).",
        ["touchpad", "speed", "触摸板", "速度"]
    ),
    key_in!(
        SCHEMA_TOUCHPAD,
        "mouse.touchpad-natural-scroll", "mouse", "touchpad", "natural-scroll",
        ValueType::Bool, DefaultValue::Bool(true), &[AppliedBy::Comp, AppliedBy::Shell],
        "触摸板自然滚动", "Touchpad Natural Scrolling",
        "两指下滑 = 内容向上（触屏习惯）。",
        "Two-finger swipe down scrolls content up (touch-style).",
        ["touchpad", "scroll", "natural", "触摸板", "自然滚动"]
    ),
    key_in!(
        SCHEMA_TOUCHPAD,
        "mouse.touchpad-middle-click-emulation", "mouse", "touchpad", "middle-click-emulation",
        ValueType::Bool, DefaultValue::Bool(false), &[AppliedBy::Comp, AppliedBy::Shell],
        "中键模拟", "Middle Click Emulation",
        "三指轻点 = 中键。",
        "Three-finger tap sends a middle click.",
        ["touchpad", "middle", "触摸板", "中键"]
    ),
    key_in!(
        SCHEMA_TOUCHPAD,
        "mouse.touchpad-click-method", "mouse", "touchpad", "click-method",
        ValueType::Enum(CLICK_METHODS), DefaultValue::Str("default"),
        &[AppliedBy::Comp, AppliedBy::Shell],
        "点击方式", "Click Method",
        "「按键区域」按物理按键区分左右键；「多指」按手指数量（两指=右键）。",
        "Button areas use physical zones; fingers uses the finger count (two = right).",
        ["touchpad", "click", "method", "触摸板", "点击", "按键区域", "多指"]
    ),
    key_in!(
        SCHEMA_TOUCHPAD,
        "mouse.touchpad-disable-while-typing", "mouse", "touchpad", "disable-while-typing",
        ValueType::Bool, DefaultValue::Bool(true), &[AppliedBy::Comp, AppliedBy::Shell],
        "打字时禁用触摸板", "Disable While Typing",
        "敲键盘时忽略触摸板，免得手掌蹭到光标乱跳。",
        "Ignore the touchpad while typing to avoid palm-triggered jumps.",
        ["touchpad", "typing", "palm", "触摸板", "打字", "误触"]
    ),
    // ---- 多任务 › 工作区 --------------------------------------------------
    key_in!(
        SCHEMA_MUTTER,
        "multitasking.dynamic-workspaces", "multitasking", "workspaces", "dynamic-workspaces",
        ValueType::Bool, DefaultValue::Bool(true), &[AppliedBy::Comp, AppliedBy::Shell],
        "动态工作区", "Dynamic Workspaces",
        "开着时末尾永远留一个空工作区、空工作区自动回收；关掉就按下面的数量固定。",
        "Keep one empty workspace at the end and recycle empty ones; off means a fixed count.",
        ["workspace", "dynamic", "工作区", "动态", "多任务"]
    ),
    key_in!(
        SCHEMA_WM_PREFERENCES,
        "multitasking.workspace-count", "multitasking", "workspaces", "num-workspaces",
        ValueType::Int { min: 2, max: 12, step: 1 }, DefaultValue::Int(4),
        &[AppliedBy::Comp, AppliedBy::Shell],
        "工作区数量", "Workspace Count",
        "固定模式下用几个工作区（2–12）。动态模式下这一项不生效。",
        "How many workspaces the fixed mode uses (2–12); ignored while dynamic.",
        ["workspace", "count", "工作区", "数量", "几个"]
    ),
    // ---- 区域与语言 ------------------------------------------------------
    key_scoped!(
        ApplyScope::NextSession, SCHEMA_MOJIA_SESSION,
        "region.language", "region", "locale", "language",
        ValueType::Str, DefaultValue::Str("auto"), &[AppliedBy::Session],
        "语言", "Language",
        "会话启动器把选中值写进 LANG。系统级 locale 仍然由 localectl 管。",
        "The session launcher exports it as LANG; system locale stays with localectl.",
        ["language", "locale", "lang", "语言", "区域", "编码"]
    ),
    key_scoped!(
        ApplyScope::NextSession, SCHEMA_MOJIA_SESSION,
        "region.timezone", "region", "locale", "timezone",
        ValueType::Str, DefaultValue::Str("auto"), &[AppliedBy::Session],
        "时区", "Time Zone",
        "会话里设 TZ（只影响本会话，系统时钟仍由 timedatectl 管）。",
        "Exported as TZ for this session only; system clock stays with timedatectl.",
        ["timezone", "tz", "time zone", "时区", "时间", "区域"]
    ),
    // ---- 无障碍 › 视觉 ----------------------------------------------------
    key_next!(
        SCHEMA_INTERFACE,
        "a11y.cursor-size", "a11y", "seeing", "cursor-size",
        ValueType::Int { min: 16, max: 96, step: 8 }, DefaultValue::Int(24),
        &[AppliedBy::Session, AppliedBy::GtkApps],
        "光标大小", "Cursor Size",
        "会话启动器导出 XCURSOR_SIZE，合成器自绘的光标和所有 GTK 应用都用它。",
        "The session exports XCURSOR_SIZE for the compositor and GTK apps.",
        ["cursor", "pointer", "size", "光标", "大小", "鼠标", "无障碍"]
    ),
    key!(
        "a11y.cursor-blink", "a11y", "seeing", "cursor-blink",
        ValueType::Bool, DefaultValue::Bool(true), &[AppliedBy::GtkApps],
        "光标闪烁", "Blinking Cursor",
        "输入框里的光标是否闪。所有 GTK 应用立即生效。",
        "Whether the text cursor blinks in GTK apps.",
        ["cursor", "blink", "光标", "闪烁", "输入框", "无障碍"]
    ),
    key!(
        "a11y.cursor-blink-time", "a11y", "seeing", "cursor-blink-time",
        ValueType::Int { min: 100, max: 2500, step: 100 }, DefaultValue::Int(1200),
        &[AppliedBy::GtkApps],
        "闪烁间隔", "Blink Interval",
        "光标一次亮/灭的周期（毫秒）。光标闪烁关掉时这一项不生效。",
        "Blink period in milliseconds; ignored while blinking is off.",
        ["cursor", "blink", "interval", "光标", "闪烁", "间隔", "毫秒"]
    ),
    // ---- 外观 › 主题 ------------------------------------------------------
    key!(
        "appearance.color-scheme", "appearance", "theme", "color-scheme",
        ValueType::Enum(COLOR_SCHEMES), DefaultValue::Str("default"), GTK_APPS,
        "配色方案", "Color Scheme",
        "浅色 / 深色。写进 dconf 后由 portal Settings 广播，所有 GTK 应用立即跟随（包括本窗口）。",
        "Light or dark. Broadcast through portal Settings, so every GTK app follows immediately.",
        ["dark", "light", "night", "夜间", "深色", "浅色", "护眼", "配色", "颜色"]
    ),
    key!(
        "appearance.gtk-theme", "appearance", "theme", "gtk-theme",
        ValueType::Str, DefaultValue::Str("Adwaita"), GTK_APPS,
        "GTK 主题", "GTK Theme",
        "只对装了 GTK4 样式的主题有效；列表来自 /usr/share/themes 与 ~/.themes。",
        "Only themes that ship GTK4 styles apply; the list is scanned from disk.",
        ["gtk", "theme", "样式", "主题", "adwaita"]
    ),
    key!(
        "appearance.icon-theme", "appearance", "theme", "icon-theme",
        ValueType::Str, DefaultValue::Str("Adwaita"), GTK_APPS,
        "图标主题", "Icon Theme",
        "文件管理器、Dock、应用网格的图标都跟它走；列表来自 /usr/share/icons 与 ~/.icons。",
        "Icons in the file manager, dock and app grid follow this.",
        ["icon", "theme", "图标", "主题"]
    ),
    // ---- 外观 › 字体 ------------------------------------------------------
    key!(
        "appearance.font-name", "appearance", "fonts", "font-name",
        ValueType::Font, DefaultValue::Str("Sans 11"), GTK_APPS,
        "界面字体", "Interface Font",
        "Pango 字体描述（族名 + 字号），例如 Noto Sans 11。",
        "A Pango font description such as Noto Sans 11.",
        ["font", "typeface", "字号", "字体", "中文字体", "pango"]
    ),
    key!(
        "appearance.monospace-font-name", "appearance", "fonts", "monospace-font-name",
        ValueType::Font, DefaultValue::Str("Monospace 11"), GTK_APPS,
        "等宽字体", "Monospace Font",
        "终端、代码编辑器用的字体；终端里选「跟随系统」时用的就是它。",
        "Used by terminals and code editors, and by mojia-terminal's follow-system mode.",
        ["monospace", "font", "terminal", "等宽", "字体", "终端", "代码"]
    ),
    key!(
        "appearance.text-scaling-factor", "appearance", "fonts", "text-scaling-factor",
        ValueType::Double { min: 0.5, max: 3.0, step: 0.25 },
        DefaultValue::Double(1.0), GTK_APPS,
        "字号缩放", "Text Scaling",
        "整体放大文字（不动分辨率）。1.25 相当于大一号；高分屏或视力不好时用。",
        "Scales text without touching resolution. 1.25 is a comfortable bump.",
        ["scale", "scaling", "dpi", "high dpi", "放大", "缩放", "字号", "高分辨率", "视力"]
    ),
    // ---- 日期与时间 ------------------------------------------------------
    key!(
        "datetime.clock-format", "datetime", "clock", "clock-format",
        ValueType::Enum(CLOCK_FORMATS), DefaultValue::Str("24h"), SHELL,
        "时间格式", "Time Format",
        "12 小时制会带上「上午/下午」。",
        "The 12-hour clock includes AM/PM.",
        ["clock", "time", "12h", "24h", "时钟", "时间", "二十四小时", "十二小时"]
    ),
    key!(
        "datetime.clock-show-seconds", "datetime", "clock", "clock-show-seconds",
        ValueType::Bool, DefaultValue::Bool(false), SHELL,
        "显示秒", "Show Seconds",
        "只在需要掐时间时打开——每秒重绘一次，没必要常开。",
        "Only useful when timing something; it repaints every second.",
        ["clock", "seconds", "秒", "时钟"]
    ),
    key!(
        "datetime.clock-show-date", "datetime", "clock", "clock-show-date",
        ValueType::Bool, DefaultValue::Bool(true), SHELL,
        "显示日期", "Show Date",
        "顶栏钟表旁边的月日。",
        "Show the month and day next to the clock.",
        ["clock", "date", "日期", "月日", "时钟"]
    ),
    key!(
        "datetime.clock-show-weekday", "datetime", "clock", "clock-show-weekday",
        ValueType::Bool, DefaultValue::Bool(true), SHELL,
        "显示星期", "Show Weekday",
        "例如「周三」。",
        "For example “Wed”.",
        ["clock", "weekday", "星期", "周几", "时钟"]
    ),
];

/// 全部键 = 手写的那批 + 快捷键（由动作清单生成，保证"一个动作一个可改的键"）。
pub fn keys() -> &'static [KeyDef] {
    static CATALOG: OnceLock<Vec<KeyDef>> = OnceLock::new();
    CATALOG.get_or_init(build).as_slice()
}

fn build() -> Vec<KeyDef> {
    let mut keys = STATIC_KEYS.to_vec();
    keys.extend(keyboard_keys());
    keys
}

/// 快捷键：一个动作一个键（dconf 里是 `as`，只取第一条）。
fn keyboard_keys() -> Vec<KeyDef> {
    ACTIONS
        .iter()
        .map(|action| KeyDef {
            id: action.key_id(),
            pane: "keyboard",
            section: action.section(),
            backend: Backend::Gsettings,
            schema: SCHEMA_KEYBINDINGS,
            key: action.id(),
            fallback: None,
            value: ValueType::StrList,
            default: DefaultValue::StrList(action.default_accels()),
            scope: ApplyScope::Immediate,
            applied_by: &[AppliedBy::Comp],
            title_zh: action.title_zh(),
            title_en: action.title_en(),
            subtitle_zh: action.subtitle_zh(),
            subtitle_en: action.subtitle_en(),
            keywords: &["shortcut", "keybinding", "快捷键", "按键", "组合键"],
        })
        .collect()
}

/// 动作 → 目录里的键（设置界面按动作顺序排，不用从大目录里筛）。
pub fn keyboard_key(action: KeyAction) -> &'static KeyDef {
    find(action.key_id()).expect("键盘键必须在目录里")
}

pub fn find(id: &str) -> Option<&'static KeyDef> {
    keys().iter().find(|key| key.id == id)
}

pub fn by_pane(pane: &str) -> Vec<&'static KeyDef> {
    keys().iter().filter(|key| key.pane == pane).collect()
}

/// 某个 pane 里某个 section 的键，保持目录顺序（= 显示顺序）。
pub fn by_section(pane: &str, section: &str) -> Vec<&'static KeyDef> {
    keys()
        .iter()
        .filter(|key| key.pane == pane && key.section == section)
        .collect()
}

/// 这个 pane 有没有可配置项（没有的 pane 单独进搜索索引）。
pub fn pane_has_keys(pane: &str) -> bool {
    keys().iter().any(|key| key.pane == pane)
}

/// 目录里出现的 schema（给"能力探测"和"关于"用）。
pub fn schemas() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for key in keys() {
        if !out.contains(&key.schema) {
            out.push(key.schema);
        }
    }
    out
}

/// 这个键是否落到 dconf（层 1）。
pub fn is_gsettings(key: &KeyDef) -> bool {
    key.backend == Backend::Gsettings
}

/// 目录里所有键的默认值都能过自己的校验——写测试时经常忘了这条。
pub fn validate_defaults() -> Vec<String> {
    let mut errors = Vec::new();
    for key in keys() {
        if let Err(err) = key.value.validate(&key.default_value()) {
            errors.push(format!("{}: {err}", key.id));
        }
    }
    errors
}

/// 给出一个"还能写回去"的值：读到的值和类型不符时退回默认。
pub fn coerce(key: &KeyDef, value: Option<Value>) -> Value {
    match value {
        Some(v) if key.value.validate(&v).is_ok() => v,
        _ => key.default_value(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid() {
        let errors = validate_defaults();
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn keys_are_unique() {
        let mut seen = Vec::new();
        for key in keys() {
            assert!(!seen.contains(&key.id), "键 ID 重复：{}", key.id);
            seen.push(key.id);
        }
    }

    #[test]
    fn coerce_falls_back_on_bad_value() {
        let key = find("appearance.color-scheme").unwrap();
        assert_eq!(
            coerce(key, Some(Value::Str("prefer-dark".into()))),
            Value::Str("prefer-dark".into())
        );
        assert_eq!(coerce(key, Some(Value::Str("nonsense".into()))), Value::Str("default".into()));
        assert_eq!(coerce(key, None), Value::Str("default".into()));
        assert_eq!(coerce(key, Some(Value::Bool(true))), Value::Str("default".into()));
    }

    #[test]
    fn by_section_keeps_catalog_order() {
        let ids: Vec<&str> = by_section("appearance", "theme").iter().map(|k| k.id).collect();
        assert_eq!(
            ids,
            vec!["appearance.color-scheme", "appearance.gtk-theme", "appearance.icon-theme"]
        );
    }

    #[test]
    fn schemas_are_deduplicated() {
        let mut found = schemas();
        found.sort_unstable();
        let mut expected = vec![
            SCHEMA_DOCK,
            SCHEMA_IME,
            SCHEMA_INTERFACE,
            SCHEMA_KEYBINDINGS,
            SCHEMA_MOJIA_SESSION,
            SCHEMA_MOUSE,
            SCHEMA_MUTTER,
            SCHEMA_NOTIFICATIONS,
            SCHEMA_SESSION,
            SCHEMA_SHELL,
            SCHEMA_TOUCHPAD,
            SCHEMA_WM,
            SCHEMA_WM_PREFERENCES,
        ];
        expected.sort_unstable();
        assert_eq!(found, expected);
    }

    #[test]
    fn every_keyboard_action_has_a_key() {
        for action in ACTIONS {
            let key = keyboard_key(*action);
            assert_eq!(key.key, action.id());
            assert_eq!(key.default.to_value(), Value::StrList(
                action.default_accels().iter().map(|accel| accel.to_string()).collect()
            ));
        }
    }

    #[test]
    fn colorscheme_enum_matches_combo_order_in_ui() {
        // UI 的下标 ↔ 取值映射靠这个顺序，别随手改
        let key = find("appearance.color-scheme").unwrap();
        assert_eq!(
            key.value.enum_values().unwrap(),
            vec!["default", "prefer-light", "prefer-dark"]
        );
    }
}
