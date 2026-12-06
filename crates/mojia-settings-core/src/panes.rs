//! 信息架构：pane（一页设置）、section（页内分组）、分组顺序。
//!
//! 目录结构按"整台机器的设置"来排（参考 GNOME 46 / Ubuntu 24.04 的控制中心），
//! 分五组：连接 → 设备 → 应用 → 输入 → 系统。
//!
//! **未实装的面板也在这里登记**（`PaneStatus::Planned`）：设置中心会把它们列出来
//! 但置灰，标题右边显示里程碑（S2/S3…）。理由：
//! * 用户能看见"这台机器将来能配什么"，而不是一个只有四行的设置；
//! * 我们自己不会忘了某块还没做（目录测试会检查 Ready 的 pane 必须有 section/键）；
//! * 置灰的行点不动，所以不违反"不许有摆设开关"（§2.3）。

/// 侧栏分组（顺序即显示顺序）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneGroup {
    /// 连接：网络、蓝牙、共享
    Connectivity,
    /// 设备与显示：显示器、声音、电源、多任务、外观、桌面
    Devices,
    /// 应用：应用、通知、搜索、在线账号
    Apps,
    /// 输入与硬件：鼠标、键盘、输入法、色彩、打印机
    Input,
    /// 系统：无障碍、隐私、区域、用户、日期时间、关于
    System,
}

impl PaneGroup {
    pub const ALL: [Self; 5] =
        [Self::Connectivity, Self::Devices, Self::Apps, Self::Input, Self::System];

    pub fn title_zh(self) -> &'static str {
        match self {
            Self::Connectivity => "连接",
            Self::Devices => "设备与显示",
            Self::Apps => "应用",
            Self::Input => "输入与硬件",
            Self::System => "系统",
        }
    }

    pub fn title_en(self) -> &'static str {
        match self {
            Self::Connectivity => "Connectivity",
            Self::Devices => "Devices",
            Self::Apps => "Apps",
            Self::Input => "Input",
            Self::System => "System",
        }
    }
}

/// 一页设置的完成度。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneStatus {
    /// 有真实实现，点得进去
    Ready,
    /// 已规划但没实装：侧栏置灰并显示里程碑
    Planned(&'static str),
}

impl PaneStatus {
    pub fn is_ready(self) -> bool {
        matches!(self, Self::Ready)
    }

    /// 置灰行右侧的小字（Ready 返回空串）。
    pub fn badge(self) -> &'static str {
        match self {
            Self::Ready => "",
            Self::Planned(milestone) => milestone,
        }
    }
}

/// 页内分组（标题 + 一句说明）。
#[derive(Debug, Clone, Copy)]
pub struct SectionDef {
    pub id: &'static str,
    pub title_zh: &'static str,
    pub title_en: &'static str,
    pub description_zh: &'static str,
    pub description_en: &'static str,
    /// 只有信息、没有可写的键（目录测试据此放宽"每个 section 必须有键"）
    pub info_only: bool,
}

impl SectionDef {
    const fn new(
        id: &'static str,
        title_zh: &'static str,
        title_en: &'static str,
        description_zh: &'static str,
        description_en: &'static str,
    ) -> Self {
        Self { id, title_zh, title_en, description_zh, description_en, info_only: false }
    }

    /// 纯信息段（例如「其他已安装的输入法」「关于」）。
    const fn info(
        id: &'static str,
        title_zh: &'static str,
        title_en: &'static str,
        description_zh: &'static str,
        description_en: &'static str,
    ) -> Self {
        Self { id, title_zh, title_en, description_zh, description_en, info_only: true }
    }
}

/// 一页设置。
#[derive(Debug, Clone, Copy)]
pub struct PaneDef {
    /// 稳定 ID（深链接用），例如 `appearance`
    pub id: &'static str,
    pub group: PaneGroup,
    /// 图标名（主题里没有就只显示文字）
    pub icon: &'static str,
    pub title_zh: &'static str,
    pub title_en: &'static str,
    pub description_zh: &'static str,
    pub description_en: &'static str,
    pub keywords: &'static [&'static str],
    pub status: PaneStatus,
    /// Ready 的 pane 才允许有 section；Planned 的是空数组
    pub sections: &'static [SectionDef],
}

