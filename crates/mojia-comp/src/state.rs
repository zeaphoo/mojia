use std::{
    collections::HashMap,
    ffi::OsString,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use smithay::{
    desktop::{PopupManager, Space, Window, WindowSurfaceType},
    input::{
        pointer::CursorImageStatus,
        Seat, SeatState,
    },
    reexports::{
        calloop::{generic::Generic, EventLoop, Interest, LoopSignal, Mode, PostAction},
        wayland_server::{
            backend::{ClientData, ClientId, DisconnectReason},
            protocol::wl_surface::WlSurface,
            Display, DisplayHandle,
        },
    },
    utils::{Logical, Point, SERIAL_COUNTER},
    wayland::{
        compositor::{CompositorClientState, CompositorState},
        output::OutputManagerState,
        selection::data_device::DataDeviceState,
        shell::xdg::XdgShellState,
        dmabuf::{DmabufFeedback, DmabufGlobal, DmabufState},
        shell::wlr_layer::WlrLayerShellState,
        xwayland_shell::XWaylandShellState,
        shm::ShmState,
        socket::ListeningSocketSource,
    },
};

use crate::{convert, draws::PointerElement, ipc, wm::WindowEntry, Args};

use mojia_geom::Rect as MjRect;
use mojia_wm::{FocusStack, WindowId, Workspaces};

/// 合成器快捷键使用的修饰键。
///
/// 为什么可配置：nested 模式下跑在宿主桌面里时，宿主的 Super 键通常已被
/// 宿主窗口管理器抓走（GNOME 的 overlay-key），此时必须换成 Alt 或 Ctrl，
/// 否则嵌套会话里所有 Super 快捷键都收不到。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ModKey {
    #[default]
    Super,
    Alt,
    Ctrl,
}

impl ModKey {
    pub fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "super" | "logo" | "meta" => Some(ModKey::Super),
            "alt" => Some(ModKey::Alt),
            "ctrl" | "control" => Some(ModKey::Ctrl),
            _ => None,
        }
    }

    pub fn is_active(self, mods: &smithay::input::keyboard::ModifiersState) -> bool {
        match self {
            ModKey::Super => mods.logo,
            ModKey::Alt => mods.alt,
            ModKey::Ctrl => mods.ctrl,
        }
    }

    /// 这个 keysym 是不是该修饰键本身（用于检测"修饰键松开"）
    pub fn matches_keysym(self, sym: smithay::input::keyboard::Keysym) -> bool {
        use smithay::input::keyboard::keysyms;
        let raw = sym.raw();
        match self {
            ModKey::Super => raw == keysyms::KEY_Super_L || raw == keysyms::KEY_Super_R,
            ModKey::Alt => raw == keysyms::KEY_Alt_L || raw == keysyms::KEY_Alt_R,
            ModKey::Ctrl => raw == keysyms::KEY_Control_L || raw == keysyms::KEY_Control_R,
        }
    }

    /// 内置快捷键里 `<Super>` 要替换成哪个修饰键（nested 开发用）。
    pub fn super_as(self) -> Option<&'static str> {
        match self {
            ModKey::Super => None,
            ModKey::Alt => Some("Alt"),
            ModKey::Ctrl => Some("Control"),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ModKey::Super => "Super",
            ModKey::Alt => "Alt",
            ModKey::Ctrl => "Ctrl",
        }
    }
}

/// 合成器的全部可变状态。
///
/// 约定：任何改变"用户能看到的东西"的操作都要调用 [`Mojia::mark_dirty`]，
/// 由它去触发一次重绘（见 backend/mod.rs 的 `BackendHandle`）。
/// 指针事件统计（每秒汇总一次，debug 级输出）。
///
/// 为什么要有：用户报"光标移到某些地方就不动了""有时乱飘"。这两个现象在代码里
/// 只有几种可能——事件没到、被 clamp 到边界、绝对事件和相对事件打架、delta 异常大。
/// 每秒一条日志就能直接区分。
#[derive(Debug, Default, Clone, Copy)]
pub struct PointerStats {
    pub relative: u32,
    pub absolute: u32,
    /// 被夹在输出边界上的次数（>0 就说明"移不过去"是边界问题）
    pub clamped: u32,
    /// 这一秒里最大的一跳（逻辑像素）
    pub max_delta: f64,
    /// 收到位移但位置没变（被夹住/被改写）的次数
    pub stalled: u32,
}

