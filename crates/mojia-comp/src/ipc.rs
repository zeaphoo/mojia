//! Shell ⇄ 合成器 的控制面 IPC。
//!
//! M2 用 unix socket + 行分隔 JSON（`$XDG_RUNTIME_DIR/mojia-0.ctl`）。
//! 消息结构就是 D-Bus 版 `org.mojia.Wm` 的形状（见 docs/02-architecture.md §7），
//! M4 换传输层时不需要改消息定义。
//!
//! 为什么控制面不走 Wayland：窗口列表/工作区是低频状态，不值得为它写私有协议；
//! 逐帧数据（Overview 进度）才走 Wayland（M3）。

use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread,
};

use serde::{Deserialize, Serialize};
use smithay::reexports::calloop;
use tracing::{debug, warn};

/// 一个窗口对外暴露的信息（够 Dock / Alt-Tab / 任务栏用）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowInfo {
    pub id: u64,
    pub app_id: String,
    pub title: String,
    pub workspace: usize,
    pub focused: bool,
    /// "left-half" / "maximized" / …（浮动为 null）
    pub snapped: Option<String>,
    /// 窗口外框的逻辑矩形（含合成器画的标题栏；Shell 截图预览用它）
    #[serde(default)]
    pub x: i32,
    #[serde(default)]
    pub y: i32,
    #[serde(default)]
    pub width: i32,
    #[serde(default)]
    pub height: i32,
    /// `ext-foreign-toplevel-list-v1` 的标识符。
    ///
    /// 客户端拿它去 `ext-image-copy-capture` 的 toplevel source 上换"这个窗口的图"
    /// —— 那是**窗口自己**的渲染结果，不会被遮挡影响。
    #[serde(default)]
    pub foreign_identifier: String,
}

/// 合成器状态的快照（每次变化推一份，简单但足够）
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub windows: Vec<WindowInfo>,
    pub workspace: usize,
    pub workspace_count: usize,
    /// 提示 Shell 用哪个修饰键显示快捷键提示
    pub mod_key: String,
}

/// 指针/触控板设置（与 `mojia-shell/src/client.rs` 保持一致）。
///
/// 字段和 `org.gnome.desktop.peripherals.*` 一一对应：面板只写 gsettings，
/// Shell 读出来下发，合成器把它喂给 libinput（**真源只有 gsettings 一处**）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PointerSettings {
    /// -1.0 .. 1.0（`speed` 键）
    #[serde(default)]
    pub speed: f64,
    /// `accel-profile`：`default` / `flat` / `adaptive`
    #[serde(default)]
    pub accel_profile: String,
    #[serde(default)]
    pub natural_scroll: bool,
    #[serde(default)]
    pub left_handed: bool,
    /// 只有触控板有意义（`tap-to-click`）
    #[serde(default)]
    pub tap_to_click: bool,
    /// 中键模拟（同时按左右键 / 三指轻点）
    #[serde(default)]
    pub middle_click_emulation: bool,
    /// 触控板点击方式：`default` / `areas` / `fingers`
    #[serde(default)]
    pub click_method: String,
    /// 打字时禁用触摸板
    #[serde(default)]
    pub disable_while_typing: bool,
}

/// 一条快捷键绑定（Shell 原样转发 gsettings 的值）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyBinding {
    /// `KeyAction::id()`，例如 `close-window`
    pub action: String,
    /// GNOME 风格的 accelerator 列表（只用第一条，空列表 = 解绑）
    #[serde(default)]
    pub accels: Vec<String>,
}

