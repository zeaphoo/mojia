//! mojia-settings —— Mojia 的**设置中心**。
//!
//! 命名与边界见 [docs/22-settings-plan.md](../../docs/22-settings-plan.md)：
//! 用户可见叫「设置」，crate 叫 `mojia-settings`；它是 Shell 的"慢速面"，
//! 高频开关留在 Shell 的 Quick Settings 里。
//!
//! 命令行：
//!
//! ```text
//! mojia-settings                          # 打开设置
//! mojia-settings --pane=appearance        # 直接跳到某个面板
//! mojia-settings --pane=appearance --highlight=color-scheme
//! mojia-settings --screenshot=/tmp/a.png  # 无头截图（Xvfb 里也能跑）
//! mojia-settings --list-panes             # 给脚本/文档用
//! ```

mod panes;
mod store;
mod widget;
mod window;

use std::{cell::RefCell, path::PathBuf, rc::Rc, time::Duration};

use gtk::prelude::*;

/// 手写 CSS（沿用仓库的决定：不引 libadwaita，见 docs/19 §2）。
pub const STYLE: &str = include_str!("style.css");

/// 一次启动/激活的参数。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Launch {
    pub pane: Option<String>,
    pub highlight: Option<String>,
    pub screenshot: Option<PathBuf>,
    /// 窗口尺寸（`--size 980x1000`）：小屏内容易用；也能让截图回归拍到长页面
    pub size: Option<(i32, i32)>,
}

#[derive(Default)]
struct AppState {
    /// 命令行 → 激活之间的信箱（第二实例也走这里）
    queue: RefCell<Vec<Launch>>,
    window: RefCell<Option<Rc<window::Window>>>,
}

fn main() -> glib::ExitCode {
    let filter =
        std::env::var("MOJIA_DEBUG").unwrap_or_else(|_| "mojia_settings=info,warn".into());
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let args: Vec<String> = std::env::args().skip(1).collect();

    if args.iter().any(|arg| arg == "--list-panes") {
        // 第三列：ready / planned:<里程碑>（脚本据此判断能不能跳）
        for pane in mojia_settings_core::panes::panes() {
            let status = match pane.status {
                mojia_settings_core::panes::PaneStatus::Ready => "ready".to_string(),
                mojia_settings_core::panes::PaneStatus::Planned(milestone) => {
                    format!("planned:{milestone}")
                }
            };
            println!("{}\t{}\t{}", pane.id, pane.title_zh, status);
        }
        return glib::ExitCode::SUCCESS;
    }
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print_help();
        return glib::ExitCode::SUCCESS;
    }
    // 无界面的写入口：CI 和脚本用它验证"校验 → 写 dconf → 读回"这条链，
    // 不用去点 UI（docs/22 §9）。
    if let Some(spec) = args.iter().find_map(|arg| arg.strip_prefix("--set=")) {
        return set_key(spec);
    }

    let program = std::env::args().next().unwrap_or_else(|| "mojia-settings".into());
    let mut argv = vec![program];
    argv.extend(args);

    let app = gtk::Application::builder()
        .application_id("org.mojia.Settings")
        // 单实例 + 允许 --pane 之类的自有参数（GApplication 不解析，交给我们）
        .flags(gtk::gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();

    let state = Rc::new(AppState::default());

    {
        let state = state.clone();
        app.connect_command_line(move |app, command_line| {
            let args: Vec<String> = command_line
                .arguments()
                .into_iter()
                .skip(1)
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect();
            state.queue.borrow_mut().push(parse_args(&args));
            app.activate();
            glib::ExitCode::SUCCESS
        });
    }

    {
        let state = state.clone();
        app.connect_activate(move |app| activate(app, &state));
    }

    app.run_with_args(&argv)
}