pub struct Mojia {
    pub start_time: Instant,
    /// 调试用：`MOJIA_POINTER_AT` 已经钉了几次（见 `debug_pointer_tick`）
    pub pointer_debug_ticks: u32,
    /// 指针统计（每秒清一次，用来诊断"光标乱飘 / 卡住不动"）
    pub pointer_stats: PointerStats,
    /// 调试用：`MOJIA_CLICK_AT` 已经走了几拍
    pub click_debug_ticks: u32,
    /// 每秒按设备累计的指针位移（name → (次数, Σdx, Σdy)）
    pub pointer_by_device: std::collections::HashMap<String, (u32, f64, f64)>,
    /// 上一次报"指针位置被改写"的时间（限流用）
    pub last_pointer_drift_at: std::time::Instant,
    pub socket_name: OsString,
    pub display_handle: DisplayHandle,

    pub space: Space<Window>,
    pub loop_signal: LoopSignal,

    // ---- Smithay 状态 ----
    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    pub shm_state: ShmState,
    /// 只用于持有 wl_output/wlr-output-management 的全局，不做读取
    #[allow(dead_code)]
    pub output_manager_state: OutputManagerState,
    pub seat_state: SeatState<Self>,
    pub data_device_state: DataDeviceState,
    pub popups: PopupManager,
    pub seat: Seat<Self>,
    pub dmabuf_state: DmabufState,
    pub layer_shell_state: WlrLayerShellState,
    pub xwayland_shell_state: XWaylandShellState,
    /// X11 窗口管理器（XWayland 就绪后创建）
    pub xwm: Option<smithay::xwayland::X11Wm>,
    /// Shell 控制面（unix socket）
    pub control: Option<ipc::ControlServer>,
    /// 当前持有 grab 的 popup（用于 Esc 关闭菜单）
    pub active_popup: Option<smithay::desktop::PopupKind>,
    /// Alt-Tab 切换器的状态（打开的瞬间到修饰键松开）
    pub switcher: Option<SwitcherState>,
    /// Overview（应用网格/搜索）是否打开
    pub overview_open: bool,
    /// Dock 自动隐藏策略（由 Shell 从 dock.conf 读出来后下发）
    pub dock_autohide: crate::components::DockAutohide,
    /// 指针正停在 Dock 上（自动隐藏时用来"按住"显示状态，不让策略立刻把它藏回去）
    pub dock_hidden_by_pointer: bool,
    /// 空闲超时自动锁定的时长（None = 不自动锁）
    pub idle_timeout: Option<std::time::Duration>,
    /// 夜灯色温（0 / >=6500 = 关）。叠加的近似实现见 `mojia_wm::night_light`
    pub night_light: u32,
    /// 指针 / 触控板设置（由 Shell 从 gsettings 下发，见 `ipc::PointerSettings`）
    pub pointer_settings: ipc::PointerSettings,
    pub touchpad_settings: ipc::PointerSettings,
    /// 已接入的 libinput 设备（设置变化时要重新喂一遍）
    pub input_devices: Vec<smithay::reexports::input::Device>,
    /// `ext-foreign-toplevel-list-v1` 的状态（窗口给外部工具/Shell 的句柄）
    pub foreign_toplevel_list: Option<
        smithay::wayland::foreign_toplevel_list::ForeignToplevelListState,
    >,
    /// `ext-image-copy-capture` 的会话（窗口关掉时要给它们发 `stopped`）：
    /// (窗口的 foreign-toplevel 标识符, session)
    pub capture_sessions: Vec<(
        String,
        smithay::reexports::wayland_protocols::ext::image_copy_capture::v1::server::ext_image_copy_capture_session_v1::ExtImageCopyCaptureSessionV1,
    )>,
    /// 截图用的 dmabuf 设备（dev_t）与可渲染格式/修饰符。
    ///
    /// `ext-image-copy-capture` 要把它们广播给客户端：客户端必须在这块设备上、
    /// 用这些格式分配 dmabuf，我们才导得进来。
    pub capture_dmabuf_device: Option<u64>,
    pub capture_dmabuf_formats: Vec<smithay::backend::allocator::Format>,
    /// 还在监听的 cursor session（`ext-image-copy-capture` 的 cursor 部分）：
    /// (捕获来源, session)。指针移动时给它们发 position/hotspot。
    pub cursor_sessions: Vec<(
        crate::handlers::image_copy_capture::SourceKind,
        smithay::reexports::wayland_protocols::ext::image_copy_capture::v1::server::ext_image_copy_capture_cursor_session_v1::ExtImageCopyCaptureCursorSessionV1,
    )>,
    /// `wlr-output-management` 的全局状态（serial + 已绑定的客户端）
    pub output_management: crate::handlers::output_management::OutputManagementState,
    /// 夜灯是否走**真 gamma LUT**（DRM 后端且成功拿到 CRTC 时才是 true）。
    ///
    /// 为 true 时 `scene` 不再叠加暖色 —— 否则等于同一件事做两遍，
    /// 画面会明显偏橙（而且抬亮黑位）。
    pub night_light_gamma: bool,
    /// 需要把当前色温重新写进 gamma 表（色温变了 / 刚拿到 master）
    pub gamma_dirty: bool,
    /// 调试钩子 `MOJIA_SCREENSHOT_AFTER` 是否已经触发过（只触发一次）
    pub debug_screenshot_sent: bool,
    /// 空闲多久熄屏（秒；`None` = 从不）。Shell 读 `org.mojia.wm screen-blank-delay` 下发。
    ///
    /// 和锁屏**独立**：锁屏是安全（要密码），熄屏是省电（碰一下鼠标就回来，
    /// 没锁的话也不会问你密码）。
    pub screen_blank_delay: Option<u32>,
    /// 屏幕现在是黑的（DPMS off / 嵌套后端画黑）
    pub screen_off: bool,
    /// 什么时候锁的屏（锁屏期间的"最后活动"基准：熄屏计时要用）
    pub locked_since: Option<Instant>,
    /// 累计**已提交**的帧数（跨输出）。心跳日志用它判断"画面还在动吗"。
    pub frames_committed: u64,
    /// 累计收到多少**客户端提交**（`wl_surface.commit`）。
    ///
    /// 和 `frames_committed` 一起看就能定位"画面冻住"是哪一段的问题：
    /// - commits 在涨、frames 不涨 → 是我们的脏区/渲染路径坏了
    /// - commits 不涨 → 客户端自己没在画（GTK 帧时钟没被叫醒 / 等 frame callback）
    pub client_commits: u64,
    /// 我们"主动唤醒"出帧的次数（因为发现客户端在等 frame callback）
    pub wake_count: u64,
    /// 调试钩子 `MOJIA_SCREEN_OFF_TEST=<秒>`：到点强制熄屏、3 秒后自动亮回来
    /// （只触发一次）。真机验证 DPMS 用，免得让人干等空闲超时。
    pub debug_screen_off_done: bool,
    /// 最后一次收到输入的时间（空闲检测用）
    pub last_activity: Instant,
    // ---- 日常协议（见 handlers/protocols.rs）----
    /// `zwp_idle_inhibit_manager_v1`
    pub idle_inhibit_manager: Option<smithay::wayland::idle_inhibit::IdleInhibitManagerState>,
    /// `ext_idle_notifier_v1`（需要 loop handle，在 main 里创建）
    pub idle_notifier: Option<smithay::wayland::idle_notify::IdleNotifierState<Self>>,
    /// 正在抑制空闲的表面（看视频/演示的客户端）
    pub inhibited_surfaces: Vec<WlSurface>,
    /// 正在抑制合成器快捷键的表面（虚拟机/远程桌面）
    pub shortcut_inhibitors: Vec<WlSurface>,
    /// 上一次指针位置（算相对位移给 relative-pointer 用）
    pub last_pointer_location: smithay::utils::Point<f64, smithay::utils::Logical>,
    pub pointer_constraints_state: Option<smithay::wayland::pointer_constraints::PointerConstraintsState>,
    pub relative_pointer_state: Option<smithay::wayland::relative_pointer::RelativePointerManagerState>,
    pub keyboard_shortcuts_inhibit_state:
        Option<smithay::wayland::keyboard_shortcuts_inhibit::KeyboardShortcutsInhibitState>,
    pub primary_selection_state: smithay::wayland::selection::primary_selection::PrimarySelectionState,
    /// `ext-data-control-v1`：剪贴板管理器 / `wl-paste --watch` 这类"非焦点"客户端
    pub data_control_state:
        Option<smithay::wayland::selection::ext_data_control::DataControlState>,
    /// `zwlr-data-control-v1`：同一件事的老版本（`wl-clipboard` < 2.2 只认它）
    pub wlr_data_control_state:
        Option<smithay::wayland::selection::wlr_data_control::DataControlState>,
    pub activation_state: smithay::wayland::xdg_activation::XdgActivationState,
    /// 只持有 global，delegate 宏负责派发；不直接读
    #[allow(dead_code)]
    pub decoration_state: smithay::wayland::shell::xdg::decoration::XdgDecorationState,
    pub xwayland_keyboard_grab_state:
        Option<smithay::wayland::xwayland_keyboard_grab::XWaylandKeyboardGrabState>,

