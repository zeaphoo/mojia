//! mojia-comp —— 基于 Smithay 的 Wayland 合成器。
//!
//! M0 形态：嵌套（nested）后端，跑在现有 X11/Wayland 会话的一个窗口里。
//! 已支持：xdg-shell 窗口、焦点/置顶、指针与键盘输入、CSD 拖动/缩放、
//! Super+拖动移动窗口、Super+右键拖动缩放窗口、Super+Q 关闭窗口、光标渲染。

mod backend;
mod components;
mod convert;
mod decorations;
mod cursor;
mod draws;
mod grabs;
mod handlers;
mod input;
mod keymap;
mod ipc;
mod scene;
mod state;
mod xwayland;
mod wm;

use std::{error::Error, process::Command};

use smithay::reexports::{
    calloop::EventLoop,
    wayland_server::Display,
};
use tracing::{info, warn};

use state::Mojia;

fn main() -> Result<(), Box<dyn Error>> {
    let filter = std::env::var("MOJIA_DEBUG").unwrap_or_else(|_| "mojia_comp=info,warn".into());
    let args = Args::parse(std::env::args().skip(1))?;

    // 日志去处：`--drm`（要接管 VT）默认写文件——控制台输出会被 fbcon 重绘搅乱，
    // 黑屏时根本看不到；`MOJIA_LOG_FILE` 可以显式指定路径。
    //
    // **`--drm-check` / `--drm-takeover` 只看不干**，日志一律走 stderr：
    // 它们以前会跟着 `MOJIA_LOG_FILE` 把**上一次会话的日志清空**（`File::create`
    // 是 truncate），于是"跑完自检再去看报告，日志只剩一行"。
    let read_only = args.drm_check || args.drm_takeover;
    let log_file = std::env::var_os("MOJIA_LOG_FILE")
        .filter(|_| !read_only)
        .map(std::path::PathBuf::from)
        .or_else(|| {
            (args.drm && !read_only).then(|| {
                std::env::var_os("HOME")
                    .map(|home| std::path::PathBuf::from(home).join("mojia-drm.log"))
                    .unwrap_or_else(|| std::path::PathBuf::from("/tmp/mojia-drm.log"))
            })
        });
    match log_file.as_ref().and_then(|path| std::fs::File::create(path).ok()) {
        Some(file) => {
            let file = std::sync::Mutex::new(file);
            tracing_subscriber::fmt().with_env_filter(filter).with_writer(file).init();
            eprintln!(
                "mojia-comp: 日志写入 {}",
                log_file.as_ref().map(|path| path.display().to_string()).unwrap_or_default()
            );
        }
        None => tracing_subscriber::fmt().with_env_filter(filter).init(),
    }

    // DRM 自检：报告完就退出，不起合成器、不碰屏幕
    if args.drm_check {
        backend::drm::check(&std::env::var("MOJIA_SEAT").unwrap_or_else(|_| "seat0".into()))?;
        return Ok(());
    }
    // DRM 接管：真的设模式 + 页翻转，会占满整屏（必须自己的 VT）
    if args.drm_takeover {
        backend::drm::takeover(&std::env::var("MOJIA_SEAT").unwrap_or_else(|_| "seat0".into()))?;
        return Ok(());
    }

    // 事件循环的 data 直接用 Mojia：X11Wm::start_wm 要求 loop 的 data 类型实现
    // XwmHandler，而 Wayland display 的类型参数也必须是同一个类型。
    let mut event_loop: EventLoop<'static, Mojia> = EventLoop::try_new()?;
    let display: Display<Mojia> = Display::new()?;
    let display_handle = display.handle();
    let _ = display_handle;
    let mut state = Mojia::new(&mut event_loop, display, &args);
    // 只交给 Shell 的 token：它把这个字符串写进窗口标题来声明组件角色
    state.shell_token = Mojia::generate_shell_token();
    std::env::set_var("MOJIA_SHELL_TOKEN", &state.shell_token);

    if args.drm {
        backend::drm::init(&mut event_loop, &mut state)?;
    } else {
        backend::winit::init(&mut event_loop, &mut state)?;
    }

    // ---- Shell 控制面（unix socket + 行分隔 JSON）----
    let (request_tx, request_rx) = smithay::reexports::calloop::channel::channel::<ipc::Request>();
    event_loop
        .handle()
        .insert_source(request_rx, |event, _, state: &mut Mojia| {
            if let smithay::reexports::calloop::channel::Event::Msg(request) = event {
                state.handle_control_request(request);
            }
        })?;

    // ---- 空闲检测心跳（1 秒一次）----
    //
    // 为什么不用 calloop 的 Timer：calloop 0.13 的 `Timer` 是一次性的
    // （`from_duration` 触发了就清空 deadline），想周期触发要么每次重新插入
    // （注册只增不减），要么在回调里拿不到可变的 Timer 本身。
    // 一个每秒醒一次的线程 + channel 最直白，代价可以忽略（每秒几微秒）。
    let (tick_tx, tick_rx) = smithay::reexports::calloop::channel::channel::<()>();
    // 主循环心跳：事件循环如果被某个阻塞调用卡住（DRM 上见过整整 32 秒一条日志
    // 都没有），从**另一个线程**报出来 —— 否则日志里只有一段空白，什么也证明不了。
    let heartbeat = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let beat_for_loop = heartbeat.clone();
    let beat_for_watchdog = heartbeat.clone();
    let started = std::time::Instant::now();
    std::thread::Builder::new()
        .name("mojia-idle-tick".into())
        .spawn(move || {
            let mut reported = 0u64;
            loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
                if tick_tx.send(()).is_err() {
                    break;
                }
                let beat = beat_for_watchdog.load(std::sync::atomic::Ordering::Relaxed);
                let stalled_ms = started.elapsed().as_millis() as u64 - beat;
                if stalled_ms > 2000 && stalled_ms / 2000 > reported {
                    reported = stalled_ms / 2000;
                    warn!(stalled_ms, "主循环卡住了（这段日志空白就是它）");
                }
            }
        })
        .ok();
    event_loop
        .handle()
        .insert_source(tick_rx, move |event, _, state: &mut Mojia| {
            if let smithay::reexports::calloop::channel::Event::Msg(()) = event {
                beat_for_loop.store(
                    started.elapsed().as_millis() as u64,
                    std::sync::atomic::Ordering::Relaxed,
                );
                state.check_idle();
                state.debug_screenshot_tick();
                state.debug_dpms_tick();
                state.heartbeat_tick();
                state.force_redraw_tick();
                state.debug_pointer_tick();
                state.debug_click_tick();
                state.pointer_stats_tick();
            }
        })?;

    // ---- 截图（wlr-screencopy）：让 grim 这类工具能用 ----
    handlers::screencopy::init(&state.display_handle);
    // ---- 标准截图协议（ext-image-copy-capture）：可按窗口截，遮挡问题消失 ----
    handlers::image_copy_capture::init_toplevel_list(&mut state);
    handlers::image_copy_capture::init(&state.display_handle);

    // ---- 输出管理（wlr-output-management）：给个能真改分辨率的写接口 ----
    handlers::output_management::init(&state.display_handle);

    // ---- 日常协议：idle / 指针约束 / 快捷键抑制 / 主选区 / 激活 / 装饰 ----
    handlers::protocols::init(&mut state, event_loop.handle());

    // ---- XWayland（X11 应用）：按需启动 ----
    xwayland::start(&mut event_loop, &mut state)?;

    let control_path = ipc::control_path(&state.socket_name.to_string_lossy());
    state.control = Some(ipc::ControlServer::bind(&control_path, request_tx)?);
    state.publish_state();
    // 控制面已 listen，Shell 现在连一定成功（见下面 spawn_shell 处的注释）

    let socket = state.socket_name.to_string_lossy().to_string();
    info!(
        socket = %socket,
        backend = if args.drm { "drm" } else { "nested" },
        "mojia-comp 已启动"
    );
    eprintln!();
    eprintln!("  mojia-comp 已启动，Wayland socket: {socket}");
    if let Some(control) = state.control.as_ref() {
        eprintln!("  Shell 控制面 socket: {}", control.path().display());
    }
    eprintln!("  在新终端里运行客户端：");
    eprintln!("    WAYLAND_DISPLAY={socket} gnome-text-editor");
    eprintln!("    WAYLAND_DISPLAY={socket} gtk4-demo");
    let mod_key = state.mod_key.label();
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

    // 顺序很重要：**先 bind 控制面，再拉起 Shell**。
    // Shell 一启动就会连这个 socket；以前先把 Shell spawn 出去、bind 在后面，
    // 于是 Shell 撞上"连接被拒绝"直接退出——桌面上没有面板/Dock，日志里只有一行
    // "连不上合成器控制面"（本地偶尔能连上是纯运气，取决于谁先跑到）。
    if args.shell {
        spawn_shell(log_file.as_deref());
    }

    for cmd in &args.commands {
        spawn(cmd);
    }

    event_loop.run(None, &mut state, |_| {})?;
    Ok(())
}

