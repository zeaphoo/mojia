//! mojia-web —— Mojia 的浏览器（GTK4 + WebKitGTK 6.0）。
//!
//! **W1**：多标签（第一排标签页块 + 第二排工具栏）、地址栏判定、前进/后退/刷新/停止、
//! **会话恢复**、**单实例命令行转发**、**标签搜索（Ctrl+Shift+E）**、`--engine stub`。
//!
//! 设计见 `docs/21-web-browser-plan.md`；纯逻辑在 `mojia-web-core`，
//! WebKit 只在 `mojia-web-engine`（本 crate 里 `grep webkit6` 必须为空）。

mod app;
mod downloads;
mod history_db;
mod palette;
mod prompt;
mod sidebar;
mod window;

use gtk::prelude::*;
use mojia_web_core::cli::{self, CliAction, RunOptions};
use mojia_web_core::paths::Paths;

use app::AppState;

const APP_ID: &str = "org.mojia.Web";
const STYLE: &str = include_str!("style.css");

fn main() -> glib::ExitCode {
    // 自己解析参数：GApplication 会把 `--engine` 当成它的选项并报错
    let args: Vec<String> = std::env::args().skip(1).collect();
    let action = match cli::parse(&args) {
        Ok(action) => action,
        Err(err) => {
            eprintln!("mojia-web: {err}\n\n{}", cli::USAGE);
            return glib::ExitCode::FAILURE;
        }
    };

    match action {
        CliAction::Help => {
            println!("{}", cli::USAGE);
            glib::ExitCode::SUCCESS
        }
        CliAction::Version => {
            println!("mojia-web {}", env!("CARGO_PKG_VERSION"));
            glib::ExitCode::SUCCESS
        }
        CliAction::Run(opts) => run(&args, opts),
    }
}

fn run(args: &[String], opts: RunOptions) -> glib::ExitCode {
    let filter = std::env::var("MOJIA_WEB_LOG").unwrap_or_else(|_| "mojia_web=info,warn".into());
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let paths = Paths::resolve();
    let state = AppState::new(paths, opts.engine(), opts.stub_title.clone());

    // HANDLES_COMMAND_LINE：第二个 `mojia-web URL` 不开新进程，
    // 而是把命令行转发给已运行的实例（GApplication 自带的 D-Bus 机制）
    let app = gtk::Application::builder()
        .application_id(APP_ID)
        .flags(gtk::gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    // 键位由窗口里的 EventControllerKey 处理（见 window::install_keymap），
    // 不用 `set_accels_for_action`：`<Control>Tab` 会被焦点遍历吃掉。
    app.connect_startup(|_app| install_style());

    let state_for_cmdline = state.clone();
    app.connect_command_line(move |app, cmdline| {
        let argv: Vec<String> = cmdline
            .arguments()
            .iter()
            .skip(1)
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        tracing::debug!("command line: {argv:?}");

        match cli::parse(&argv) {
            Ok(CliAction::Run(opts)) => state_for_cmdline.start(app, &opts),
            Ok(CliAction::Help) => println!("{}", cli::USAGE),
            Ok(CliAction::Version) => println!("mojia-web {}", env!("CARGO_PKG_VERSION")),
            Err(err) => {
                eprintln!("mojia-web: {err}");
                cmdline.set_exit_code(glib::ExitCode::FAILURE);
                return glib::ExitCode::FAILURE;
            }
        }
        glib::ExitCode::SUCCESS
    });

    // 把自己的参数交给 GApplication（首个实例直接跑，之后的实例会转发 argv）
    let mut argv: Vec<String> = vec!["mojia-web".to_string()];
    argv.extend(args.iter().cloned());
    app.run_with_args(&argv.iter().map(String::as_str).collect::<Vec<_>>())
}

fn install_style() {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(STYLE);
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}
