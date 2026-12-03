//! mojia-session —— 会话入口。
//!
//! 它负责三件在"直接跑 compositor"时做不到的事：
//!
//! 1. **决定 Wayland socket 名**并把它写进环境。这样会话里后续通过 D-Bus
//!    激活的应用（portal、通知、桌面文件启动的应用）也能连上我们。
//! 2. **把环境导入 systemd user manager 与 D-Bus 激活环境**
//!    （`dbus-update-activation-environment` / `systemctl --user import-environment`），
//!    否则 GApplication / portal 起来的进程会看不到 WAYLAND_DISPLAY。
//! 3. **组件生命周期**：起 compositor（带 Shell），等它退出后清理，必要时注销会话。
//!
//! 目前 compositor 只有 nested 后端，所以本程序也先只跑 nested；
//! DRM 后端落地后加一个 `--drm` 分支（结构已经留好）。

use std::{
    env,
    error::Error,
    process::{Child, Command, Stdio},
    thread,
    time::Duration,
};

mod ime;
mod user_env;

use tracing::{info, warn};

fn main() -> Result<(), Box<dyn Error>> {
    let filter = env::var("MOJIA_DEBUG").unwrap_or_else(|_| "mojia_session=info,warn".into());
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let args = Args::parse(env::args().skip(1))?;

    if args.drm {
        eprintln!("mojia-session: DRM 后端还没实现（nested 已经可用）。见 docs/04 的 M4 计划。");
        std::process::exit(2);
    }

    let socket = args.socket.clone();
    // 关键：先记下宿主的 WAYLAND_DISPLAY。
    // nested 模式下合成器自己是个 Wayland 客户端，它必须连**宿主**；
    // 我们等下会把会话环境里的 WAYLAND_DISPLAY 覆盖成自己的 socket 名。
    let host_wayland = env::var("WAYLAND_DISPLAY").ok();

    setup_environment(&socket);

    // 会话级环境：语言/时区（org.mojia.session）+ 光标大小（org.gnome.desktop.interface）。
    // 必须在起合成器之前，否则 Shell 里的时钟不会用新时区、光标不会是新的尺寸。
    let user_env = user_env::load();
    for (key, value) in &user_env {
        set(key, value);
    }
    if user_env.is_empty() {
        info!("会话环境：跟随系统（未设置 LANG/TZ/XCURSOR_SIZE 覆盖）");
    }

    if args.nested {
        // nested 开发会话跑在别人的桌面上：**不要**把 WAYLAND_DISPLAY 导入
        // D-Bus/systemd 激活环境。否则宿主里的 D-Bus 服务会被激活并反复尝试连接
        // 我们这个临时 compositor（实测每秒一次重连），既不干净也没意义。
        info!("nested 模式：跳过 D-Bus/systemd 环境导入（避免影响宿主会话）");
    } else {
        import_activation_environment(&socket, &user_env);
    }

    let compositor = resolve_compositor(&args.compositor);
    let mut command = Command::new(&compositor);
    command
        .arg("--socket")
        .arg(&socket)
        .arg("--nested")
        .stdin(Stdio::null());
    if args.shell {
        command.arg("--shell");
    }
    if let Some(mod_key) = &args.mod_key {
        command.arg("--mod-key").arg(mod_key);
    }

    // 合成器不继承会话的 WAYLAND_DISPLAY（那会让 winit 连到自己还没建好的 socket）
    match &host_wayland {
        Some(host) => {
            command.env("WAYLAND_DISPLAY", host);
        }
        None => {
            command.env_remove("WAYLAND_DISPLAY");
        }
    }
    command.env_remove("GDK_BACKEND");
    for extra in &args.commands {
        command.arg("--command").arg(extra);
    }

    info!(compositor = %compositor.display(), %socket, "启动合成器");
    let mut child = command.spawn().map_err(|err| {
        format!(
            "启动 {} 失败：{err}（先 cargo build 或加 --compositor <路径>）",
            compositor.display()
        )
    })?;

    // 输入法与合成器的关系：合成器先起，等它的 socket 就绪再拉前端。
    let ime_children = if args.no_ime {
        info!("--no-ime：不拉起输入法");
        Vec::new()
    } else {
        ime::wait_for_socket(&socket, std::time::Duration::from_secs(5));
        let enabled = ime::enabled_engines();
        info!(?enabled, "输入法清单");
        ime::spawn_all(args.ime.as_deref(), &enabled)
    };

    watch_and_exit(&mut child, &args);

    for (engine, mut child) in ime_children {
        info!(engine, "停止输入法");
        let _ = child.kill();
    }

    Ok(())
}