macro_rules! ready {
    ($id:expr, $group:expr, $icon:expr, $zh:expr, $en:expr, $dzh:expr, $den:expr,
     [$($kw:expr),* $(,)?], $sections:expr) => {
        PaneDef {
            id: $id, group: $group, icon: $icon,
            title_zh: $zh, title_en: $en,
            description_zh: $dzh, description_en: $den,
            keywords: &[$($kw),*],
            status: PaneStatus::Ready,
            sections: $sections,
        }
    };
}

macro_rules! planned {
    ($milestone:expr, $id:expr, $group:expr, $icon:expr, $zh:expr, $en:expr, $dzh:expr, $den:expr,
     [$($kw:expr),* $(,)?]) => {
        PaneDef {
            id: $id, group: $group, icon: $icon,
            title_zh: $zh, title_en: $en,
            description_zh: $dzh, description_en: $den,
            keywords: &[$($kw),*],
            status: PaneStatus::Planned($milestone),
            sections: &[],
        }
    };
}

// ---- 已实装的 pane 的 section -------------------------------------------

const APPEARANCE_SECTIONS: &[SectionDef] = &[
    SectionDef::new(
        "theme",
        "主题",
        "Theme",
        "配色方案、GTK 主题、图标主题——改完立即作用到所有 GTK 应用。",
        "Color scheme, GTK theme and icon theme. Changes apply to every GTK app immediately.",
    ),
    SectionDef::new(
        "fonts",
        "字体",
        "Fonts",
        "界面字体、等宽字体、字号缩放。",
        "Interface font, monospace font and text scaling.",
    ),
];

const DESKTOP_SECTIONS: &[SectionDef] = &[SectionDef::new(
    "dock",
    "Dock",
    "Dock",
    "底部 Dock 的行为。值存在 org.mojia.dock 里，Shell 订阅了它们，\
     所以改完立刻生效（不需要重启会话）。",
    "Bottom dock behavior. Stored in org.mojia.dock; the shell watches it, \
     so changes apply immediately.",
)];

const BLUETOOTH_SECTIONS: &[SectionDef] = &[
    SectionDef::info(
        "adapter",
        "适配器",
        "Adapter",
        "蓝牙开关与可发现性。扫描在后台线程跑，界面不会卡。",
        "Radio and discoverability. Scanning runs in a background thread.",
    ),
    SectionDef::info(
        "devices",
        "设备",
        "Devices",
        "已配对/扫描到的设备。配对由 bluetoothctl 处理（含 agent）。",
        "Paired and discovered devices. Pairing is handled by bluetoothctl.",
    ),
];

const NETWORK_SECTIONS: &[SectionDef] = &[
    SectionDef::info(
        "summary",
        "状态",
        "Status",
        "NetworkManager 的连接状态与 Wi-Fi 开关。",
        "Connection state and the Wi-Fi radio.",
    ),
    SectionDef::info(
        "wifi",
        "Wi-Fi",
        "Wi-Fi",
        "周围的无线网络。连接需要密码时会弹出输入框。",
        "Nearby wireless networks; connecting may prompt for a password.",
    ),
    SectionDef::info(
        "devices",
        "设备与连接",
        "Devices",
        "网卡与它们的连接、IPv4 地址。",
        "Network interfaces, their connections and IPv4 addresses.",
    ),
];

const SOUND_SECTIONS: &[SectionDef] = &[
    SectionDef::info(
        "output",
        "输出",
        "Output",
        "扬声器/耳机/HDMI。默认设备决定新播放的声音去哪。",
        "Speakers, headphones, HDMI. The default device receives new audio.",
    ),
    SectionDef::info(
        "input",
        "输入",
        "Input",
        "麦克风。监视器（回环）源默认不显示。",
        "Microphones. Monitor (loopback) sources are hidden.",
    ),
];

const APPS_SECTIONS: &[SectionDef] = &[
    SectionDef::info(
        "defaults",
        "默认应用",
        "Default Apps",
        "写进 xdg 的 mimeapps.list；只影响新启动的应用。",
        "Written to xdg's mimeapps.list; only new launches are affected.",
    ),
    SectionDef::info(
        "autostart",
        "开机自启动",
        "Autostart",
        "登录时自动运行的应用（~/.config/autostart 与 /etc/xdg/autostart）。\
         关掉会在用户目录写一个 Hidden=true 的覆盖。",
        "Apps started at login. Disabling writes a Hidden=true override into the user directory.",
    ),
];