    // ---- 输入法（见 handlers/text_input.rs）----
    /// `zwp_text_input_manager_v3`：应用侧的光标/内容类型/提交入口
    #[allow(dead_code)]
    pub text_input_manager: smithay::wayland::text_input::TextInputManagerState,
    /// `zwp_input_method_manager_v2`：输入法侧（按 Shift 组词的就是它）
    #[allow(dead_code)]
    pub input_method_manager: smithay::wayland::input_method::InputMethodManagerState,
    /// 当前输入法的候选窗（不是窗口：无标题栏、不进工作区、不进 Alt-Tab）
    pub ime_popup: Option<crate::handlers::text_input::ImePopup>,

    /// wlr-screencopy 的 manager global（截图用；持有即可，不需要读）
    #[allow(dead_code)]
    pub screencopy_manager: Option<
        smithay::reexports::wayland_protocols_wlr::screencopy::v1::server::zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
    >,
    /// 是否锁定。**合成器是唯一权威**：锁屏窗口只是"画锁屏界面"的组件，
    /// 它不在（崩了/被杀了）也依然是锁定状态 —— 宁可变黑屏也不能露出窗口。
    pub locked: bool,
    /// 交给 Shell 的 token（标题里用来声明组件角色）
    pub shell_token: String,
    /// 已提升为 Shell 组件的窗口（面板/Dock/覆盖层/锁屏）
    pub components: Vec<crate::components::Component>,
    /// 窗口矩形动画（打开动画 / 尺寸动画 / 进出 Overview）
    pub window_anims: HashMap<WindowId, RectAnim>,
    /// Overview 里正在拖动某个窗口缩略图
    pub overview_drag: Option<OverviewDrag>,
    pub dmabuf_global: Option<DmabufGlobal>,
    pub dmabuf_feedback: Option<DmabufFeedback>,

