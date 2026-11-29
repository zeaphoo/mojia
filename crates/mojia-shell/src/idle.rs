//! 空闲自动锁定：**读 gsettings，下发给合成器**。
//!
//! 配置的唯一真相是 `org.gnome.desktop.session` 的 `idle-delay`（秒，0 = 关闭），
//! 和 GNOME 完全兼容 —— 用户在 dconf/gsettings 里改，或者在
//! 「设置 → 电源 → 空白屏幕」里改，行为立刻生效（DR-4）。
//!
//! 为什么由 Shell 读、而不是合成器自己读：合成器是纯 Wayland/Smithay 进程，
//! 不链 GIO；而 Shell 本来就有 GTK/GLib。低频配置走控制面 JSON，正是它的用途。

use std::time::Duration;

use gtk::prelude::*;
use tracing::{info, warn};

use crate::client::{Client, Request};

const SCHEMA: &str = "org.gnome.desktop.session";
const KEY: &str = "idle-delay";

/// 开始跟踪空闲设置。必须在 GTK 主线程调用（`gio::Settings` 是线程亲和的）。
pub fn watch_idle_delay(client: Client) {
    let schema = match gio::SettingsSchemaSource::default()
        .and_then(|source| source.lookup(SCHEMA, true))
    {
        Some(schema) => schema,
        None => {
            // 没装 gsettings-desktop-schemas：不猜一个值，明确说没启用
            warn!("找不到 {SCHEMA}，空闲自动锁定未启用");
            client.request(&Request::SetIdleTimeout { seconds: 0 });
            return;
        }
    };

    let settings = gio::Settings::new_full(&schema, None::<&gio::SettingsBackend>, None);

    let push = {
        let client = client.clone();
        move |settings: &gio::Settings| {
            let seconds = settings.uint(KEY);
            info!(seconds, "下发空闲自动锁定时间");
            client.request(&Request::SetIdleTimeout { seconds });
        }
    };

    push(&settings);

    // gsettings 变更 → 立刻下发（dconf 的变更会通过 D-Bus 送到这里）
    let push = push.clone();
    settings.connect_changed(Some(KEY), move |settings, _| push(settings));

    // Settings 对象要活到进程结束：挂到主循环上（否则连接会失效）
    let keep = settings.clone();
    glib::timeout_add_local(Duration::from_secs(3600), move || {
        let _ = &keep;
        glib::ControlFlow::Continue
    });
}