const IME_SECTIONS: &[SectionDef] = &[
    SectionDef::new(
        "native",
        "原生引擎",
        "Native Engines",
        "能直接在 Mojia 里跑的输入法（text-input-v3 + input-method-v2）。\
         每个引擎的候选数/模糊音/词库在它自己的首选项里。",
        "Engines that work natively over text-input-v3 + input-method-v2. \
         Per-engine options live in the engine's own preferences.",
    ),
    SectionDef::info(
        "others",
        "其他已安装的输入法",
        "Other Installed",
        "这些是 IBus 组件（系统里装了），但它们需要 ibus-daemon，Mojia 原生会话暂不支持启用。",
        "These are IBus components found on the system. They need ibus-daemon and cannot be \
         enabled in a native Mojia session yet.",
    ),
    SectionDef::info(
        "switch",
        "切换方式",
        "Switching",
        "中英切换（Shift）与全角/标点在引擎内部，属于引擎首选项；\
         引擎之间的切换等有第二个原生引擎再做。",
        "Chinese/English toggling happens inside the engine; switching between engines \
         comes with a second native engine.",
    ),
];

const STORAGE_SECTIONS: &[SectionDef] = &[SectionDef::info(
    "volumes",
    "卷",
    "Volumes",
    "数据来自 UDisks2。挂载/卸载可能需要授权；格式化与分区不在设置里提供。",
    "Data comes from UDisks2. Mount/unmount may need authorization; formatting is deliberately absent.",
)];

const POWER_SECTIONS: &[SectionDef] = &[SectionDef::new(
    "power",
    "空闲与电池",
    "Idle & Battery",
    "自动锁屏读 org.gnome.desktop.session.idle-delay（复用 GNOME 的键），熄屏读\
     org.mojia.wm screen-blank-delay。两者都由 Shell 读、下发给合成器：锁屏要密码，\
     熄屏只是关显示器（DPMS），碰键鼠就回来。",
    "Auto-lock reuses org.gnome.desktop.session.idle-delay; blanking reads \
     org.mojia.wm screen-blank-delay. Both are read by the shell and pushed to the \
     compositor: locking asks for a password, blanking just cuts the display (DPMS).",
)];

const NOTIFICATIONS_SECTIONS: &[SectionDef] = &[SectionDef::new(
    "notifications",
    "通知",
    "Notifications",
    "横幅开关就是勿扰：顶栏铃铛里的开关和这里写的是同一个键，两边同步。",
    "The banner switch is do-not-disturb; the panel toggle writes the same key.",
)];

const PRINTER_SECTIONS: &[SectionDef] = &[
    SectionDef::info(
        "printers",
        "打印队列",
        "Queues",
        "CUPS 里配好的队列。「设为默认」只改你自己（~/.cups/lpoptions）：系统级默认要 admin 授权，\
         我们不动。",
        "Queues configured in CUPS. Set-default only affects your account; the system default \
         needs admin rights.",
    ),
    SectionDef::info(
        "jobs",
        "任务",
        "Jobs",
        "还没打完的任务。取消只能取消你自己有权限的（CUPS 会拒绝别人的）。",
        "Pending jobs. You can only cancel jobs you are allowed to cancel.",
    ),
];

const DISPLAY_SECTIONS: &[SectionDef] = &[
    SectionDef::new(
        "layout",
        "排列与缩放",
        "Layout & Scaling",
        "分辨率、方向、缩放。改完立刻生效：Shell 写 gsettings 并下发给合成器，         合成器走 output-management 那套逻辑（真的重新 modeset）。",
        "Resolution, orientation and scaling. Applies immediately via the compositor's \
         output-management path (a real modeset).",
    ),
    SectionDef::info(
        "output",
        "输出",
        "Outputs",
        "从 sysfs（/sys/class/drm）只读枚举连接器：型号、连接状态、可选分辨率。\
         读 sysfs 不需要 DRM master，所以不打扰正在跑的会话。要改就去上面的「排列与缩放」。",
        "Read-only connector list from sysfs: model, status, modes. Reading sysfs needs no DRM \
         master. To change anything, use \"Layout & Scaling\" above.",
    ),
];

