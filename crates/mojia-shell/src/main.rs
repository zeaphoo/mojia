//! mojia-shell —— Mojia 的 Shell UI（GTK4 + layer-shell）。
//!
//! M2 范围：顶栏（工作区 + 时钟 + 窗口列表）与底部 Dock（运行中的窗口）。
//! 组件全景见 docs/08-shell-components.md。

mod client;
mod clock;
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
mod portal;
mod search;
mod surface;
mod switcher;
mod thumbnail;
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
        filter.push_str(",mojia_shell=info");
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
    match file {
        Some(file) => {
            let file = std::sync::Mutex::new(file);
            tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_writer(file)
                .init();
        }
        None => tracing_subscriber::fmt().with_env_filter(filter).init(),
    }

    let socket = std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "mojia-0".into());
    let control = client::control_path(&socket);

    let app = gtk::Application::builder()
        .application_id("org.mojia.Shell")
        .build();

    app.connect_activate(move |app| {
        // 只初始化一次（activate 可能被重复触发）
        if app.active_window().is_some() {
            return;
        }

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
        let capture = thumbnail::spawn_worker(socket.clone());

        let panel = panel::Panel::new(app, shell_client.clone(), notification_store.clone());
        let dock = dock::Dock::new(app, shell_client.clone(), capture.clone());
        let switcher = switcher::Switcher::new(app, capture);
        let osd = osd::Osd::new(app);
        let overview = overview::Overview::new(app, shell_client.clone());
        let notifications =
            notifications::NotificationCenter::new(app, notification_store.clone());
        let lock_screen = lock::LockScreen::new(app, shell_client.clone());
        portal::spawn_service();
        idle::watch_idle_delay(shell_client.clone());
        keybindings::install(shell_client.clone());
        workspaces::watch(shell_client.clone());
        nightlight::watch(shell_client.clone());
        let notification_rx = notifications::spawn_service();
        panel.present();
        dock.present();

        // 通知：D-Bus 线程 → GTK 主线程
        glib::spawn_future_local(async move {
            while let Ok(notification) = notification_rx.recv().await {
                notifications.push(notification);
            }
        });

        // 状态推送：主线程消费，避免跨线程碰 GTK
        let panel_update = Rc::clone(&panel);
        let dock_update = Rc::clone(&dock);
        let switcher_update = Rc::clone(&switcher);
        let overview_update = Rc::clone(&overview);
        let lock_update = Rc::clone(&lock_screen);
        let osd_update = Rc::clone(&osd);
        glib::spawn_future_local(async move {
            while let Ok(message) = snapshots.recv().await {
                match message {
                    ShellMessage::Snapshot(snapshot) => {
                        tracing::debug!(windows = snapshot.windows.len(), ws = snapshot.workspace, "收到快照");
                        panel_update.update(snapshot.clone());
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
                }
            }
            tracing::warn!("与合成器的连接结束");
        });
    });

    app.run();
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