    // ---- 渲染相关 ----
    pub cursor_status: CursorImageStatus,
    pub pointer_element: PointerElement,
    /// 由具体后端（winit/udev）注入，用于按需触发重绘
    pub backend: Option<Rc<dyn crate::backend::BackendHandle>>,
    /// 有脏区域待重绘
    pub needs_redraw: bool,
    /// 窗口叠放序列号，用于调试
    pub next_cascade: u32,
    /// 快捷键修饰键（也用于"Mod+拖动窗口"这类指针手势）
    pub mod_key: ModKey,
    /// 键盘快捷键表：默认内置，Shell 连上后用 dconf 的值覆盖
    pub keymap: crate::keymap::Keymap,

    // ---- 窗口管理（策略来自 mojia-wm，纯逻辑）----
    /// 全部被管理的窗口（含其它工作区上未映射的）
    pub windows: Vec<WindowEntry>,
    /// 动态工作区
    pub workspaces: Workspaces,
    /// MRU 焦点栈
    pub focus_stack: FocusStack,
    /// 下一个窗口 id
    pub next_window_id: WindowId,
    /// 拖拽时的吸附预览
    pub snap_preview: Option<SnapPreview>,
}

/// 让 X11（XWayland）窗口真正拿到 X 服务器里的键盘焦点。
///
/// `KeyboardFocus` 类型必须保持 `WlSurface`（`PopupManager::grab_popup` 写死了这个约束），
/// 所以没法直接用 smithay 的 `KeyboardTarget for X11Surface`。但那段实现里除了
/// 给 wl_surface 发 enter 之外，还做了**只有它才会做的事**：`XSetInputFocus`
/// （以及 GloballyActive 时的 `WM_TAKE_FOCUS`）。缺了这一步，X11 客户端能点能拖、
/// 但一个按键都收不到（xev 里 KeyPress 计数为 0）。
///
/// 这里单独把它调用一次：`set_focus` 负责 seat 的焦点簿记，`enter` 负责 X 侧焦点。
/// 重复的 `wl_keyboard.enter` 对客户端是幂等的（GDK 只是重新读一遍按键集合）。
fn focus_x11_window(state: &mut Mojia, window: &Window, serial: smithay::utils::Serial) {
    use smithay::input::keyboard::KeyboardTarget;
    let Some(x11) = window.x11_surface().cloned() else {
        return;
    };
    tracing::debug!(window = ?x11.window_id(), "X11 焦点：设置 X 服务器输入焦点");
    let Some(seat) = state.seat.get_keyboard().map(|_| state.seat.clone()) else {
        return;
    };
    KeyboardTarget::<Mojia>::enter(&x11, &seat, state, Vec::new(), serial);
}

/// 吸附预览的高亮区域（半透明白，画出"松手后窗口会占哪里"）
pub const SNAP_PREVIEW_COLOR: [f32; 4] = [0.96, 0.97, 1.0, 0.20];

/// 命中测试的结果
#[derive(Debug, Clone)]
pub enum Hit {
    /// `render_location` 是窗口的**渲染位置**（含 CSD 阴影留白偏移），
    /// 给客户端算局部坐标时必须用它，不能用 `element_location`（几何位置）。
    Window {
        window: Window,
        render_location: Point<i32, Logical>,
    },
    Layer {
        surface: WlSurface,
        location: Point<f64, Logical>,
        /// layer surface 是否可以拿键盘焦点（menu/Exclusive/OnDemand）；后续给 Esc 路由用
        #[allow(dead_code)]
        keyboard_interactive: bool,
    },
}