/// Shell → 合成器的请求
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "request", rename_all = "snake_case")]
pub enum Request {
    Activate { id: u64 },
    Close { id: u64 },
    /// 最小化/还原某个窗口（Dock 点击已聚焦窗口就是这条）
    ToggleMinimize { id: u64 },
    SwitchWorkspace { index: usize },
    CycleWindow { forward: bool },
    /// Shell 关闭 Overview（Esc / 点击空白处）
    CloseOverview,
    /// Shell 请求锁定（面板菜单里的"锁定"项）
    Lock,
    /// Shell 认证通过后请求解锁。安全边界在合成器：只有控制面能发这个请求，
    /// 而控制面是 `$XDG_RUNTIME_DIR` 下 0700 目录里的 socket，别的用户进不来。
    Unlock,
    /// 设置 Dock 自动隐藏策略：`never` / `intelligent` / `always`
    SetDockAutohide { mode: String },
    /// 设置空闲多久自动锁定（秒；0 = 关闭）。由 Shell 读 `org.gnome.desktop.session`
    /// 的 `idle-delay` 后下发 —— 配置的唯一真相在 gsettings（DR-4）。
    SetIdleTimeout { seconds: u32 },
    /// 空闲多久**熄屏**（秒；0 = 从不）。Shell 读 `org.mojia.wm` 的
    /// `screen-blank-delay` 后下发。和锁屏独立：锁屏是安全，熄屏是省电。
    SetScreenBlank { seconds: u32 },
    /// 夜灯色温（K）。0 或 >= 6500 = 关。Shell 读 `org.mojia.wm` 后下发。
    SetNightLight { temperature: u32 },
    /// 指针/触控板设置。Shell 读 `org.gnome.desktop.peripherals.{mouse,touchpad}`
    /// 后下发；合成器把它应用到 libinput 设备上（`speed` / 加速曲线 / 自然滚动 /
    /// 左手 / 轻触点击）。**配置的真源在 gsettings，合成器只负责执行**。
    SetPointerSettings {
        mouse: PointerSettings,
        touchpad: PointerSettings,
    },
    /// 每块屏的显示器配置。Shell 读 `org.mojia.wm display-monitors` 后按屏展开下发，
    /// 合成器走和 `wlr-output-management` **同一份** `apply_output_changes`。
    SetDisplayConfig { outputs: Vec<OutputConfig> },
    /// 工作区模式：`dynamic = false` 时固定 `count` 个（GNOME 的"固定工作区"）。
    /// 两个值都来自 gsettings（`org.gnome.mutter` / `org.gnome.desktop.wm.preferences`），
    /// Shell 读、合成器照办。
    SetWorkspaces { dynamic: bool, count: usize },
    /// 快捷键表。Shell 从 `org.mojia.wm.keybindings` 读出原始 accelerator 字符串，
    /// 解析在两边共用的 `mojia-settings-core::keymap`（合成器不链接 GTK）。
    SetKeybindings { bindings: Vec<KeyBinding> },
    /// 调试/自检
    Ping,
}

/// 一块屏的配置（和 `mojia-shell/src/client.rs` 的 `OutputConfig` 一致）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutputConfig {
    /// 连接器名（`HDMI-A-1`）
    pub connector: String,
    /// `auto` 或 `1920x1080@60`
    pub resolution: String,
    /// `normal` / `90` / `180` / `270`（**用户方向**）
    pub transform: String,
    /// 1.0 / 1.25 / 1.5 / 2.0
    pub scale: f64,
}

/// 合成器 → Shell 的消息
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum ServerMessage {
    /// 普通状态快照
    State { snapshot: Snapshot },
    /// 窗口切换器（Alt-Tab）：`windows` 为空表示关闭
    Switcher {
        windows: Vec<WindowInfo>,
        #[serde(default)]
        selected: Option<usize>,
    },
    /// Overview（应用网格/搜索）开关
    Overview { open: bool },
    /// 锁定状态变化
    Lock { locked: bool },
    /// 媒体键：`volume-up` / `volume-down` / `mute`
    MediaKey { key: String },
    /// 请求交互截图（`<Print>` 或面板菜单）：Shell 负责选区界面、保存、剪贴板
    Screenshot,
}

/// 每个连接的写端
type ClientSender = std::sync::mpsc::Sender<String>;

/// 控制面 socket 路径：与 Wayland socket 同名，后缀 `.ctl`
pub fn control_path(wayland_socket: &str) -> PathBuf {
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    Path::new(&dir).join(format!("{wayland_socket}.ctl"))
}

/// 控制面服务端。持有监听线程与全部连接的写端。
pub struct ControlServer {
    path: PathBuf,
    clients: Arc<Mutex<Vec<ClientSender>>>,
    latest: Arc<Mutex<String>>,
}

impl ControlServer {
    /// 在 `path` 上监听。`on_request` 由合成器注册（calloop channel）。
    pub fn bind(
        path: impl AsRef<Path>,
        on_request: calloop::channel::Sender<Request>,
    ) -> std::io::Result<Self> {
        let path = path.as_ref().to_path_buf();
        // 清掉上次异常退出留下的 socket 文件
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path)?;