/// 找合成器：先看本程序旁边的兄弟二进制（`cargo build` 出来的布局），
/// 再交给 PATH。
fn resolve_compositor(name: &str) -> std::path::PathBuf {
    use std::path::{Path, PathBuf};

    if Path::new(name).components().count() > 1 {
        return PathBuf::from(name);
    }
    if let Ok(exe) = std::env::current_exe() {
        let sibling = exe.with_file_name(name);
        if sibling.exists() {
            return sibling;
        }
    }
    PathBuf::from(name)
}

/// 等 compositor 退出；期间给 SIGTERM/SIGINT 留出反应时间
fn watch_and_exit(child: &mut Child, args: &Args) {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                info!(%status, "合成器已退出");
                break;
            }
            Ok(None) => thread::sleep(Duration::from_millis(200)),
            Err(err) => {
                warn!(%err, "等待合成器失败");
                break;
            }
        }
    }

    // nested 模式不影响宿主会话；真实会话要主动注销
    if !args.nested && !args.keep_session {
        if let Ok(session_id) = env::var("XDG_SESSION_ID") {
            info!(%session_id, "注销会话");
            let _ = Command::new("loginctl")
                .args(["terminate-session", &session_id])
                .status();
        }
    }
}

/// 设置会话级环境变量
fn setup_environment(socket: &str) {
    // `mojia:GNOME` 里的 `:GNOME` 很重要：很多应用靠它判断"是不是 GNOME 系"
    // 来决定用哪套 adwaita / 文件选择器 / 快捷键行为。
    set("XDG_CURRENT_DESKTOP", "mojia:GNOME");
    set("XDG_SESSION_DESKTOP", "mojia");
    set("DESKTOP_SESSION", "mojia");
    set("XDG_SESSION_TYPE", "wayland");
    set("WAYLAND_DISPLAY", socket);
    set("MOJIA_SESSION", "1");
    // 让 GTK 应用优先走 Wayland
    if env::var("GDK_BACKEND").is_err() {
        set("GDK_BACKEND", "wayland");
    }
}

fn set(key: &str, value: &str) {
    env::set_var(key, value);
    info!(%key, %value, "会话环境");
}