/// 窗口矩形动画：把窗口从 `from` 画到 `to`（逻辑坐标，输出内）。
///
/// 尺寸动画的关键是**延迟 configure**：动画期间客户端保持原尺寸，
/// 我们只把它的纹理缩放到目标矩形；动画结束后才真正 configure 到目标尺寸。
#[derive(Debug, Clone, Copy)]
pub struct RectAnim {
    pub start: Instant,
    pub duration: Duration,
    pub from: mojia_geom::Rect,
    pub to: mojia_geom::Rect,
    /// 动画结束后是否需要把几何真正应用给客户端（尺寸动画需要，纯视觉动画不需要）
    pub commit_geometry: bool,
}

impl RectAnim {
    /// 三次缓出：起手快、收尾稳
    pub fn progress(&self, now: Instant) -> f64 {
        let elapsed = now.saturating_duration_since(self.start).as_secs_f64();
        let total = self.duration.as_secs_f64().max(0.001);
        let t = (elapsed / total).clamp(0.0, 1.0);
        1.0 - (1.0 - t).powi(3)
    }

    pub fn rect_at(&self, now: Instant) -> mojia_geom::Rect {
        let t = self.progress(now);
        let lerp = |a: i32, b: i32| (a as f64 + (b - a) as f64 * t).round() as i32;
        mojia_geom::Rect::new(
            lerp(self.from.x, self.to.x),
            lerp(self.from.y, self.to.y),
            lerp(self.from.w.max(1), self.to.w.max(1)),
            lerp(self.from.h.max(1), self.to.h.max(1)),
        )
    }

    pub fn finished(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.start) >= self.duration
    }
}

/// Overview 里拖动缩略图的状态
#[derive(Debug, Clone, Copy)]
pub struct OverviewDrag {
    pub id: WindowId,
    /// 指针相对缩略图左上角的偏移（让缩略图跟手，不跳）
    pub grab_offset: Point<i32, Logical>,
    /// 指针当前位置（逻辑坐标）
    pub current: Point<f64, Logical>,
    /// 按下时的位置（用来区分"点一下"和"拖走"）
    pub start: Point<f64, Logical>,
    /// 拖动开始前所在的工作区
    pub from_workspace: usize,
}

/// Alt-Tab 切换器：按 MRU 顺序列出当前工作区的窗口
#[derive(Debug, Clone)]
pub struct SwitcherState {
    pub windows: Vec<WindowId>,
    pub selected: usize,
}

pub struct SnapPreview {
    pub zone: mojia_wm::SnapZone,
    pub rect: MjRect,
    pub buffer: smithay::backend::renderer::element::solid::SolidColorBuffer,
}

