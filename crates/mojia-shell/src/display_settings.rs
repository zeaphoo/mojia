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
use tracing::{debug, info, warn};

use crate::client::{Client, Request};

const SCHEMA_WM: &str = "org.mojia.wm";

/// 一份显示器配置（值和 gsettings 里的一一对应）
#[derive(Debug, Clone, PartialEq)]
struct DisplayConfig {
    resolution: String,
    transform: String,
    scale: f64,
}

fn read(settings: &gio::Settings) -> DisplayConfig {
    DisplayConfig {
        resolution: settings.string("display-resolution").to_string(),
        transform: settings.string("display-transform").to_string(),
        // gsettings 里是字符串（`1.25`），解析失败就用 1.0
        scale: settings
            .string("display-scale")
            .parse::<f64>()
            .unwrap_or(1.0)
            .clamp(0.5, 4.0),
    }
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
    let last = std::rc::Rc::new(std::cell::RefCell::new(None::<DisplayConfig>));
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
            client.request(&Request::SetDisplayConfig {
                resolution: config.resolution,
                transform: config.transform,
                scale: config.scale,
            });
        }
    };

    push();
    info!("显示器配置已下发给合成器");

    let push_for_signal = push.clone();
    settings.connect_changed(None, move |_, key| {
        debug!(key, "gsettings 里的显示器配置变了");
        push_for_signal();
    });

    // 让 settings 活到进程结束（gio::Settings 的 signal 需要它活着）
    crate::timers::forever(std::time::Duration::from_secs(3600), move || {
        let _ = (&settings, &push);
        glib::ControlFlow::Continue
    });

    true
}

#[cfg(test)]
mod tests {
    #[test]
    fn scale_parsing_is_defensive() {
        // gsettings 里是字符串；写坏了不该 panic，也不该把界面缩成 0.1
        let cases = [("1.25", 1.25), ("2.0", 2.0), ("", 1.0), ("abc", 1.0), ("9.0", 4.0)];
        for (raw, expected) in cases {
            let parsed = raw.parse::<f64>().unwrap_or(1.0).clamp(0.5, 4.0);
            assert!((parsed - expected).abs() < 1e-9, "{raw} -> {parsed}，期望 {expected}");
        }
    }
}
