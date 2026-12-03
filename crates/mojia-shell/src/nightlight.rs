//! 夜灯：**读 gsettings，下发给合成器**。
//!
//! 真源是 `org.mojia.wm` 的两个键（为什么不是 GNOME 的：那两个键在
//! `org.gnome.settings-daemon.plugins.color` 里，本机没装 gsd，而且真正画出来的是
//! 我们的合成器，不是 gnome-shell）。
//!
//! 合成器收到的只是一个色温数字（0 = 关），怎么画在 `mojia_wm::night_light`。
//! 缺 schema 时不发任何消息：合成器保持不叠加，比猜一个色温好。

use std::time::Duration;

use gtk::prelude::*;
use tracing::{info, warn};

use crate::client::{Client, Request};

const SCHEMA: &str = "org.mojia.wm";
const KEY_ENABLED: &str = "night-light-enabled";
const KEY_TEMPERATURE: &str = "night-light-temperature";

pub fn watch(client: Client) {
    let Some(schema) = gio::SettingsSchemaSource::default()
        .and_then(|source| source.lookup(SCHEMA, true))
    else {
        warn!("找不到 {SCHEMA}，夜灯未启用");
        return;
    };
    let settings = gio::Settings::new_full(&schema, None::<&gio::SettingsBackend>, None);

    let push = {
        let client = client.clone();
        let settings = settings.clone();
        move || {
            let enabled = settings.boolean(KEY_ENABLED);
            let temperature = if enabled { settings.uint(KEY_TEMPERATURE) } else { 0 };
            info!(enabled, temperature, "下发夜灯色温");
            client.request(&Request::SetNightLight { temperature });
        }
    };

    push();

    {
        let push = push.clone();
        settings.connect_changed(Some(KEY_ENABLED), move |_, _| push());
    }
    {
        let push = push.clone();
        settings.connect_changed(Some(KEY_TEMPERATURE), move |_, _| push());
    }

    glib::timeout_add_local(Duration::from_secs(3600), move || {
        let _ = &settings;
        glib::ControlFlow::Continue
    });
}