impl Mojia {
    pub fn new(event_loop: &mut EventLoop<'static, Self>, display: Display<Self>, args: &Args) -> Self {
        let start_time = Instant::now();
        let dh = display.handle();
        let dh_for_globals = dh.clone();

        let compositor_state = CompositorState::new::<Self>(&dh);
        let xdg_shell_state = XdgShellState::new::<Self>(&dh);
        let shm_state = ShmState::new::<Self>(&dh, vec![]);
        let output_manager_state = OutputManagerState::new_with_xdg_output::<Self>(&dh);
        let mut seat_state = SeatState::new();
        let data_device_state = DataDeviceState::new::<Self>(&dh);
        let popups = PopupManager::default();
        let dmabuf_state = DmabufState::new();
        let layer_shell_state = WlrLayerShellState::new::<Self>(&dh);
        let xwayland_shell_state = XWaylandShellState::new::<Self>(&dh);

        // seat：M0 假设键盘和指针永远存在
        let mut seat: Seat<Self> = seat_state.new_wl_seat(&dh, "mojia");
        seat.add_keyboard(Default::default(), 250, 35).unwrap();
        seat.add_pointer();

        let space = Space::default();
        let socket_name = Self::init_wayland_listener(display, event_loop, &args.socket);
        let loop_signal = event_loop.get_signal();

        Self {
            start_time,
            pointer_debug_ticks: 0,
            pointer_stats: PointerStats::default(),
            click_debug_ticks: 0,
            pointer_by_device: std::collections::HashMap::new(),
            last_pointer_drift_at: std::time::Instant::now(),
            display_handle: dh,
            space,
            loop_signal,
            socket_name,
            compositor_state,
            xdg_shell_state,
            shm_state,
            output_manager_state,
            seat_state,
            data_device_state,
            popups,
            seat,
            dmabuf_state,
            layer_shell_state,
            xwayland_shell_state,
            xwm: None,
            control: None,
            active_popup: None,
            switcher: None,
            overview_open: false,
            dock_autohide: crate::components::DockAutohide::Intelligent,
            dock_hidden_by_pointer: false,
            idle_timeout: None,
            night_light: 0,
            foreign_toplevel_list: None,
            cursor_sessions: Vec::new(),
            output_management: Default::default(),
            capture_dmabuf_device: None,
            capture_dmabuf_formats: Vec::new(),
            capture_sessions: Vec::new(),
            pointer_settings: ipc::PointerSettings::default(),
            touchpad_settings: ipc::PointerSettings::default(),
            input_devices: Vec::new(),
            night_light_gamma: false,
            gamma_dirty: true,
            debug_screenshot_sent: false,
            screen_blank_delay: None,
            screen_off: false,
            locked_since: None,
            frames_committed: 0,
            client_commits: 0,
            wake_count: 0,
            debug_screen_off_done: false,
            last_activity: Instant::now(),
            idle_inhibit_manager: None,
            idle_notifier: None,
            inhibited_surfaces: Vec::new(),
            shortcut_inhibitors: Vec::new(),
            last_pointer_location: smithay::utils::Point::from((0.0, 0.0)),
            pointer_constraints_state: None,
            relative_pointer_state: None,
            keyboard_shortcuts_inhibit_state: None,
            primary_selection_state: smithay::wayland::selection::primary_selection::PrimarySelectionState::new::<Self>(&dh_for_globals),
            data_control_state: None,
            wlr_data_control_state: None,
            activation_state: smithay::wayland::xdg_activation::XdgActivationState::new::<Self>(&dh_for_globals),
            decoration_state: smithay::wayland::shell::xdg::decoration::XdgDecorationState::new::<Self>(&dh_for_globals),
            xwayland_keyboard_grab_state: None,
            text_input_manager: smithay::wayland::text_input::TextInputManagerState::new::<Self>(
                &dh_for_globals,
            ),
            input_method_manager:
                smithay::wayland::input_method::InputMethodManagerState::new::<Self, _>(
                    &dh_for_globals,
                    |_client| true,
                ),
            ime_popup: None,
            screencopy_manager: None,
            locked: false,
            shell_token: String::new(),
            components: Vec::new(),
            window_anims: HashMap::new(),
            overview_drag: None,
            dmabuf_global: None,
            dmabuf_feedback: None,
            cursor_status: CursorImageStatus::default_named(),
            pointer_element: PointerElement::default(),
            backend: None,
            needs_redraw: false,
            next_cascade: 0,
            keymap: crate::keymap::Keymap::builtin(args.mod_key.super_as()),
            mod_key: args.mod_key,
            windows: Vec::new(),
            workspaces: Workspaces::new(),
            focus_stack: FocusStack::new(),
            next_window_id: 1,
            snap_preview: None,
        }
    }

    fn init_wayland_listener(
        display: Display<Self>,
        event_loop: &mut EventLoop<'static, Self>,
        socket: &str,
    ) -> OsString {
        let listening_socket = ListeningSocketSource::with_name(socket)
            .or_else(|_| ListeningSocketSource::new_auto())
            .expect("无法创建 Wayland socket");

        let socket_name = listening_socket.socket_name().to_os_string();
        let loop_handle = event_loop.handle();

        loop_handle
            .insert_source(listening_socket, move |client_stream, _, state| {
                match state
                    .display_handle
                    .insert_client(client_stream, Arc::new(ClientState::default()))
                {
                    Ok(client) => {
                        tracing::info!(client = ?client.id(), "客户端已连接");
                    }
                    Err(err) => tracing::warn!(%err, "插入 Wayland 客户端失败"),
                }
            })
            .expect("注册 socket 事件源失败");

        loop_handle
            .insert_source(
                Generic::new(display, Interest::READ, Mode::Level),
                |_, display, state| {
                    tracing::trace!("display fd 可读，开始 dispatch");
                    // SAFETY: display 的所有权在事件循环里，不会被 drop
                    unsafe {
                        let display = display.get_mut();
                        match display.dispatch_clients(state) {
                            Ok(n) => {
                                tracing::trace!(requests = n, "dispatch 完成")
                            }
                            Err(err) => tracing::error!(%err, "dispatch 客户端失败"),
                        }
                        // 关键：dispatch 只读请求，回复必须 flush 出去，
                        // 否则客户端会一直等（并且再也不会发新请求，事件循环也随之睡死）
                        if let Err(err) = display.flush_clients() {
                            tracing::error!(%err, "flush 客户端失败");
                        }
                    }

                    // 客户端销毁 surface（关窗）不会触发 commit，必须在这里清理并重绘，
                    // 否则窗口会"留在屏幕上"。
                    state.sync_windows();
                    Ok(PostAction::Continue)
                },
            )
            .expect("注册 display 事件源失败");

        socket_name
    }

    /// 标记需要重绘，并请求后端在下一帧重绘。
    pub fn mark_dirty(&mut self) {
        self.needs_redraw = true;
        if let Some(backend) = &self.backend {
            backend.request_repaint();
        }
    }

