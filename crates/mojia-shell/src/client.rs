//! 与合成器控制面（unix socket，行分隔 JSON）通信。

use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread,
};

use serde::{Deserialize, Serialize};

// ---- 与 mojia-comp/src/ipc.rs 保持一致的消息定义 ----

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowInfo {
    pub id: u64,
    #[serde(default)]
    pub app_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub workspace: usize,
    #[serde(default)]
    pub focused: bool,
    #[serde(default)]
    pub snapped: Option<String>,
    /// 窗口外框的逻辑矩形（合成器算好，截图预览用）
    #[serde(default)]
    pub x: i32,
    #[serde(default)]
    pub y: i32,
    #[serde(default)]
    pub width: i32,
    #[serde(default)]
    pub height: i32,
    /// `ext-foreign-toplevel-list` 的标识符：拿它去 `ext-image-copy-capture`
    /// 的 toplevel source 换"这个窗口的图"
    #[serde(default)]
    pub foreign_identifier: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    #[serde(default)]
    pub windows: Vec<WindowInfo>,
    #[serde(default)]
    pub workspace: usize,
    #[serde(default)]
    pub workspace_count: usize,
    #[serde(default)]
    pub mod_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "request", rename_all = "snake_case")]
pub enum Request {
    Activate { id: u64 },
    Close { id: u64 },
    /// 最小化 / 还原（点击已聚焦的 Dock 图标时用）
    ToggleMinimize { id: u64 },
    SwitchWorkspace { index: usize },
    CycleWindow { forward: bool },
    CloseOverview,
    /// 请求锁定
    Lock,
    /// PAM 认证通过后请求解锁（锁定状态的权威在合成器）
    Unlock,
    /// 空闲多少秒自动锁定（0 = 关闭）。Shell 读 gsettings 后下发。
    SetIdleTimeout { seconds: u32 },
    /// 空闲多少秒熄屏（0 = 从不）。和锁屏独立：熄屏碰键鼠就回来。
    SetScreenBlank { seconds: u32 },
    /// Dock 自动隐藏策略：never / intelligent / always
    SetDockAutohide { mode: String },
    /// 夜灯色温（K；0 = 关）。Shell 读 `org.mojia.wm` 后下发。
    SetNightLight { temperature: u32 },
    /// 指针/触控板设置。Shell 读 `org.gnome.desktop.peripherals.*` 后下发；
    /// 合成器把它喂给 libinput（真源只有 gsettings 一处）。
    SetPointerSettings {
        mouse: PointerSettings,
        touchpad: PointerSettings,
    },
    /// 每块屏的配置（分辨率 / 方向 / 缩放）。Shell 读 `org.mojia.wm display-monitors`
    /// 后按屏展开下发；合成器走和 `wlr-output-management` 同一份实现。
    SetDisplayConfig { outputs: Vec<OutputConfig> },
    /// 工作区模式（`org.gnome.mutter` + `org.gnome.desktop.wm.preferences`）
    SetWorkspaces { dynamic: bool, count: usize },
    /// 快捷键表（原样转发 `org.mojia.wm.keybindings` 的值）
    SetKeybindings { bindings: Vec<KeyBinding> },
    Ping,
}

/// 一块屏的配置（与 `mojia-comp/src/ipc.rs` 保持一致）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutputConfig {
    /// 连接器名（`HDMI-A-1`）
    pub connector: String,
    /// `auto` 或 `1920x1080@60`
    pub resolution: String,
    /// `normal` / `90` / `180` / `270`
    pub transform: String,
    /// 1.0 / 1.25 / 1.5 / 2.0
    pub scale: f64,
}

/// 指针/触控板设置（与 `mojia-comp/src/ipc.rs` 保持一致）
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PointerSettings {
    #[serde(default)]
    pub speed: f64,
    #[serde(default)]
    pub accel_profile: String,
    #[serde(default)]
    pub natural_scroll: bool,
    #[serde(default)]
    pub left_handed: bool,
    #[serde(default)]
    pub tap_to_click: bool,
    #[serde(default)]
    pub middle_click_emulation: bool,
    #[serde(default)]
    pub click_method: String,
    #[serde(default)]
    pub disable_while_typing: bool,
}