const COLOR_SECTIONS: &[SectionDef] = &[
    SectionDef::new(
        "night-light",
        "夜灯",
        "Night Light",
        "DRM 后端会改写 CRTC 的 gamma 查找表——黑还是黑，只把白点往暖色挪（这是真夜灯）。\
         winit 后端拿不到 gamma，退回在场景上叠一层半透明暖色，代价是黑位会被抬亮。",
        "The DRM backend rewrites the CRTC gamma ramp: black stays black, only the white point \
         moves warm. The winit backend has no gamma and falls back to a warm overlay.",
    ),
    SectionDef::info(
        "output",
        "显示器",
        "Displays",
        "只读枚举 /sys/class/drm：连接状态、型号、分辨率与刷新率。ICC 配置需要 colord，\
         这一页不做（不摆点了没反应的开关）。",
        "Read-only /sys/class/drm listing: status, model, modes. ICC profiles need colord and \
         are deliberately out of scope.",
    ),
];

const MOUSE_SECTIONS: &[SectionDef] = &[
    SectionDef::new(
        "mouse",
        "鼠标",
        "Mouse",
        "速度、加速曲线、自然滚动、左右手。改完立刻生效：Shell 把值下发给合成器，\
         由 libinput 按设备应用（合成器自己读 dconf 会破坏 §2.4 的边界）。",
        "Speed, acceleration profile, natural scrolling, left-handed. Applied immediately: the \
         shell forwards the values and libinput applies them per device.",
    ),
    SectionDef::new(
        "touchpad",
        "触控板",
        "Touchpad",
        "触摸板的速度/自然滚动/轻触点击是**单独的**设置（libinput 就是按设备配的）。",
        "Touchpad speed, natural scrolling and tap-to-click are separate settings: libinput \
         configures them per device.",
    ),
];

const A11Y_SECTIONS: &[SectionDef] = &[
    SectionDef::new(
        "seeing",
        "视觉",
        "Seeing",
        "光标相关。更大字号在「外观 → 字体缩放」（同一个 text-scaling-factor，不重复造）。",
        "Cursor settings. Larger text lives in Appearance (same text-scaling-factor).",
    ),
    SectionDef::info(
        "not-yet",
        "还没做",
        "Not Yet",
        "高对比度、屏幕阅读器（AT-SPI/Orca）、鼠标键/停留点击都需要 Shell 或合成器先消费这些键，\
         这一页不摆点了没反应的开关。",
        "High contrast, screen reader, mouse keys and dwell click need shell/compositor support \
         first, so no dead switches here.",
    ),
];

const USERS_SECTIONS: &[SectionDef] = &[
    SectionDef::info(
        "account",
        "账户",
        "Account",
        "来自 accountsservice 的只读信息（改姓名/头像要 polkit 授权，Mojia 还没有 polkit agent）。",
        "Read-only accountsservice data; editing needs polkit, which Mojia does not have yet.",
    ),
    SectionDef::info(
        "password",
        "密码",
        "Password",
        "改密码拉起系统的 passwd（setuid + PAM 对话），我们一行凭据代码都不碰。",
        "Changing the password spawns passwd so PAM handles the dialogue.",
    ),
];

const PRIVACY_SECTIONS: &[SectionDef] = &[
    SectionDef::info(
        "trash",
        "回收站",
        "Trash",
        "本机 $XDG_DATA_HOME/Trash。清空是不可撤销的，所以会先问一次。",
        "The local trash directory. Emptying is irreversible, hence the confirmation.",
    ),
    SectionDef::info(
        "recent",
        "最近使用的文件",
        "Recent Files",
        "recently-used.xbel：GTK 文件选择器、看图、办公软件都会往里写。清掉只是删记录，文件不动。",
        "recently-used.xbel, written by GTK dialogs and apps. Clearing removes only the record.",
    ),
    SectionDef::info(
        "lock",
        "屏幕",
        "Screen",
        "自动锁屏在「电源」里（同一个键：org.gnome.desktop.session 的 idle-delay）。",
        "Auto-lock lives in Power and uses the same key (idle-delay).",
    ),
];