    /// 命中测试（含 layer surface 与窗口的正确层序）。
    ///
    /// 顺序：overlay → top（面板/Dock）→ 普通窗口 → bottom → background（桌面图标）。
    pub fn surface_under(&self, pos: Point<f64, Logical>) -> Option<(WlSurface, Point<f64, Logical>)> {
        match self.hit_test(pos) {
            Some(Hit::Layer { surface, location, .. }) => Some((surface, location)),
            Some(Hit::Window {
                window,
                render_location,
            }) => window
                .surface_under(pos - render_location.to_f64(), WindowSurfaceType::ALL)
                .map(|(surface, p)| (surface, (p + render_location).to_f64())),
            None => None,
        }
    }

    /// 完整命中测试。除了"是谁"，还要告诉调用方它是不是可聚焦的 layer surface。
    pub fn hit_test(&self, pos: Point<f64, Logical>) -> Option<Hit> {
        use smithay::desktop::layer_map_for_output;
        use smithay::wayland::shell::wlr_layer::Layer as WlrLayer;

        let output = self.space.outputs().find(|output| {
            self.space
                .output_geometry(output)
                .map(|geo| geo.to_f64().contains(pos))
                .unwrap_or(false)
        })?;
        let output_geo = self.space.output_geometry(output)?;
        let local = pos - output_geo.loc.to_f64();

        let layer_hit = |wanted: &[WlrLayer]| -> Option<Hit> {
            let map = layer_map_for_output(output);
            for layer_kind in wanted {
                let Some(layer) = map.layer_under(*layer_kind, local) else {
                    continue;
                };
                let Some(layer_geo) = map.layer_geometry(layer) else {
                    continue;
                };
                let keyboard = layer.can_receive_keyboard_focus();
                if let Some((surface, loc)) =
                    layer.surface_under(local - layer_geo.loc.to_f64(), WindowSurfaceType::ALL)
                {
                    return Some(Hit::Layer {
                        location: (loc + layer_geo.loc).to_f64() + output_geo.loc.to_f64(),
                        surface,
                        keyboard_interactive: keyboard,
                    });
                }
            }
            None
        };

        if let Some(hit) = layer_hit(&[WlrLayer::Overlay, WlrLayer::Top]) {
            return Some(hit);
        }

        if let Some((window, render_location)) = self.space.element_under(pos) {
            return Some(Hit::Window {
                window: window.clone(),
                render_location,
            });
        }

        layer_hit(&[WlrLayer::Bottom, WlrLayer::Background])
    }

