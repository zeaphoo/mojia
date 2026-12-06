//! 显示器配置：**读 `org.mojia.wm`，下发给合成器**。
//!
//! 边界（§2.4）：设置中心只写 gsettings，Shell 监听并下发，真正动 KMS 的是合成器
//! （合成器不读 dconf）。和夜灯、指针设置是同一条路。
//!
//! ## 为什么三个键要一起下发
//!
//! `apply_output_changes` 是"一批改动一起落地"的语义：分辨率变了我得重建
//! gbm_surface，方向和缩放再走一次就是第二次 modeset（会黑一下）。既然 gsettings
//! 一次改动只触发几个 signal，干脆每次把**整份**配置发过去，合成器那边一次性
//! 算完 —— 也顺手解决了"刚启动时三个键的默认值怎么送"这个问题。

use gtk::prelude::*;
use gtk::gio;
use mojia_settings_core::outputs;
use tracing::{debug, info, warn};

use crate::client::{Client, OutputConfig, Request};

const SCHEMA_WM: &str = "org.mojia.wm";

/// 读出每块屏最终生效的配置（`*` 默认 + 各自的覆盖）
fn read(settings: &gio::Settings) -> Vec<OutputConfig> {
    let spec = settings.string("display-monitors").to_string();
    let map = outputs::parse(&spec);
    crate::monitors::connector_names()
        .into_iter()
        .filter_map(|connector| {
            // 连接器名就是键；拿不到名字（老 GDK）时用 `*` 的默认值
            let name = connector?;
            let setting = outputs::resolve(&map, &name);
            let scale = setting.scale_value();
            Some(OutputConfig {
                connector: name,
                resolution: setting.resolution,
                transform: setting.transform,
                scale,
            })
        })
        .collect()
}

/// 开始监听并首次下发。返回 false 表示 schema 不可用。
pub fn watch(client: Client) -> bool {
    let Some(source) = gio::SettingsSchemaSource::default() else { return false };
    let Some(schema) = source.lookup(SCHEMA_WM, true) else {
        warn!("找不到 {SCHEMA_WM}，显示器配置不会下发");
        return false;
    };
    let settings = gio::Settings::new_full(&schema, None::<&gio::SettingsBackend>, None);

    // 去重：一次改动会触发多个 signal，没必要连发
    let last = std::rc::Rc::new(std::cell::RefCell::new(None::<Vec<OutputConfig>>));
    let push = {
        let client = client.clone();
        let settings = settings.clone();
        let last = last.clone();
        move || {
            let config = read(&settings);
            if last.borrow().as_ref() == Some(&config) {
                return;
            }
            *last.borrow_mut() = Some(config.clone());
            debug!(?config, "下发显示器配置");
            client.request(&Request::SetDisplayConfig { outputs: config });
        }
    };

    push();
    info!("显示器配置已下发给合成器");

    let push_for_signal = push.clone();
    settings.connect_changed(None, move |_, key| {
        debug!(key, "gsettings 里的显示器配置变了");
        push_for_signal();
    });

    // 显示器插拔：新屏要立刻拿到配置（不然它停在 KMS 默认模式上）
    if let Some(display) = gtk::gdk::Display::default() {
        let push = push.clone();
        display.monitors().connect_items_changed(move |_, _, _, _| push());
    }

    // 让 settings 活到进程结束（gio::Settings 的 signal 需要它活着）
    crate::timers::forever(std::time::Duration::from_secs(3600), move || {
        let _ = (&settings, &push);
        glib::ControlFlow::Continue
    });

    true
}

#[cfg(test)]
mod tests {
    use mojia_settings_core::outputs;

    #[test]
    fn per_output_lookup_uses_override_then_default() {
        // 这是 Shell 下发的核心逻辑：每块屏先找自己的条目，再退回 `*`
        let map = outputs::parse("*=auto,normal,1.25;HDMI-A-1=1920x1080@60,90,1.5");
        let hdmi = outputs::resolve(&map, "HDMI-A-1");
        assert_eq!(hdmi.resolution, "1920x1080@60");
        assert_eq!(hdmi.transform, "90");
        assert!((hdmi.scale_value() - 1.5).abs() < 1e-9);

        let other = outputs::resolve(&map, "DP-1");
        assert_eq!(other.resolution, "auto");
        assert!((other.scale_value() - 1.25).abs() < 1e-9);
    }
}