fn activate(app: &gtk::Application, state: &Rc<AppState>) {
    let launch = state.queue.borrow_mut().pop().unwrap_or_default();

    let existing = state.window.borrow().clone();
    let win = match existing {
        Some(win) => win,
        None => {
            let store = Rc::new(store::GioStore::new());
            let win = window::Window::build(app, store);
            *state.window.borrow_mut() = Some(win.clone());
            win
        }
    };

    win.apply(&launch);

    if let Some(path) = launch.screenshot.clone() {
        let app = app.clone();
        let win = win.clone();
        // 等一帧布局：Xvfb 里第一次分配尺寸比真实会话慢一点
        glib::timeout_add_local_once(Duration::from_millis(900), move || {
            match win.capture(&path) {
                Ok(()) => println!("已截图：{}", path.display()),
                Err(err) => eprintln!("截图失败：{err}"),
            }
            app.quit();
        });
    }
}

/// `--set=<键 ID>=<值>`：写一个键并读回确认。
fn set_key(spec: &str) -> glib::ExitCode {
    let Some((id, raw)) = spec.split_once('=') else {
        eprintln!("--set 需要 <键 ID>=<值>，例如 --set=datetime.clock-show-seconds=true");
        return glib::ExitCode::FAILURE;
    };
    let Some(key) = mojia_settings_core::catalog::find(id) else {
        eprintln!("没有这个键：{id}（用 --list-panes 只能看面板；键 ID 见 docs/22 或 catalog.rs）");
        return glib::ExitCode::FAILURE;
    };

    let value = match parse_value(&key.value, raw) {
        Ok(value) => value,
        Err(err) => {
            eprintln!("{err}");
            return glib::ExitCode::FAILURE;
        }
    };

    let store = store::GioStore::new();
    if let Err(err) = store.set(key, &value) {
        eprintln!("{err}");
        return glib::ExitCode::FAILURE;
    }
    store.sync();
    println!("{}", key.gsettings_command(&value));

    match store.get(key) {
        Some(read) if read == value => {
            println!("ok: {} = {}", key.id, describe(&read));
            glib::ExitCode::SUCCESS
        }
        Some(read) => {
            eprintln!("写入后读回不一致：{} = {}", key.id, describe(&read));
            glib::ExitCode::FAILURE
        }
        None => {
            eprintln!("写入后读不回来：{}", key.id);
            glib::ExitCode::FAILURE
        }
    }
}

fn parse_value(
    value_type: &mojia_settings_core::ValueType,
    raw: &str,
) -> Result<mojia_settings_core::Value, String> {
    use mojia_settings_core::{Value, ValueType};
    match value_type {
        ValueType::Bool => match raw.trim() {
            "true" | "on" | "1" | "yes" => Ok(Value::Bool(true)),
            "false" | "off" | "0" | "no" => Ok(Value::Bool(false)),
            other => Err(format!("要 true/false，拿到 {other}")),
        },
        ValueType::Int { .. } => raw
            .trim()
            .parse::<i32>()
            .map(Value::Int)
            .map_err(|_| format!("要整数，拿到 {raw}")),
        ValueType::Double { .. } => raw
            .trim()
            .parse::<f64>()
            .map(Value::Double)
            .map_err(|_| format!("要小数，拿到 {raw}")),
        ValueType::StrList => Ok(Value::StrList(
            raw.split(',').map(|item| item.trim().to_string()).filter(|item| !item.is_empty()).collect(),
        )),
        ValueType::Enum(_) | ValueType::Str | ValueType::Font => Ok(Value::Str(raw.to_string())),
    }
}

fn describe(value: &mojia_settings_core::Value) -> String {
    use mojia_settings_core::Value;
    match value {
        Value::Bool(v) => v.to_string(),
        Value::Int(v) => v.to_string(),
        Value::Double(v) => v.to_string(),
        Value::Str(v) => format!("'{v}'"),
        Value::StrList(v) => format!("[{}]", v.join(", ")),
    }
}