        let clients: Arc<Mutex<Vec<ClientSender>>> = Arc::new(Mutex::new(Vec::new()));
        let latest: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));

        let thread_clients = Arc::clone(&clients);
        let thread_latest = Arc::clone(&latest);

        thread::Builder::new()
            .name("mojia-ctl-accept".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    match stream {
                        Ok(stream) => {
                            if let Err(err) =
                                handle_client(stream, &thread_clients, &thread_latest, &on_request)
                            {
                                debug!(%err, "控制面连接结束");
                            }
                        }
                        Err(err) => warn!(%err, "accept 失败"),
                    }
                }
            })?;

        debug!(?path, "控制面 socket 就绪");
        Ok(ControlServer {
            path,
            clients,
            latest,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 把最新快照推给所有 Shell 连接
    pub fn publish(&self, snapshot: &Snapshot) {
        let message = match serde_json::to_string(&ServerMessage::State {
            snapshot: snapshot.clone(),
        }) {
            Ok(message) => message,
            Err(err) => {
                warn!(%err, "序列化快照失败");
                return;
            }
        };

        // 只把 State 记成"最新快照"，新连接重连时不需要重放瞬态的切换器状态
        if let Ok(mut latest) = self.latest.lock() {
            *latest = message.clone();
        }

        self.broadcast(message);
    }

    /// 推送窗口切换器状态（`windows` 为空表示收起）
    pub fn publish_switcher(&self, windows: Vec<WindowInfo>, selected: Option<usize>) {
        match serde_json::to_string(&ServerMessage::Switcher { windows, selected }) {
            Ok(message) => self.broadcast(message),
            Err(err) => warn!(%err, "序列化切换器状态失败"),
        }
    }

    /// 推送 Overview 开关
    pub fn publish_overview(&self, open: bool) {
        match serde_json::to_string(&ServerMessage::Overview { open }) {
            Ok(message) => self.broadcast(message),
            Err(err) => warn!(%err, "序列化 overview 状态失败"),
        }
    }

    /// 推送媒体键（音量键由 Shell 处理并画 OSD）
    pub fn publish_media_key(&self, key: &str) {
        match serde_json::to_string(&ServerMessage::MediaKey { key: key.to_string() }) {
            Ok(message) => self.broadcast(message),
            Err(err) => warn!(%err, "序列化媒体键失败"),
        }
    }

    /// 请求 Shell 做一次交互截图
    pub fn publish_screenshot(&self) {
        match serde_json::to_string(&ServerMessage::Screenshot) {
            Ok(message) => self.broadcast(message),
            Err(err) => warn!(%err, "序列化截图请求失败"),
        }
    }

    /// 推送锁定状态
    pub fn publish_lock(&self, locked: bool) {
        match serde_json::to_string(&ServerMessage::Lock { locked }) {
            Ok(message) => self.broadcast(message),
            Err(err) => warn!(%err, "序列化锁定状态失败"),
        }
    }

    /// 现在有多少个控制面客户端连着（正常 = 1，就是 Shell）。
    ///
    /// 心跳里报它：Shell 崩了/被杀了，这个数会变 0，而组件窗口还挂在
    /// `components` 里（僵尸）—— 那时候屏幕就是"冻住的桌面"。
    pub fn client_count(&self) -> usize {
        self.clients.lock().map(|clients| clients.len()).unwrap_or(0)
    }

    fn broadcast(&self, message: String) {
        let mut clients = self.clients.lock().unwrap();
        clients.retain(|sender| sender.send(message.clone()).is_ok());
    }
}

impl Drop for ControlServer {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn handle_client(
    stream: UnixStream,
    clients: &Arc<Mutex<Vec<ClientSender>>>,
    latest: &Arc<Mutex<String>>,
    on_request: &calloop::channel::Sender<Request>,
) -> std::io::Result<()> {
    let writer = stream.try_clone()?;
    let (sender, receiver) = std::sync::mpsc::channel::<String>();

    // 读线程：把请求转发给合成器主循环
    let request_sender = on_request.clone();
    let mut reader = BufReader::new(stream);
    thread::Builder::new()
        .name("mojia-ctl-read".into())
        .spawn(move || {
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) => break,
                    Ok(_) => {
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        match serde_json::from_str::<Request>(trimmed) {
                            Ok(request) => {
                                if request_sender.send(request).is_err() {
                                    break;
                                }
                            }
                            Err(err) => warn!(%err, payload = trimmed, "无法解析控制面请求"),
                        }
                    }
                    Err(err) => {
                        debug!(%err, "控制面读失败");
                        break;
                    }
                }
            }
        })?;

    // 写线程：先把当前快照发过去，然后按需推送
    let mut latest_now = latest.lock().map(|l| l.clone()).unwrap_or_default();
    let mut writer = writer;
    thread::Builder::new()
        .name("mojia-ctl-write".into())
        .spawn(move || {
            if !latest_now.is_empty() {
                latest_now.push('\n');
                if writer.write_all(latest_now.as_bytes()).is_err() || writer.flush().is_err() {
                    return;
                }
            }
            for message in receiver {
                let mut payload = message;
                payload.push('\n');
                if writer.write_all(payload.as_bytes()).is_err() || writer.flush().is_err() {
                    return;
                }
            }
        })?;

    clients.lock().unwrap().push(sender);
    Ok(())
}