const MULTITASKING_SECTIONS: &[SectionDef] = &[SectionDef::new(
    "workspaces",
    "工作区",
    "Workspaces",
    "复用 GNOME 的 dynamic-workspaces / num-workspaces，Shell 读到后立刻下发给合成器，\
     不用重启会话。",
    "Reuses GNOME's dynamic-workspaces / num-workspaces; the shell pushes them to the \
     compositor immediately.",
)];

const REGION_SECTIONS: &[SectionDef] = &[
    SectionDef::new(
        "locale",
        "语言与时区",
        "Language & Time Zone",
        "会话启动器把它们写进 LANG / TZ。系统级的 locale 与时钟仍然是 localectl / \
         timedatectl 的事——我们不去碰需要授权的全局状态。",
        "The session launcher exports them as LANG / TZ. System-wide locale and clock stay \
         with localectl / timedatectl.",
    ),
    SectionDef::info(
        "system",
        "系统当前值",
        "System",
        "从 localectl / timedatectl 读到的真实值，只读。",
        "Read-only values reported by localectl / timedatectl.",
    ),
];

const SEARCH_SECTIONS: &[SectionDef] = &[SectionDef::new(
    "scope",
    "搜索范围",
    "Scope",
    "概览（Super+A）里那个搜索框搜什么。设置项的索引和设置中心自己的搜索是同一份目录，\
     所以两边结果永远一致。",
    "What the overview search box covers. Settings results use the same catalog as Settings.",
)];

const KEYBOARD_SECTIONS: &[SectionDef] = &[
    SectionDef::new(
        "window",
        "窗口与切换",
        "Windows",
        "点「录制」按下新组合键。值存在 org.mojia.wm.keybindings 里，合成器收到后立即生效；\
         在 GNOME 里改过的快捷键会在首次运行时继承过来（只继承你改过的）。",
        "Click Record and press a new combination. Stored in org.mojia.wm.keybindings and \
         applied immediately; shortcuts customized in GNOME are inherited once.",
    ),
    SectionDef::new(
        "workspace",
        "工作区",
        "Workspaces",
        "1–9 对应九个工作区；带 Shift 的组合把当前窗口搬过去。",
        "1–9 map to the nine workspaces; the Shift variants move the focused window.",
    ),
];

const DATETIME_SECTIONS: &[SectionDef] = &[SectionDef::new(
    "clock",
    "时钟",
    "Clock",
    "顶栏时钟显示什么；改完立刻生效（Shell 订阅了这几个键）。",
    "What the top bar clock shows; the panel follows immediately.",
)];

const ABOUT_SECTIONS: &[SectionDef] = &[SectionDef::info(
    "info",
    "系统信息",
    "System",
    "版本、会话类型、GPU，以及本机缺了哪些 schema。",
    "Versions, session type, GPU and missing schemas.",
)];

