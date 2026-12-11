//! mojia-viewer —— Mojia 的图片查看器（GTK4）。
//!
//! **V0**：窗口 + headerbar + 解码 + "适应窗口"显示 + 上一张/下一张 + 拖放 + 单实例。
//! 方案与里程碑见 `docs/24-image-viewer-plan.md`；解码/几何/导出决策全在
//! `mojia-image-core`（本 crate 不做像素运算，也不决定存到哪）。
//!
//! 用法：
//!
//! ```text
//! mojia-viewer 图片…            # 也可以给目录（打开里面第一张）
//! mojia-viewer --annotate 图片  # V0 等价于普通打开（标注在 V3 落地）
//! ```
//!
//! 验证开关（`docs/24` §13 的四个"验证型实验"，与 `MOJIA_VIRTUAL_OUTPUT` 同一套路）：
//!
//! ```text
//! cargo run -p mojia-viewer -- --experiment selfcheck|canvas-perf|cairo-filter|frame-render|marks-render|redact-export
//! sh scripts/viewer-check.sh all              # 一条命令跑完全部检查
//! ```

mod artwork;
mod canvas;
mod experiment;
mod export;
mod filmstrip;
mod loader;
mod markbar;
mod surface;
mod window;

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;

const APP_ID: &str = "org.mojia.Viewer";
const STYLE: &str = include_str!("style.css");

const USAGE: &str = "\
用法：mojia-viewer [选项] [图片或目录]…

选项：
  --annotate FILE   打开后直接进入标注模式
  --experiment NAME 跑一个验证型实验（selfcheck/canvas-perf/cairo-filter/frame-render/marks-render/redact-export/bounds/pan/premul/decode-diff:<图>）
  -h, --help        显示这段帮助
  -v, --version     显示版本

翻页：← → / PageUp PageDown / 空格，Home End 跳到首尾。
";

fn main() -> glib::ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.iter().any(|arg| arg == "-h" || arg == "--help") {
        print!("{USAGE}");
        return glib::ExitCode::SUCCESS;
    }
    if argv.iter().any(|arg| arg == "-v" || arg == "--version") {
        println!("mojia-viewer {}", env!("CARGO_PKG_VERSION"));
        return glib::ExitCode::SUCCESS;
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            std::env::var("MOJIA_VIEWER_LOG").unwrap_or_else(|_| "mojia_viewer=info,warn".into()),
        )
        .init();

    // 位置参数（`--annotate X` 里的 X 也算）：GApplication 会把它们作为 `open` 送进来
    let mut files: Vec<String> = Vec::new();
    let mut pending_annotate = false;
    let mut iter = argv.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--annotate" => pending_annotate = true,
            "--experiment" => {
                if let Some(name) = iter.next() {
                    experiment::set_requested(name);
                }
            }
            other if other.starts_with("--experiment=") => {
                experiment::set_requested(&other["--experiment=".len()..]);
            }
            other if !other.starts_with('-') => files.push(other.to_string()),
            other => {
                eprintln!("未知选项：{other}（--help 看用法）");
                return glib::ExitCode::FAILURE;
            }
        }
    }
    // `--annotate`：打开后直接进标注模式（V5 会接到 Shell 截图的"标注"按钮上）
    let start_annotating = pending_annotate;

    // 实验用**独立的 app id**：否则 GApplication 的单实例会把实验进程转发给
    // 正在运行的查看器，`activate` 根本不会发生 —— 现象是"跑了什么都没输出"。
    let app_id = if experiment::requested().is_some() {
        "org.mojia.Viewer.Experiment"
    } else {
        APP_ID
    };
    let app = gtk::Application::builder()
        .application_id(app_id)
        .flags(gtk::gio::ApplicationFlags::HANDLES_OPEN)
        .build();
    app.connect_startup(|_| load_style());

    // 强引用纪律：`Window` 里只放 `WeakRef`/`Weak`（见 window.rs 的注释），
    // 所以必须有人**持有** `Rc<Window>` —— 否则 `connect_open` 一返回它就掉了，
    // 解码线程回的主循环里 `weak.upgrade()` 全变 None（V0 真踩过一次：窗口在、
    // 图永远不出现）。这里让两个信号的闭包共同持有它。
    let alive: Rc<RefCell<Option<Rc<window::Window>>>> = Rc::new(RefCell::new(None));

    let holder = alive.clone();
    app.connect_activate(move |app| {
        // 验证型实验：不建正常界面，跑完自己退
        if experiment::run(app) {
            return;
        }
        // 没有文件参数：开一个空窗口（把图拖进来）
        if let Some(existing) = holder.borrow().as_ref() {
            existing.present();
            return;
        }
        let window = window::Window::new(app);
        window.present();
        if let Some(closing) = window.window() {
            let holder = holder.clone();
            closing.connect_close_request(move |_| {
                // 窗口真关掉时释放，下一次 activate/open 才会建新窗口
                *holder.borrow_mut() = None;
                glib::Propagation::Proceed
            });
        }
        *holder.borrow_mut() = Some(window);
    });

    let holder = alive;
    app.connect_open(move |app, files, _| {
        if let Some(existing) = holder.borrow().as_ref() {
            existing.present();
            if let Some(path) = files.first().and_then(|file| file.path()) {
                existing.open(&path);
            }
            return;
        }
        let window = window::Window::new(app);
        window.present();
        if let Some(path) = files.first().and_then(|file| file.path()) {
            window.open(&path);
            if start_annotating {
                window.start_annotating();
            }
        }
        *holder.borrow_mut() = Some(window);
    });

    // GLib 把 argv[0] 当程序名丢掉，所以要把"程序名"补上 —— 否则第一个文件会被吞掉
    // （`mojia-viewer a.png` 会变成"没有文件参数"，界面显示空状态）。
    let mut argv: Vec<String> = Vec::with_capacity(files.len() + 1);
    argv.push("mojia-viewer".to_string());
    argv.extend(files);
    app.run_with_args(&argv)
}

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