    /// 把键盘焦点交给一个 layer surface（点面板/菜单时用）
    pub fn focus_layer_surface(&mut self, surface: WlSurface) {
        tracing::debug!(?surface, "键盘焦点交给表面");
        let serial = SERIAL_COUNTER.next_serial();
        if let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.set_focus(self, Some(surface), serial);
        }
        self.mark_dirty();
    }

    /// 命中测试：返回光标下最上层窗口及其位置。
    pub fn window_under(&self, pos: Point<f64, Logical>) -> Option<(Window, Point<i32, Logical>)> {
        self.space
            .element_under(pos)
            .map(|(window, location)| (window.clone(), location))
    }

    pub fn window_for_surface(&self, surface: &WlSurface) -> Option<Window> {
        self.space
            .elements()
            .find(|window| window.toplevel().is_some_and(|t| t.wl_surface() == surface))
            .cloned()
    }

    /// 聚焦某个窗口（None = 取消所有焦点）。
    ///
    /// 同时维护 `activated` 状态：客户端靠它决定标题栏是否高亮。
    /// 注意遍历的是"全部被管理窗口"而不是 `space` 里的窗口：
    /// 其它工作区上的窗口已被移出 `space`，同样需要被置为非激活。
    pub fn focus_window(&mut self, window: Option<Window>) {
        let serial = SERIAL_COUNTER.next_serial();
        let before = self.focused_id();
        let keyboard = self.seat.get_keyboard().unwrap();

        if let Some(window) = window.as_ref() {
            self.space.raise_element(window, true);
        }

        // 用 `WaylandFocus::wl_surface()`：X11 窗口没有 toplevel，但（关联之后）
        // 有 wl_surface。只看 toplevel 会让 X11 窗口连 wl_keyboard.enter 都收不到。
        use smithay::wayland::seat::WaylandFocus;
        let focused_surface = window
            .as_ref()
            .and_then(|w| w.wl_surface().map(|surface| surface.into_owned()));

        keyboard.set_focus(self, focused_surface, serial);

        // X11 窗口还需要把 X 服务器里的输入焦点切过去（详见 focus_x11_window）
        if let Some(window) = window.as_ref() {
            if window.x11_surface().is_some() {
                focus_x11_window(self, window, serial);
            }
        }

        let focused_id = window.as_ref().and_then(|w| self.id_of(w));
        if let Some(id) = focused_id {
            self.focus_stack.focus(id);
        }

        for entry in &self.windows {
            let active = Some(entry.id) == focused_id;
            entry.window.set_activated(active);
            if let Some(toplevel) = entry.window.toplevel() {
                toplevel.send_pending_configure();
            }
        }

        self.mark_dirty();
        // 焦点变化要同步给 Shell（Dock 的"当前窗口"高亮、窗口列表都依赖它）。
        // 注意：Wayland 窗口恰好还能靠首次 commit 的标题变化触发一次 publish，
        // X11 窗口没有 commit，漏了这句就永远不出现在 Dock 里。
        //
        // 但**焦点没变就别发**：Shell 收到快照会重建 Dock/面板的控件，
        // 正在按下的那个按钮会被销毁 —— 表现就是"右键菜单永远不弹"
        // （点击组件时会 focus 它，于是每次点 Dock 都触发一次重建）。
        // **不要**在这里做"焦点没变就不发"的优化：X11 窗口的焦点判定依赖
        // `wl_surface()` 关联，一旦判空就会让 X11 窗口永远进不了快照/Dock。
        // 真正的省事办法在 Shell 侧：快照没变就不重建控件（见 Dock::update）。
        let _ = before;
        self.publish_state();
    }

    pub fn focused_window(&self) -> Option<Window> {
        let surface = self.seat.get_keyboard().and_then(|k| k.current_focus())?;
        // 用 `Window::wl_surface()` 比较而不是 `toplevel()`：
        // X11（XWayland）窗口没有 toplevel，但有 wl_surface —— 只认 toplevel 的话
        // X11 窗口永远"没焦点"，`focus_window` 里那套"焦点变了才 publish"就永远不成立，
        // 表现是 X11 窗口不进快照/Dock。
        use smithay::wayland::seat::WaylandFocus;
        self.space
            .elements()
            .find(|window| {
                window
                    .wl_surface()
                    .map(|candidate| candidate.as_ref() == &surface)
                    .unwrap_or(false)
            })
            .cloned()
    }

    /// 当前输出（M1 只有单输出；M4 多输出时改成按 focal output）
    pub fn output_rect(&self) -> MjRect {
        self.space
            .outputs()
            .next()
            .and_then(|output| self.space.output_geometry(output))
            .map(convert::rect_to_mj)
            .unwrap_or(MjRect::new(0, 0, 1280, 800))
    }

    pub fn focused_id(&self) -> Option<WindowId> {
        self.focused_window().and_then(|w| self.id_of(&w))
    }

    pub fn close_focused(&mut self) {
        if let Some(window) = self.focused_window() {
            close_window(&window);
        }
    }

    /// 级联排布下一个新窗口的位置（GNOME 式的"从中间往右下堆"）。
    pub fn next_cascade_location(&mut self) -> Point<i32, Logical> {
        // 只用于估算居中位置，真实尺寸由客户端自己决定
        let assumed = (900, 640);
        let step = 40;
        let idx = self.next_cascade % 6;
        self.next_cascade = self.next_cascade.wrapping_add(1);

        let output_size = self
            .space
            .outputs()
            .next()
            .and_then(|o| self.space.output_geometry(o))
            .map(|geo| geo.size)
            .unwrap_or_else(|| (1280, 800).into());

        let base_x = (output_size.w - assumed.0) / 2;
        let base_y = (output_size.h - assumed.1) / 2;
        Point::from((
            (base_x + step * idx as i32).max(0),
            (base_y + step * idx as i32).max(0),
        ))
    }

    #[allow(dead_code)]
    /// 把指针焦点设置到当前光标下的表面（并返回它）。
    pub fn update_pointer_focus(&mut self) -> Option<(WlSurface, Point<f64, Logical>)> {
        let pointer = self.seat.get_pointer()?;
        let pos = pointer.current_location();
        let under = self.surface_under(pos);
        pointer.motion(
            self,
            under.clone(),
            &smithay::input::pointer::MotionEvent {
                location: pos,
                serial: SERIAL_COUNTER.next_serial(),
                time: 0,
            },
        );
        pointer.frame(self);
        under
    }
}

#[derive(Default)]
pub struct ClientState {
    pub compositor_state: CompositorClientState,
}

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
}

/// 请求关闭一个窗口（Wayland 与 X11 两种实现）。
///
/// X11 窗口没有 `toplevel()`，只写 `toplevel().send_close()` 的话
/// `Mod+Q` / Dock 菜单里的"关闭"对 X11 应用完全无效（黑洞，没有任何提示）。
pub fn close_window(window: &smithay::desktop::Window) {
    if let Some(toplevel) = window.toplevel() {
        toplevel.send_close();
    } else if let Some(surface) = window.x11_surface() {
        if let Err(err) = surface.close() {
            tracing::warn!(%err, "关闭 X11 窗口失败");
        }
    }
}