pub static PANES: &[PaneDef] = &[
    // ---- 连接 ----------------------------------------------------------
    ready!("bluetooth", PaneGroup::Connectivity, "bluetooth-symbolic",
        "蓝牙", "Bluetooth", "适配器开关、已知设备、连接/配对/移除（BlueZ / bluetoothctl）。",
        "Adapter, known devices, connect/pair/remove (BlueZ via bluetoothctl).",
        ["bluetooth", "pair", "adapter", "headphones", "蓝牙", "配对", "适配器", "耳机", "鼠标"],
        BLUETOOTH_SECTIONS),
    ready!("network", PaneGroup::Connectivity, "network-wireless-symbolic",
        "网络", "Network", "有线、Wi-Fi 与 IPv4（NetworkManager / nmcli）。",
        "Wired, Wi-Fi and IPv4 (NetworkManager via nmcli).",
        ["network", "wifi", "wired", "ip", "dns", "网络", "无线", "有线", "上网", "连接"],
        NETWORK_SECTIONS),
    planned!("S3", "sharing", PaneGroup::Connectivity, "preferences-system-sharing-symbolic",
        "共享", "Sharing", "屏幕共享、文件共享。依赖 portal ScreenCast 与网络。",
        "Screen and file sharing. Depends on the ScreenCast portal and networking.",
        ["sharing", "screencast", "rdp", "共享", "投屏", "远程"]),

    // ---- 设备与显示 ----------------------------------------------------
    ready!("display", PaneGroup::Devices, "video-display-symbolic",
        "显示器", "Displays", "分辨率、方向、缩放（走合成器的 output-management），以及夜灯的只读信息。",
        "Resolution, orientation and scaling via output management, plus read-only output info.",
        ["display", "monitor", "resolution", "scale", "rotate", "显示器", "分辨率", "缩放", "旋转"],
        DISPLAY_SECTIONS),
    ready!("sound", PaneGroup::Devices, "audio-volume-high-symbolic",
        "声音", "Sound", "输出/输入设备、音量与默认设备（PipeWire / pactl）。",
        "Output/input devices, volume and defaults (PipeWire via pactl).",
        ["sound", "audio", "volume", "mute", "pipewire", "声音", "音频", "音量", "静音", "麦克风"],
        SOUND_SECTIONS),
    ready!("power", PaneGroup::Devices, "battery-symbolic",
        "电源", "Power", "自动锁屏与电池状态；息屏/合盖随合成器能力补。",
        "Auto-lock and battery; blanking/lid follow compositor support.",
        ["power", "battery", "suspend", "idle", "lock", "电源", "电池", "休眠", "息屏", "锁屏"],
        POWER_SECTIONS),
    ready!("multitasking", PaneGroup::Devices, "view-grid-symbolic",
        "多任务", "Multitasking", "工作区：动态或固定数量。",
        "Workspaces: dynamic or a fixed count.",
        ["workspace", "dynamic", "工作区", "多任务", "动态", "固定"],
        MULTITASKING_SECTIONS),
    ready!("appearance", PaneGroup::Devices, "applications-graphics-symbolic",
        "外观", "Appearance", "配色方案、图标与主题、界面字体与字号缩放。",
        "Color scheme, themes, fonts and text scaling.",
        ["appearance", "theme", "dark", "light", "font", "icon", "scaling",
         "外观", "主题", "深色", "浅色", "夜间", "字体", "图标", "缩放", "字号"],
        APPEARANCE_SECTIONS),
    ready!("storage", PaneGroup::Devices, "drive-harddisk-symbolic",
        "存储", "Storage", "可移动卷：挂载、卸载、占用、在文件管理器中打开。",
        "Removable volumes: mount, unmount, usage and open in the file manager.",
        ["storage", "disk", "volume", "usb", "mount", "存储", "磁盘", "卷", "U 盘", "挂载"],
        STORAGE_SECTIONS),
    ready!("desktop", PaneGroup::Devices, "preferences-desktop-symbolic",
        "桌面与面板", "Desktop", "Dock 的显示、自动隐藏与固定应用。",
        "Dock visibility, auto-hide and pinned apps.",
        ["desktop", "panel", "dock", "taskbar", "autohide", "pinned",
         "桌面", "面板", "任务栏", "码头", "自动隐藏", "固定", "收藏"],
        DESKTOP_SECTIONS),

    // ---- 应用 ----------------------------------------------------------
    ready!("apps", PaneGroup::Apps, "view-app-grid-symbolic",
        "应用", "Apps", "默认应用与开机自启动。",
        "Default applications and autostart.",
        ["apps", "default", "autostart", "mimeapps", "应用", "默认应用", "自启动", "打开方式"],
        APPS_SECTIONS),
    ready!("notifications", PaneGroup::Apps, "preferences-system-notifications-symbolic",
        "通知", "Notifications", "横幅（=勿扰）与历史保留条数。",
        "Banners (do-not-disturb) and history size.",
        ["notification", "dnd", "do not disturb", "banner", "通知", "勿扰", "打扰", "横幅"],
        NOTIFICATIONS_SECTIONS),
    ready!("search", PaneGroup::Apps, "system-search-symbolic",
        "搜索", "Search", "概览搜索搜什么：应用、设置项、匹配方式。",
        "What the overview search covers: apps, settings, matching.",
        ["search", "overview", "lookup", "搜索", "概览", "查找", "模糊"],
        SEARCH_SECTIONS),
    planned!("S4", "online-accounts", PaneGroup::Apps, "avatar-default-symbolic",
        "在线账号", "Online Accounts", "Google/Nextcloud 之类的账号（calendar/邮件用）。",
        "Online accounts such as Google or Nextcloud.",
        ["account", "online", "google", "nextcloud", "账号", "在线", "同步"]),

    // ---- 输入与硬件 ----------------------------------------------------
    ready!("mouse", PaneGroup::Input, "input-mouse-symbolic",
        "鼠标和触控板", "Mouse & Touchpad",
        "速度、加速曲线、自然滚动、左手模式、轻触点击。改完立刻生效。",
        "Speed, acceleration, natural scrolling, left-handed, tap-to-click. Applied immediately.",
        ["mouse", "touchpad", "scroll", "accel", "speed", "鼠标", "触控板", "滚动", "左手", "加速", "速度"],
        MOUSE_SECTIONS),
    ready!("keyboard", PaneGroup::Input, "input-keyboard-symbolic",
        "键盘", "Keyboard", "快捷键（其余项随合成器的按键重复一起补）。",
        "Keyboard shortcuts; repeat rate follows once the compositor supports it.",
        ["keyboard", "shortcut", "keybinding", "键盘", "快捷键", "按键"],
        KEYBOARD_SECTIONS),
    ready!("ime", PaneGroup::Input, "accessories-character-map-symbolic",
        "输入法", "Input Method", "启用哪些输入法、系统里还装了哪些；每个引擎自己管首选项。",
        "Which engines are enabled and what else is installed. Preferences stay with each engine.",
        ["input method", "ime", "ibus", "fcitx", "engine", "输入法", "输入源", "引擎", "拼音"],
        IME_SECTIONS),
    ready!("color", PaneGroup::Input, "preferences-color-symbolic",
        "色彩", "Color",
        "夜灯（真 gamma LUT）+ 显示器只读信息。ICC 配置要 colord，明确不做。",
        "Night light via real gamma LUTs plus read-only display info. ICC needs colord and is out of scope.",
        ["color", "icc", "profile", "night light", "gamma", "色彩", "颜色", "夜灯", "色温", "校色"],
        COLOR_SECTIONS),
    ready!("printers", PaneGroup::Input, "printer-symbolic",
        "打印机", "Printers", "CUPS 队列与任务（lpstat / cancel）；增删队列引导到 631。",
        "CUPS queues and jobs (lpstat / cancel); adding queues links to port 631.",
        ["printer", "cups", "print", "job", "打印机", "打印", "队列", "任务"],
        PRINTER_SECTIONS),

    // ---- 系统 ----------------------------------------------------------
    ready!("a11y", PaneGroup::System, "preferences-desktop-accessibility-symbolic",
        "无障碍", "Accessibility", "光标大小与闪烁；大字在「外观」。",
        "Cursor size and blinking; large text lives in Appearance.",
        ["a11y", "accessibility", "cursor", "blink", "无障碍", "光标", "闪烁"],
        A11Y_SECTIONS),
    ready!("privacy", PaneGroup::System, "preferences-system-privacy-symbolic",
        "隐私与安全", "Privacy & Security", "回收站与最近使用记录；锁屏指向「电源」。",
        "Trash and recent files; screen lock is in Power.",
        ["privacy", "security", "trash", "recent", "隐私", "安全", "回收站", "最近使用"],
        PRIVACY_SECTIONS),
    ready!("region", PaneGroup::System, "preferences-desktop-locale-symbolic",
        "区域与语言", "Region & Language", "会话语言与时区（下次登录生效）+ 系统当前值。",
        "Session language and time zone (next login) plus current system values.",
        ["region", "locale", "language", "timezone", "区域", "语言", "时区", "格式"],
        REGION_SECTIONS),
    ready!("users", PaneGroup::System, "system-users-symbolic",
        "用户", "Users", "当前账户信息（只读）+ 用系统 passwd 改密码。",
        "Current account info (read-only) plus password change via passwd.",
        ["user", "account", "password", "avatar", "用户", "账户", "密码", "头像"],
        USERS_SECTIONS),
    ready!("datetime", PaneGroup::System, "preferences-system-time-symbolic",
        "日期与时间", "Date & Time", "顶栏时钟显示什么（12/24 小时、秒、日期、星期）。",
        "What the top bar clock shows: 12/24-hour, seconds, date, weekday.",
        ["date", "time", "clock", "calendar", "12h", "24h",
         "日期", "时间", "时钟", "日历", "二十四小时", "星期"],
        DATETIME_SECTIONS),
    ready!("about", PaneGroup::System, "help-about-symbolic",
        "系统信息", "System", "版本与本机环境；排查问题时先看这里。",
        "Version and environment information.",
        ["about", "system", "version", "diagnostics", "gpu", "kernel",
         "关于", "系统", "版本", "诊断", "内核"],
        ABOUT_SECTIONS),
];

