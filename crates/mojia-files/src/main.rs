//! mojia-files —— Mojia 的文件管理器（GTK4）。
//!
//! **F0**：只读浏览（四态视图栈 + 双列视图里的列表视图 + 导航历史 + 侧栏 + 双击打开）。
//! 文件系统语义全在 `mojia-files-core`（gio 只在那里，见 `docs/20` §4.1/§4.6）。
//!
//! 用法：
//!
//! ```text
//! mojia-files [目录或文件]      # 不带参数时打开主目录
//! ```

mod clipboard;
mod dialogs;
mod filter;
mod menus;
mod model;
mod queue;
mod sidebar;
mod sorter;
mod tab;
mod views;
mod window;

use gtk::prelude::*;
use mojia_files_core::location::{resolve_argument, Location};

const APP_ID: &str = "org.mojia.Files";
const STYLE: &str = include_str!("style.css");

const USAGE: &str = "\
用法：mojia-files [选项] [目录或文件]

选项：
  --select FILE    打开 FILE 所在的目录并选中它（供 FileManager1 / 桌面集成调用）
  -h, --help       显示这段帮助
  -v, --version    显示版本
";

fn main() -> glib::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        print!("{USAGE}");
        return glib::ExitCode::SUCCESS;
    }
    if args.iter().any(|arg| arg == "-v" || arg == "--version") {
        println!("mojia-files {}", env!("CARGO_PKG_VERSION"));
        return glib::ExitCode::SUCCESS;
    }
    // `--select FILE`：打开父目录并选中；其余位置参数按目录（或文件的父目录）处理。
    let select = args.iter().any(|arg| arg == "--select");
    let mut start_select: Option<String> = None;
    let positional = if select {
        let file = args
            .iter()
            .skip_while(|arg| *arg != "--select")
            .nth(1)
            .cloned();
        start_select = file
            .as_deref()
            .and_then(mojia_files_core::location::uri_from_path);
        file.and_then(|path| resolve_argument(&path).ok())
    } else {
        args.iter()
            .find(|arg| !arg.starts_with('-'))
            .and_then(|arg| resolve_argument(arg).ok())
    };
    let initial = positional.unwrap_or_else(Location::home);

    tracing_subscriber::fmt()
        .with_env_filter(
            std::env::var("MOJIA_FILES_LOG").unwrap_or_else(|_| "mojia_files=info,warn".into()),
        )
        .init();

    // 后台预热 MIME 数据库：首批行不必等它（见 core::warm_up 的注释）。
    mojia_files_core::warm_up();

    // FileManager1 的请求从 D-Bus 线程来，转进主循环处理。
    let (requests_sender, requests_receiver) = async_channel::unbounded();
    if std::env::var("MOJIA_FILES_NO_DBUS").is_err() {
        mojia_files_core::integration::filemanager1::serve(requests_sender);
    }

    let app = gtk::Application::builder().application_id(APP_ID).build();
    app.connect_startup(|_| load_style());
    app.connect_activate(move |app| {
        // GApplication 默认单实例：第二次启动会激活已有进程的这个回调。
        if let Some(existing) = app.active_window().and_downcast::<gtk::ApplicationWindow>() {
            existing.present();
            return;
        }
        let editor = window::Window::new(app, initial.clone());
        editor.present();
        if let Some(uri) = start_select.clone() {
            editor.show_files(vec![uri], true);
        }

        // D-Bus 请求：一直等在主循环里。
        let weak = std::rc::Rc::downgrade(&editor);
        let receiver = requests_receiver.clone();
        glib::spawn_future_local(async move {
            while let Ok(request) = receiver.recv().await {
                let Some(editor) = weak.upgrade() else { return };
                editor.show_files(request.uris, request.select);
            }
        });
    });
    app.run_with_args::<&str>(&[])
}

/// 加载内置样式。
fn load_style() {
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