/// 拉起同目录下的 mojia-shell。
///
/// `log_file` 是合成器自己实际在写的那个文件：**显式传给 Shell**，并把子进程的
/// stdout/stderr 也 append 到同一个文件。以前只靠环境变量继承，结果 Shell 侧的
/// 日志（含 panic）一条都看不到 —— 调"点图标没反应"这类问题时等于瞎猜。
fn spawn_shell(log_file: Option<&std::path::Path>) {
    let Ok(exe) = std::env::current_exe() else {
        warn!("无法定位自身路径，跳过 --shell");
        return;
    };
    let shell = exe.with_file_name("mojia-shell");
    if !shell.exists() {
        warn!(path = %shell.display(), "找不到 mojia-shell，请先 cargo build");
        return;
    }
    // 先干掉残留的旧 Shell。
    //
    // `org.mojia.Shell` 是 GTK 单实例：如果上次会话留下一个，新 Shell 会
    // **activate 到旧进程然后自己退出**，屏幕上留下的其实是旧面板 —— 它连的控制面
    // 早就断了，于是"点图标没反应/要等好几秒"，而新 Shell 侧一条日志都没有。
    match Command::new("pkill").arg("-x").arg("mojia-shell").status() {
        Ok(status) if status.success() => {
            warn!("清理了残留的 mojia-shell（否则新实例会被单实例机制顶掉）");
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        _ => {}
    }

    info!(path = %shell.display(), "启动 mojia-shell");
    let mut command = Command::new(&shell);
    if let Some(path) = log_file {
        // **Shell 写自己的日志文件**，不要和合成器共用一个：
        // 两个进程各自持有 fd，tracing 的写入会交织，日志行被打断，grep 什么都抓不到
        // （踩过：Shell 的日志其实写了，但行首被合成器的日志盖掉）。
        let shell_log = path.with_file_name("mojia-shell.log");
        command.env("MOJIA_LOG_FILE", &shell_log);
        // 每轮会话重新开始（合成器自己的日志也是 create 截断的），
        // 否则多次会话的 Shell 日志会堆在同一个文件里，report 分不清是哪一轮
        let _ = std::fs::File::create(&shell_log);
        // Shell 的 stdout/stderr 也进同一个文件（panic、GTK 警告都在里面）
        if let Ok(file) = std::fs::OpenOptions::new().create(true).append(true).open(&shell_log) {
            if let Ok(clone) = file.try_clone() {
                command.stdout(std::process::Stdio::from(file));
                command.stderr(std::process::Stdio::from(clone));
            }
        }
    }
    match command.spawn() {
        Ok(_) => {}
        Err(err) => warn!(%err, "启动 mojia-shell 失败"),
    }
}

fn spawn(cmd: &str) {
    info!(cmd, "启动客户端");
    match Command::new("sh").arg("-c").arg(cmd).spawn() {
        Ok(mut child) => {
            // 命令不存在时 `sh -c` 也会成功 spawn（然后立刻退出 127）。
            // 以前这里什么都不报，于是"启动了但没窗口"完全没线索（gtk4-demo 就是这么被坑的）。
            let cmd = cmd.to_string();
            std::thread::spawn(move || match child.wait() {
                Ok(status) if !status.success() => {
                    warn!(cmd = %cmd, %status, "客户端已退出（非 0）——命令是否存在？")
                }
                Ok(_) => info!(cmd = %cmd, "客户端已退出"),
                Err(err) => warn!(cmd = %cmd, %err, "等待客户端失败"),
            });
        }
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
    /// 启动后自动拉起 mojia-shell（同目录下的二进制）
    pub shell: bool,
    /// DRM 预留：--nested 只是显式声明（M0 唯一后端）
    pub _nested: bool,
    /// `--drm-check`：只读自检 DRM 会话/设备/输出，然后退出（不接管屏幕）
    pub drm_check: bool,
    /// `--drm-takeover`：接管输出并做页翻转（必须跑在自己的 VT 上）
    pub drm_takeover: bool,
    /// `--drm`：用 DRM/KMS 后端起合成器（必须跑在自己的 VT 上）
    pub drm: bool,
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
            shell: false,
            _nested: false,
            drm_check: false,
            drm_takeover: false,
            drm: false,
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
                           --shell              同时拉起同目录的 mojia-shell（顶栏 + Dock）\n  \
                           --nested             使用嵌套后端（M1 唯一后端，显式声明用）\n  \
                           --drm-check          DRM 自检：会话/设备/输出（只读，不接管屏幕）\n  \
                           --drm-takeover       接管输出 + 页翻转（只在自己的 VT 上跑！）\n  \
                           --drm                用 DRM/KMS 后端起合成器（自己的 VT，暂无输入）\n  \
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
                "--shell" => parsed.shell = true,
                "--nested" => parsed._nested = true,
                "--drm-check" => parsed.drm_check = true,
                "--drm-takeover" => parsed.drm_takeover = true,
                "--drm" => parsed.drm = true,
                other => return Err(format!("未知参数: {other}").into()),
            }
        }

        Ok(parsed)
    }
}