pub fn panes() -> &'static [PaneDef] {
    PANES
}

pub fn pane(id: &str) -> Option<&'static PaneDef> {
    PANES.iter().find(|pane| pane.id == id)
}

/// 有真实实现的面板（UI 只给这些建页面）。
pub fn ready_panes() -> impl Iterator<Item = &'static PaneDef> {
    PANES.iter().filter(|pane| pane.status.is_ready())
}

pub fn section(pane_id: &str, section_id: &str) -> Option<&'static SectionDef> {
    pane(pane_id)?.sections.iter().find(|section| section.id == section_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique() {
        let mut seen = Vec::new();
        for pane in panes() {
            assert!(!seen.contains(&pane.id), "pane id 重复：{}", pane.id);
            seen.push(pane.id);
        }
    }

    #[test]
    fn ids_are_ascii_slugs() {
        for pane in panes() {
            assert!(
                pane.id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
                "pane id 只允许小写字母、数字和连字符：{}",
                pane.id
            );
        }
    }

    #[test]
    fn every_group_has_a_pane_and_order_is_explicit() {
        for group in PaneGroup::ALL {
            assert!(panes().iter().any(|pane| pane.group == group), "{:?} 没有面板", group);
        }
        // 分组顺序必须覆盖全部 5 组，且不重复
        let mut seen = Vec::new();
        for group in PaneGroup::ALL {
            assert!(!seen.contains(&group));
            seen.push(group);
        }
        assert_eq!(seen.len(), 5);
    }

    #[test]
    fn ready_panes_have_sections_and_planned_ones_do_not() {
        for pane in panes() {
            match pane.status {
                PaneStatus::Ready => {
                    assert!(!pane.sections.is_empty(), "{} 没有 section", pane.id);
                    let mut seen = Vec::new();
                    for section in pane.sections {
                        assert!(!seen.contains(&section.id), "{} section 重复：{}", pane.id, section.id);
                        seen.push(section.id);
                    }
                }
                PaneStatus::Planned(milestone) => {
                    assert!(pane.sections.is_empty(), "{} 还没实装，不该有 section", pane.id);
                    assert!(!milestone.is_empty(), "{} 缺里程碑", pane.id);
                }
            }
        }
    }

    #[test]
    fn metadata_is_bilingual() {
        for pane in panes() {
            assert!(!pane.title_zh.is_empty() && !pane.title_en.is_empty(), "{}", pane.id);
            assert!(
                !pane.description_zh.is_empty() && !pane.description_en.is_empty(),
                "{}",
                pane.id
            );
            assert!(!pane.keywords.is_empty(), "{} 没有搜索关键词", pane.id);
            for section in pane.sections {
                assert!(!section.title_zh.is_empty() && !section.title_en.is_empty());
                assert!(!section.description_zh.is_empty() && !section.description_en.is_empty());
            }
        }
    }

    #[test]
    fn ready_panes_are_exactly_the_implemented_ones() {
        let mut ids: Vec<&str> = ready_panes().map(|pane| pane.id).collect();
        ids.sort_unstable();
        assert_eq!(
            ids,
            vec![
                "a11y", "about", "appearance", "apps", "bluetooth", "color", "datetime", "desktop",
                "display", "ime", "keyboard", "mouse", "multitasking", "network", "notifications",
                "power", "printers", "privacy", "region", "search", "sound", "storage", "users"
            ]
        );
    }
}
