//! mojia-shell —— Mojia 的 Shell UI（GTK4 + layer-shell）。
//!
//! M2 范围：顶栏（工作区 + 时钟 + 窗口列表）与底部 Dock（运行中的窗口）。
//! 组件全景见 docs/08-shell-components.md。

mod client;
mod clock;
mod diag;
mod monitors;
mod display_settings;
mod desktop_entry;
mod dock_settings;
mod dock;
mod idle;
mod keybindings;
mod lock;
mod drives;
mod nightlight;
mod notifications;
mod osd;
mod overview;
mod pam;
mod panel;
mod pointer;
mod portal;
mod search;
mod surface;
mod switcher;
mod screenshot;
mod thumbnail;
mod timers;
mod tray;
mod vitals;
mod workspaces;

use std::{cell::RefCell, path::PathBuf, rc::Rc};

use gtk::prelude::*;

use client::{Client, ShellMessage};

const STYLE: &str = include_str!("style.css");

fn main() {
    // 日志：合成器用 `--drm` 起我们时，控制台会被 fbcon 搅乱，谁也看不见 stderr。
    // 所以 Shell 也要支持写同一个日志文件（`MOJIA_LOG_FILE`，合成器负责创建）。
    // 以前只有合成器写文件，于是"点 Dock 没窗口"这类 Shell 侧失败完全静默。
    let mut filter = std::env::var("MOJIA_DEBUG").unwrap_or_else(|_| "mojia_shell=info,warn".into());
    if !filter.contains("mojia_shell") {
        // 跟着合成器那边的级别走：调"点击很慢"这类问题时需要 Shell 的 debug
        let level = if filter.contains("debug") { "debug" } else { "info" };
        filter.push_str(&format!(",mojia_shell={level}"));
    }
    let file = std::env::var_os("MOJIA_LOG_FILE")
        .map(std::path::PathBuf::from)
        .and_then(|path| {
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .ok()
        });
    // 一行 eprintln（走 stderr，被合成器接到同一个日志文件）确认日志链路：
    // 之前出现过"Shell 一条日志都没有"，只能靠猜是 env 没传还是分支走错。
    eprintln!(
        "mojia-shell: log_file={:?} filter={}",
        std::env::var_os("MOJIA_LOG_FILE"),
        filter
    );
    match file {
        Some(file) => {
            let file = std::sync::Mutex::new(file);
            tracing_subscriber::fmt()
                .with_env_filter(filter.clone())
                .with_writer(file)
                .init();
            // 用 warn 打一行：这样"Shell 日志到底有没有写进那个文件"一眼可查。
            // （曾经出现过 Shell 侧一条日志都没有、只能靠猜的情况。）
            tracing::warn!(filter = %filter, "Shell 日志已就绪");
        }
        None => tracing_subscriber::fmt().with_env_filter(filter).init(),
    }

    let socket = std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "mojia-0".into());
    let control = client::control_path(&socket);

    // ---- 主线程看门狗 ----
    //
    // 用户反馈"点右上角图标反应很慢"，而合成器的日志节奏完全正常——说明卡在
    // Shell 这边（GTK 主线程里某个同步调用）。这里用一个只在主线程触发的定时器
    // 更新时间戳，另一个线程盯着：超过 600ms 没动就报出来（含卡了多久）。
    // 主线程被阻塞时定时器不会触发，所以这个判据是有效的。
    let beat = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let beat_for_loop = beat.clone();
    let beat_for_watch = beat.clone();
    let started = std::time::Instant::now();

    std::thread::Builder::new()
        .name("mojia-shell-watchdog".into())
        .spawn(move || {
            let mut reported = 0u64;
            loop {
                std::thread::sleep(std::time::Duration::from_millis(200));
                let beat = beat_for_watch.load(std::sync::atomic::Ordering::Relaxed);
                let stalled = started.elapsed().as_millis() as u64 - beat;
                // 前 3 秒是在搭界面（读图标主题、连控制面），不算卡住
                if started.elapsed().as_secs() < 3 {
                    continue;
                }
                if stalled > 600 && stalled / 600 > reported {
                    reported = stalled / 600;
                    tracing::warn!(stalled_ms = stalled, "Shell 主线程卡住了（慢的就是这一段）");
                }
            }
        })
        .ok();

    let app = gtk::Application::builder()
        .application_id("org.mojia.Shell")
        .build();

    app.connect_activate(move |app| {
        // 只初始化一次（activate 可能被重复触发）
        if app.active_window().is_some() {
            return;
        }

        let quit_app = app.clone();
        // 主线程心跳：必须在这里注册 —— 在 `Application::run()` 之前注册的
        // `timeout_add_local` 拿的是尚未被 GTK 接管的 main context，实测不触发
        // （看门狗于是从第一秒就开始"卡住"，纯误报）。
        let beat_for_loop = beat_for_loop.clone();
        timers::forever(std::time::Duration::from_millis(100), move || {
            beat_for_loop.store(
                started.elapsed().as_millis() as u64,
                std::sync::atomic::Ordering::Relaxed,
            );
            glib::ControlFlow::Continue
        });

        // Shell 是纯深色设计：让 GTK 内置主题也走暗色（popover/menu 才不会白底白字）
        if let Some(settings) = gtk::Settings::default() {
            settings.set_gtk_application_prefer_dark_theme(true);
        }
        install_style(app);

        let (shell_client, snapshots) = match Client::connect(&control) {
            Ok(pair) => pair,
            Err(err) => {
                eprintln!(
                    "mojia-shell: 连不上合成器控制面 {}: {err}\n\
                     （先用 mojia-comp 启动会话，再运行 mojia-shell）",
                    control.display()
                );
                std::process::exit(1);
            }
        };

        // 通知：一份历史 + 勿扰状态，气泡与面板通知中心共用（必须先于 Panel 创建）
        let notification_store = notifications::NotificationStore::new();
        notification_store.install_settings();
        // 缩略图工作线程：Dock 悬停预览和 Alt-Tab 共用一条 Wayland 连接
        // 缩略图走标准协议 ext-image-copy-capture 的 toplevel source
        let capture = thumbnail::spawn_worker(socket.clone());

        // 面板：**每块屏各一个**（GNOME 也是这样：顶栏跟着每块屏走）。
        // 连接器名写进窗口标题的 `#` 后缀，合成器据此把面板摆到那块屏上。
        //
        // 面板列表放 `Rc<RefCell<..>>`：显示器是能插拔的，列表要跟着变（见下面的
        // `items-changed` 监听）。每块屏一个 `(连接器名, Panel)`。
        type PanelList = std::rc::Rc<std::cell::RefCell<Vec<(Option<String>, std::rc::Rc<panel::Panel>)>>>;
        let panels: PanelList = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));

        // 和"现在有几块屏"对账：缺的建、没了的关。
        let app_owned = app.clone();
        let sync_panels = {
            let panels = std::rc::Rc::clone(&panels);
            let client = shell_client.clone();
            let store = notification_store.clone();
            let app_owned = app_owned.clone();
            move || {
                let wanted = monitors::connector_names();
                {
                    let mut list = panels.borrow_mut();
                    // ① 关掉已经没了的屏上的面板
                    let mut removed = Vec::new();
                    list.retain(|(connector, panel)| {
                        let keep = wanted.contains(connector);
                        if !keep {
                            removed.push(std::rc::Rc::clone(panel));
                        }
                        keep
                    });
                    for panel in removed {
                        panel.close();
                    }
                    // ② 新屏建一个
                    for connector in wanted {
                        if list.iter().any(|(known, _)| known == &connector) {
                            continue;
                        }
                        let panel = panel::Panel::new_on(
                            &app_owned,
                            client.clone(),
                            store.clone(),
                            connector.as_deref(),
                        );
                        panel.present();
                        list.push((connector, panel));
                    }
                }
            }
        };
        sync_panels();

        // 显示器插拔 → 重新对账（GDK 已经在替我们收 wl_output）
        if let Some(display) = gtk::gdk::Display::default() {
            let sync_panels = sync_panels.clone();
            display.monitors().connect_items_changed(move |_, _, _, _| sync_panels());
        }

        // Shell 自检心跳：主循环里的定时器还在不在跑（详见 diag.rs）
        for (connector, panel) in panels.borrow().iter() {
            let panel = std::rc::Rc::clone(panel);
            let label = connector.clone().unwrap_or_else(|| "primary".into());
            diag::probe_panel(move || {
                let (w, h, mapped, visible) = panel.debug_state();
                format!("{label}={w}x{h} mapped={mapped} visible={visible}")
            });
        }
        diag::install(panels.borrow().len(), panels.borrow().len());

        // 主面板（用于"只在一块屏上显示"的那些组件，例如 OSD 的边距计算）
        let primary_panel = panels
            .borrow()
            .first()
            .map(|(_, panel)| std::rc::Rc::clone(panel))
            .unwrap_or_else(|| {
                panel::Panel::new(app, shell_client.clone(), notification_store.clone())
            });
        let dock = dock::Dock::new(app, shell_client.clone(), capture.clone());
        let switcher = switcher::Switcher::new(app, capture);
        let osd = osd::Osd::new(app);
        let overview = overview::Overview::new(app, shell_client.clone());
        let notifications =
            notifications::NotificationCenter::new(app, notification_store.clone());
        let lock_screen = lock::LockScreen::new(app, shell_client.clone());
        // 截图覆盖层：按 `<Print>` 时由合成器转发过来
        let screenshot = screenshot::ScreenshotOverlay::new(app);
        portal::spawn_service();
        idle::watch_idle_delay(shell_client.clone());
        idle::watch_screen_blank(shell_client.clone());
        keybindings::install(shell_client.clone());
        workspaces::watch(shell_client.clone());
        nightlight::watch(shell_client.clone());
        display_settings::watch(shell_client.clone());
        pointer::watch(shell_client.clone());
        let notification_rx = notifications::spawn_service();
        dock.present();

        // 通知：D-Bus 线程 → GTK 主线程
        glib::spawn_future_local(async move {
            while let Ok(notification) = notification_rx.recv().await {
                notifications.push(notification);
            }
        });

        // 状态推送：主线程消费，避免跨线程碰 GTK
        let panels_for_update = std::rc::Rc::clone(&panels);
        let panel_update = Rc::clone(&primary_panel);
        let dock_update = Rc::clone(&dock);
        let switcher_update = Rc::clone(&switcher);
        let overview_update = Rc::clone(&overview);
        let lock_update = Rc::clone(&lock_screen);
        let osd_update = Rc::clone(&osd);
        let screenshot_update = Rc::clone(&screenshot);
        glib::spawn_future_local(async move {
            while let Ok(message) = snapshots.recv().await {
                match message {
                    ShellMessage::Snapshot(snapshot) => {
                        tracing::debug!(windows = snapshot.windows.len(), ws = snapshot.workspace, "收到快照");
                        // 每块屏的面板都要更新（时钟、指示器、工作区点）
                        for (_, panel) in panels_for_update.borrow().iter() {
                            panel.update(snapshot.clone());
                        }
                        let _ = &panel_update;
                        dock_update.update(snapshot);
                    }
                    ShellMessage::Switcher { windows, selected } => {
                        tracing::debug!(count = windows.len(), ?selected, "收到切换器状态");
                        switcher_update.update(&windows, selected);
                    }
                    ShellMessage::Overview { open } => {
                        tracing::debug!(open, "收到 Overview 状态");
                        overview_update.set_open(open);
                    }
                    ShellMessage::Lock { locked } => {
                        lock_update.set_locked(locked);
                    }
                    ShellMessage::MediaKey { key } => {
                        tracing::debug!(key, "媒体键");
                        osd_update.handle_media_key(&key);
                    }
                    ShellMessage::Screenshot => screenshot_update.begin(),
                }
            }
            // 合成器没了（退出/崩溃）：Shell 必须跟着退。
            //
            // 不退出会留下一个"僵尸 Shell"：它的 layer surface 已经失效，但进程
            // 还在，`org.mojia.Shell` 这个 application id 被占着——下次启动 comp 时
            // 新 Shell 会**activate 到旧进程**然后自己退出，于是桌面上没有可用的
            // 面板/Dock。用户那边看到的就是"图标点了没反应 / 反应很慢"。
            tracing::warn!("与合成器的连接结束，Shell 退出");
            quit_app.quit();
        });
    });

    app.run();
}

/// 发一条桌面通知（走我们自己的 `org.freedesktop.Notifications` 守护，
/// 所以它最后会变成 Shell 自己画的那个气泡，而不是被别的桌面吞掉）。
pub fn notify_simple(summary: &str, body: &str) {
    let Some(app) = gtk::gio::Application::default() else { return };
    let notification = gtk::gio::Notification::new(summary);
    notification.set_body(Some(body));
    // id 为空 = 不替换任何已有通知
    app.send_notification(None, &notification);
}

fn install_style(_app: &gtk::Application) {
    let Some(display) = gtk::gdk::Display::default() else {
        return;
    };

    let provider = gtk::CssProvider::new();
    provider.load_from_string(STYLE);
    gtk::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

/// 供调试：打印控制面路径
#[allow(dead_code)]
fn control_path_for_debug() -> PathBuf {
    client::control_path(&std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "mojia-0".into()))
}

thread_local! {
    static _UNUSED: RefCell<()> = const { RefCell::new(()) };
}
