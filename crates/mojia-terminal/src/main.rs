//! mojia-terminal —— Mojia 的终端（GTK4 + VTE 4）。
//!
//! **T1**：多标签（标签条在 headerbar 里）、GAction、快捷键、菜单。
//! 搜索 / 链接 / 配置文件在 T2–T3，单实例命令行在 T4。
//!
//! 设计见 `docs/19-terminal-plan.md`；纯逻辑在 `mojia-terminal-core`。

mod menu;
mod prefs;
mod search;
mod state;
mod term;
mod window;

use std::rc::Rc;

use gtk::prelude::*;
use mojia_terminal_core::cli::{self, CliAction, OpenMode, RunOptions};
use state::AppState;

const APP_ID: &str = "org.mojia.Terminal";
const STYLE: &str = include_str!("style.css");

fn main() -> glib::ExitCode {
    // 跳过 argv[0]：我们自己解析（GApplication 只拿到程序名，
    // 否则它会把 `-e` / `--` 当成自己的选项并报错）
    let args: Vec<String> = std::env::args().skip(1).collect();

    let action = match cli::parse(&args) {
        Ok(action) => action,
        Err(err) => {
            eprintln!("mojia-terminal: {err}\n\n{}", cli::USAGE);
            return glib::ExitCode::FAILURE;
        }
    };

    match action {
        CliAction::Help => {
            println!("{}", cli::USAGE);
            glib::ExitCode::SUCCESS
        }
        CliAction::Version => {
            println!("mojia-terminal {}", env!("CARGO_PKG_VERSION"));
            glib::ExitCode::SUCCESS
        }
        CliAction::Run(opts) => run(opts),
    }
}

fn run(opts: RunOptions) -> glib::ExitCode {
    let filter =
        std::env::var("MOJIA_TERMINAL_LOG").unwrap_or_else(|_| "mojia_terminal=info,warn".into());
    tracing_subscriber::fmt().with_env_filter(filter).init();

    if opts.mode == OpenMode::Tab {
        // T4 才会把请求转给已在跑的实例；现在退化成开新窗口
        tracing::info!("--tab 暂等价于开新窗口（单实例命令行在 T4）");
    }

    // 配置：不存在就写模板；坏文件不覆盖，退回默认值
    let (state, warnings) = AppState::load();
    for warning in &warnings {
        tracing::warn!("{warning}");
    }

    let app = gtk::Application::builder().application_id(APP_ID).build();
    app.connect_startup(|_app| install_style());

    let opts = Rc::new(opts);
    app.connect_activate(move |app| open_window(app, &opts, state.clone()));

    app.run_with_args(&["mojia-terminal"])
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

fn open_window(app: &gtk::Application, opts: &RunOptions, state: state::SharedState) {
    // 让 GTK 内置主题跟着我们的深浅色走，菜单/popover 才不会白底白字
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_application_prefer_dark_theme(state.is_dark());
    }

    let term_window = window::TermWindow::new(app, state);
    term_window.open_tab(opts, true);

    // 验收用：`MOJIA_TERMINAL_TABS=3` 一次开 3 个标签（只有第一个跑 -e 的命令）
    if let Ok(count) = std::env::var("MOJIA_TERMINAL_TABS") {
        if let Ok(count) = count.parse::<usize>() {
            for _ in 1..count {
                let opts = RunOptions::default();
                term_window.open_tab(&opts, false);
            }
        }
    }

    if opts.fullscreen {
        term_window.window.fullscreen();
    } else if opts.maximize {
        term_window.window.maximize();
    }
    term_window.window.present();
}