/// 一条快捷键绑定（与 `mojia-comp/src/ipc.rs` 保持一致）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyBinding {
    pub action: String,
    #[serde(default)]
    pub accels: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum ServerMessage {
    State { snapshot: Snapshot },
    Switcher {
        #[serde(default)]
        windows: Vec<WindowInfo>,
        #[serde(default)]
        selected: Option<usize>,
    },
    Overview {
        #[serde(default)]
        open: bool,
    },
    Lock {
        locked: bool,
    },
    MediaKey {
        key: String,
    },
    /// 合成器转发 `<Print>`：请 Shell 做一次交互截图
    Screenshot,
}

/// 从合成器收到的消息
#[derive(Debug, Clone)]
pub enum ShellMessage {
    Snapshot(Snapshot),
    Switcher {
        windows: Vec<WindowInfo>,
        selected: Option<usize>,
    },
    Overview {
        open: bool,
    },
    Lock {
        locked: bool,
    },
    MediaKey {
        key: String,
    },
    /// 合成器转发 `<Print>`：请 Shell 做一次交互截图
    Screenshot,
}

/// 控制面 socket 路径（与合成器同规则）
pub fn control_path(wayland_socket: &str) -> PathBuf {
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    Path::new(&dir).join(format!("{wayland_socket}.ctl"))
}

#[derive(Clone)]
pub struct Client {
    writer: Arc<Mutex<UnixStream>>,
}

impl Client {
    /// 连接合成器。返回客户端与快照接收端。
    pub fn connect(socket: &Path) -> std::io::Result<(Self, async_channel::Receiver<ShellMessage>)> {
        // 重试：合成器可能刚 bind 完还没 listen（或者我们从旧会话残留的 socket 上
        // 撞到 ECONNREFUSED）。以前一次失败就退出，桌面上于是没有面板/Dock。
        let stream = {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                match UnixStream::connect(socket) {
                    Ok(stream) => break stream,
                    Err(err) if std::time::Instant::now() >= deadline => return Err(err),
                    Err(_) => std::thread::sleep(std::time::Duration::from_millis(100)),
                }
            }
        };
        let mut reader = BufReader::new(stream.try_clone()?);
        let (sender, receiver) = async_channel::unbounded();

        thread::Builder::new()
            .name("mojia-shell-ctl".into())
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
                            match serde_json::from_str::<ServerMessage>(trimmed) {
                                Ok(ServerMessage::State { snapshot }) => {
                                    if sender.send_blocking(ShellMessage::Snapshot(snapshot)).is_err() {
                                        break;
                                    }
                                }
                                Ok(ServerMessage::Overview { open }) => {
                                    if sender.send_blocking(ShellMessage::Overview { open }).is_err() {
                                        break;
                                    }
                                }
                                Ok(ServerMessage::Lock { locked }) => {
                                    if sender.send_blocking(ShellMessage::Lock { locked }).is_err() {
                                        break;
                                    }
                                }
                                Ok(ServerMessage::MediaKey { key }) => {
                                    if sender.send_blocking(ShellMessage::MediaKey { key }).is_err() {
                                        break;
                                    }
                                }
                                Ok(ServerMessage::Screenshot) => {
                                    if sender.send_blocking(ShellMessage::Screenshot).is_err() {
                                        break;
                                    }
                                }
                                Ok(ServerMessage::Switcher { windows, selected }) => {
                                    if sender
                                        .send_blocking(ShellMessage::Switcher { windows, selected })
                                        .is_err()
                                    {
                                        break;
                                    }
                                }
                                Err(err) => {
                                    tracing::warn!(%err, payload = trimmed, "无法解析合成器消息")
                                }
                            }
                        }
                        Err(err) => {
                            tracing::warn!(%err, "读取控制面失败");
                            break;
                        }
                    }
                }
                tracing::warn!("控制面连接已断开");
            })?;

        Ok((
            Client {
                writer: Arc::new(Mutex::new(stream)),
            },
            receiver,
        ))
    }

    pub fn request(&self, request: &Request) {
        let Ok(payload) = serde_json::to_string(request) else {
            return;
        };
        if let Ok(mut writer) = self.writer.lock() {
            if writer.write_all(payload.as_bytes()).is_err() || writer.write_all(b"\n").is_err() {
                tracing::warn!("发送控制面请求失败");
            }
            let _ = writer.flush();
        }
    }
}