/// 把关键变量导入 D-Bus 激活环境与 systemd user manager
fn import_activation_environment(socket: &str, user_env: &[(&'static str, String)]) {
    let mut vars = vec![
        "WAYLAND_DISPLAY",
        "XDG_CURRENT_DESKTOP",
        "XDG_SESSION_DESKTOP",
        "XDG_SESSION_TYPE",
        "DESKTOP_SESSION",
        "GDK_BACKEND",
    ];
    // 只导入真的设了的：没设的变量要留给宿主/系统默认
    vars.extend(user_env.iter().map(|(key, _)| *key));

    // D-Bus 激活环境：portal / 通知 / GApplication 全靠它
    let result = Command::new("dbus-update-activation-environment")
        .args(["--systemd"])
        .args(&vars)
        .status();
    match result {
        Ok(status) if status.success() => info!("已导入 D-Bus 激活环境"),
        Ok(status) => warn!(%status, "dbus-update-activation-environment 返回失败"),
        Err(err) => warn!(%err, "没有 dbus-update-activation-environment，跳过"),
    }

    // systemd user manager（有 systemd 才需要）
    let result = Command::new("systemctl")
        .args(["--user", "import-environment"])
        .args(&vars)
        .status();
    match result {
        Ok(status) if status.success() => info!("已导入 systemd user 环境"),
        Ok(_) => {}
        Err(err) => warn!(%err, "systemctl --user import-environment 不可用"),
    }

    info!(%socket, "会话环境就绪");
}

struct Args {
    socket: String,
    compositor: String,
    shell: bool,
    nested: bool,
    drm: bool,
    keep_session: bool,
    mod_key: Option<String>,
    commands: Vec<String>,
    /// `--no-ime`：不拉起输入法
    no_ime: bool,
    /// `--ime <路径>`：调试时覆盖输入法可执行文件
    ime: Option<String>,
}

impl Args {
    fn parse(mut args: impl Iterator<Item = String>) -> Result<Self, Box<dyn Error>> {
        let mut parsed = Args {
            socket: "mojia-0".into(),
            compositor: "mojia-comp".into(),
            shell: true,
            nested: true,
            drm: false,
            keep_session: false,
            mod_key: env::var("MOJIA_MOD_KEY").ok(),
            commands: Vec::new(),
            no_ime: false,
            ime: None,
        };

        while let Some(arg) = args.next() {
            match arg.as_str() {
                "-h" | "--help" => {
                    println!(
                        "mojia-session —— Mojia 的会话入口\n\n\
                         用法: mojia-session [选项] [-- 追加给合成器的参数]\n\n\
                         选项:\n  \
                           --socket <名字>        Wayland socket 名（默认 mojia-0）\n  \
                           --compositor <路径>    合成器可执行文件（默认 mojia-comp）\n  \
                           --no-shell             不启动 Shell\n  \
                           --mod-key <键>         快捷键修饰键（nested 跑在 GNOME 里时用 ctrl）\n  \
                           --command <命令>       额外拉起的客户端，可重复\n  \
                           --drm                  用 DRM 后端跑真实会话（尚未实现）\n  \
                           --nested               显式声明 nested 模式（默认）\n  \
                           --keep-session         退出时不要注销会话\n  \
                           --no-ime               不拉起 Wayland 输入法\n  \
                           --ime <路径>           指定输入法可执行文件\n  \
                           -h, --help             显示帮助"
                    );
                    std::process::exit(0);
                }
                "--socket" => parsed.socket = args.next().ok_or("--socket 需要参数")?,
                "--compositor" => parsed.compositor = args.next().ok_or("--compositor 需要参数")?,
                "--no-shell" => parsed.shell = false,
                "--mod-key" => parsed.mod_key = Some(args.next().ok_or("--mod-key 需要参数")?),
                "--command" => parsed.commands.push(args.next().ok_or("--command 需要参数")?),
                "--drm" => {
                    parsed.drm = true;
                    parsed.nested = false;
                }
                "--nested" => parsed.nested = true,
                "--keep-session" => parsed.keep_session = true,
                "--no-ime" => parsed.no_ime = true,
                "--ime" => parsed.ime = Some(args.next().ok_or("--ime 需要参数")?),
                other => return Err(format!("未知参数: {other}").into()),
            }
        }

        Ok(parsed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Args, Box<dyn Error>> {
        Args::parse(args.iter().map(|arg| arg.to_string()))
    }

    #[test]
    fn default_session_launches_ime() {
        let args = parse(&[]).expect("默认参数应合法");
        assert!(!args.no_ime);
        assert!(args.ime.is_none());
        assert!(args.shell);
        assert!(args.nested, "nested 是默认（真实会话要显式 --drm）");
    }

    #[test]
    fn ime_flags_are_parsed() {
        let args = parse(&["--no-ime"]).expect("--no-ime");
        assert!(args.no_ime);
        let args = parse(&["--ime", "/tmp/fake-ime"]).expect("--ime");
        assert_eq!(args.ime.as_deref(), Some("/tmp/fake-ime"));
    }

    #[test]
    fn unknown_option_is_rejected() {
        assert!(parse(&["--bogus"]).is_err(), "拼错的选项应该报错，而不是被忽略");
    }
}
