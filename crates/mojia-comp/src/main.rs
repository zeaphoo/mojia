//! mojia-comp —— 基于 Smithay 的 Wayland 合成器。
//!
//! M0 形态：嵌套（nested）后端，跑在现有 X11/Wayland 会话的一个窗口里。
//! 已支持：xdg-shell 窗口、焦点/置顶、指针与键盘输入、CSD 拖动/缩放、
//! Super+拖动移动窗口、Super+右键拖动缩放窗口、Super+Q 关闭窗口、光标渲染。

mod backend;
mod convert;
mod cursor;
mod draws;
mod grabs;
mod handlers;
mod input;
mod state;
mod wm;

use std::{error::Error, process::Command};

use smithay::reexports::{
    calloop::EventLoop,
    wayland_server::{Display, DisplayHandle},
};
use tracing::{info, warn};

use state::Mojia;

/// calloop 的用户数据：合成器状态 + Wayland display handle。
///
/// display handle 与 state 分开存放，避免在 dispatch 客户端时借用冲突。
pub struct CalloopData {
    pub state: Mojia,
    pub display_handle: DisplayHandle,
}

fn main() -> Result<(), Box<dyn Error>> {
    let filter = std::env::var("MOJIA_DEBUG").unwrap_or_else(|_| "mojia_comp=info,warn".into());
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let args = Args::parse(std::env::args().skip(1))?;

    let mut event_loop: EventLoop<CalloopData> = EventLoop::try_new()?;
    let display: Display<Mojia> = Display::new()?;
    let display_handle = display.handle();
    let state = Mojia::new(&mut event_loop, display, &args);
    let mut data = CalloopData {
        state,
        display_handle,
    };

    backend::winit::init(&mut event_loop, &mut data)?;

    let socket = data.state.socket_name.to_string_lossy().to_string();
    info!(socket = %socket, "mojia-comp 已启动（nested 后端）");
    eprintln!();
    eprintln!("  mojia-comp 已启动，Wayland socket: {socket}");
    eprintln!("  在新终端里运行客户端：");
    eprintln!("    WAYLAND_DISPLAY={socket} gnome-text-editor");
    eprintln!("    WAYLAND_DISPLAY={socket} gtk4-demo");
    let mod_key = data.state.mod_key.label();
    eprintln!("  快捷键（修饰键 = {mod_key}）：");
    eprintln!("    {mod_key}+左键拖动   移动窗口（拖到屏幕边缘/角落可吸附，拖到顶部最大化）");
    eprintln!("    {mod_key}+右键拖动   从右下角缩放窗口");
    eprintln!("    {mod_key}+←/→/↑/↓    左半屏 / 右半屏 / 最大化 / 还原");
    eprintln!("    {mod_key}+Tab        切换窗口（MRU）");
    eprintln!("    {mod_key}+1..9       切换工作区；加 Shift 把窗口搬过去");
    eprintln!("    {mod_key}+PageUp/Down 上一个/下一个工作区");
    eprintln!("    {mod_key}+Q          关闭窗口");
    eprintln!("    {mod_key}+Escape     退出合成器");
    eprintln!();

    for cmd in &args.commands {
        spawn(cmd);
    }

    event_loop.run(None, &mut data, |_| {})?;
    Ok(())
}

fn spawn(cmd: &str) {
    info!(cmd, "启动客户端");
    match Command::new("sh").arg("-c").arg(cmd).spawn() {
        Ok(_) => {}
        Err(err) => warn!(cmd, %err, "启动客户端失败"),
    }
}

pub struct Args {
    /// Wayland socket 名称（默认 mojia-0）
    pub socket: String,
    /// 启动时自动拉起的客户端命令，可重复
    pub commands: Vec<String>,
    /// 快捷键修饰键（默认 Super；nested 模式跑在 GNOME 里时要改成 alt/ctrl）
    pub mod_key: crate::state::ModKey,
    /// DRM 预留：--nested 只是显式声明（M0 唯一后端）
    pub _nested: bool,
}

impl Args {
    fn parse(args: impl Iterator<Item = String>) -> Result<Self, Box<dyn Error>> {
        let mod_key = std::env::var("MOJIA_MOD_KEY")
            .ok()
            .and_then(|value| crate::state::ModKey::parse(&value))
            .unwrap_or_default();
        let mut parsed = Args {
            socket: "mojia-0".into(),
            commands: Vec::new(),
            mod_key,
            _nested: false,
        };

        let mut args = args.peekable();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "-h" | "--help" => {
                    println!(
                        "mojia-comp —— Mojia 桌面环境的 Wayland 合成器（M1 nested）\n\n\
                         用法: mojia-comp [选项]\n\n\
                         选项:\n  \
                           --socket <名字>      Wayland socket 名（默认 mojia-0）\n  \
                           --command <命令>     启动后自动运行该客户端，可重复\n  \
                           --mod-key <键>       快捷键修饰键: super(默认) | alt | ctrl\n  \
                           --nested             使用嵌套后端（M1 唯一后端，显式声明用）\n  \
                           -h, --help           显示帮助"
                    );
                    std::process::exit(0);
                }
                "--socket" => {
                    parsed.socket = args.next().ok_or("--socket 需要一个参数")?;
                }
                "--mod-key" => {
                    let value = args.next().ok_or("--mod-key 需要一个参数")?;
                    parsed.mod_key = crate::state::ModKey::parse(&value)
                        .ok_or_else(|| format!("未知修饰键: {value}"))?;
                }
                "--command" | "-c" => {
                    parsed.commands.push(args.next().ok_or("--command 需要一个参数")?);
                }
                "--nested" => parsed._nested = true,
                other => return Err(format!("未知参数: {other}").into()),
            }
        }

        Ok(parsed)
    }
}