fn parse_args(args: &[String]) -> Launch {
    let mut launch = Launch::default();
    let mut iter = args.iter();

    while let Some(arg) = iter.next() {
        let (name, inline) = match arg.split_once('=') {
            Some((name, value)) => (name, Some(value.to_string())),
            None => (arg.as_str(), None),
        };
        let take_value = |iter: &mut std::slice::Iter<'_, String>, inline: &Option<String>| {
            inline.clone().or_else(|| iter.next().cloned()).unwrap_or_default()
        };

        match name {
            "--pane" | "-p" => launch.pane = Some(take_value(&mut iter, &inline)),
            "--highlight" | "-H" => launch.highlight = Some(take_value(&mut iter, &inline)),
            "--screenshot" | "-s" => {
                let value = take_value(&mut iter, &inline);
                if !value.is_empty() {
                    launch.screenshot = Some(PathBuf::from(value));
                }
            }
            "--size" => {
                let value = take_value(&mut iter, &inline);
                launch.size = parse_size(&value);
            }
            _ => {
                // 未知参数不致命：GApplication 可能塞进来别的（例如 activation token）
                tracing::debug!(arg = %arg, "忽略未知参数");
            }
        }
    }

    launch
}

/// `980x1000` → Some((980, 1000))
fn parse_size(value: &str) -> Option<(i32, i32)> {
    let (width, height) = value.split_once(['x', 'X'])?;
    let width = width.trim().parse::<i32>().ok()?;
    let height = height.trim().parse::<i32>().ok()?;
    (width >= 480 && height >= 360).then_some((width, height))
}

fn print_help() {
    println!(
        "\
mojia-settings —— Mojia 设置中心

用法：
  mojia-settings [选项]

选项：
  -p, --pane <ID>          直接打开某个面板（用 --list-panes 看 ID）
  -H, --highlight <键 ID>  跳到某个设置项并高亮，例如 appearance.color-scheme
  -s, --screenshot <路径>  渲染完成后截图并退出（无头 CI 用）
      --size <宽x高>       窗口尺寸，例如 980x1000（截图长页面时有用）
      --set <键>=<值>      不开窗口直接写一个键，写后读回确认（脚本/CI 用）
      --list-panes         列出所有面板 ID
  -h, --help               显示本帮助

示例：
  mojia-settings --pane=appearance --highlight=appearance.color-scheme
  xvfb-run -a mojia-settings --pane=about --screenshot=/tmp/about.png
  mojia-settings --set=datetime.clock-show-seconds=true"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(raw: &[&str]) -> Vec<String> {
        raw.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_long_options_with_equals() {
        let launch = parse_args(&args(&["--pane=appearance", "--highlight=appearance.color-scheme"]));
        assert_eq!(launch.pane.as_deref(), Some("appearance"));
        assert_eq!(launch.highlight.as_deref(), Some("appearance.color-scheme"));
        assert!(launch.screenshot.is_none());
    }

    #[test]
    fn parses_short_options_with_space() {
        let launch = parse_args(&args(&["-p", "datetime", "-s", "/tmp/a.png"]));
        assert_eq!(launch.pane.as_deref(), Some("datetime"));
        assert_eq!(launch.screenshot.as_deref(), Some(std::path::Path::new("/tmp/a.png")));
    }

    #[test]
    fn ignores_unknown_options() {
        let launch = parse_args(&args(&["--activation-token", "abc", "--pane=about"]));
        assert_eq!(launch.pane.as_deref(), Some("about"));
    }

    #[test]
    fn parses_window_size() {
        assert_eq!(parse_size("980x1000"), Some((980, 1000)));
        assert_eq!(parse_size(" 1200X900 "), Some((1200, 900)));
        assert_eq!(parse_size("10x10"), None, "太小应当拒绝");
        assert_eq!(parse_size("nonsense"), None);
    }

    #[test]
    fn size_reaches_launch() {
        let launch = parse_args(&args(&["--size=1000x1200"]));
        assert_eq!(launch.size, Some((1000, 1200)));
    }

    #[test]
    fn missing_value_does_not_panic() {
        let launch = parse_args(&args(&["--pane"]));
        assert_eq!(launch.pane.as_deref(), Some(""));
    }
}
