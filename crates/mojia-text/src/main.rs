//! mojia-text —— Mojia 的文本编辑器（GTK4 + GtkSourceView 5）。
//!
//! T0 范围（`docs/26` §12）：依赖打通 + 打开一个文本文件 + 一个**能看懂**的
//! hex 只读预览。真正的虚拟化 hex 列表（`GtkListView` + `ListModel`）是 T3，
//! 多标签 / 查找替换 / 编码菜单是 T1–T2。
//!
//! 判断与算术一律在 `mojia-text-core`，这里只做窗口和渲染。

mod encoding_ffi;
mod hex_model;
mod page;
mod selfcheck;
mod window;

use std::path::PathBuf;

use gtk::prelude::*;

const APP_ID: &str = "org.mojia.Text";
const STYLE: &str = include_str!("style.css");

const USAGE: &str = "\
mojia-text —— Mojia 的文本编辑器

用法:
    mojia-text [选项] [文件]

选项:
    --hex          强制以十六进制（只读）打开
    --self-check   跑一遍保存/未保存标记/外部修改检测的自检后退出
    -h, --help     显示本帮助
    -V, --version  显示版本
    --             之后的参数都当路径

快捷键:
    Ctrl+T 新建标签     Ctrl+O 打开          Ctrl+S 保存
    Ctrl+Shift+S 另存为  Ctrl+W 关闭标签      Ctrl+Q 退出
    Ctrl+F 查找          Ctrl+H 查找并替换    Ctrl+G / Shift+Ctrl+G 下一个 / 上一个
    F5 重新载入（不在编码菜单里时最方便）

说明:
    不放参数就开一个空标签。判定「文本 / 二进制」的规则见 docs/26 §6.4；
    二进制文件以只读 hex 视图打开。";

/// 命令行解析结果。
#[derive(Debug, Default, Clone)]
pub struct Options {
    pub path: Option<PathBuf>,
    pub force_hex: bool,
    /// `--self-check`：跑一遍数据安全自检然后退出（CI / Xvfb 用）
    pub self_check: bool,
}

enum Parsed {
    Run(Options),
    Help,
    Version,
}

fn main() -> glib::ExitCode {
    // 自己解析 argv：GtkApplication 只想要程序名，否则会把路径当成它自己的参数
    let args: Vec<String> = std::env::args().skip(1).collect();
    let parsed = match parse_args(&args) {
        Ok(parsed) => parsed,
        Err(message) => {
            eprintln!("mojia-text: {message}\n\n{USAGE}");
            return glib::ExitCode::FAILURE;
        }
    };

    let options = match parsed {
        Parsed::Help => {
            println!("{USAGE}");
            return glib::ExitCode::SUCCESS;
        }
        Parsed::Version => {
            println!("mojia-text {}", env!("CARGO_PKG_VERSION"));
            return glib::ExitCode::SUCCESS;
        }
        Parsed::Run(options) => options,
    };

    let filter = std::env::var("MOJIA_TEXT_LOG").unwrap_or_else(|_| "mojia_text=info,warn".into());
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let app = gtk::Application::builder().application_id(APP_ID).build();
    app.connect_startup(|_| install_style());
    app.connect_activate(move |app| {
        if options.self_check {
            selfcheck::run(app);
        } else {
            window::Window::open(app, options.clone());
        }
    });
    app.run_with_args(&["mojia-text"])
}

fn parse_args(args: &[String]) -> Result<Parsed, String> {
    let mut options = Options::default();
    let mut positional_only = false;

    for arg in args {
        if !positional_only {
            match arg.as_str() {
                "-h" | "--help" => return Ok(Parsed::Help),
                "-V" | "--version" => return Ok(Parsed::Version),
                "--hex" => {
                    options.force_hex = true;
                    continue;
                }
                "--self-check" => {
                    options.self_check = true;
                    continue;
                }
                "--" => {
                    positional_only = true;
                    continue;
                }
                other if other.starts_with('-') && other != "-" => {
                    return Err(format!("不认识的选项：{other}"));
                }
                _ => {}
            }
        }
        if options.path.is_some() {
            return Err("一次只能打开一个文件（多标签排在 T1）".into());
        }
        options.path = Some(PathBuf::from(arg));
    }
    Ok(Parsed::Run(options))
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
