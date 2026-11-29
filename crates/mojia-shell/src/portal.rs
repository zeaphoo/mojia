//! `org.freedesktop.portal.Settings` —— 给应用暴露外观设置。
//!
//! 这是 GTK/libadwaita 应用"跟随深色模式 / 强调色 / 字号"的**唯一**通道：
//! 应用读 `org.freedesktop.appearance` 的 `color-scheme`，我们回 1 就是深色。
//! 没有它，所有 adw 应用都会忽略我们的主题设置（见 docs/01 的 DR-4）。
//!
//! 后端直接读 gsettings（`org.gnome.desktop.interface`）：这样 GNOME 生态的
//! 键值就是唯一真相，现有应用零改动地跟随。

use std::collections::HashMap;

use tracing::info;
use zbus::{OwnedVariant as OwnedValue, Variant};

const APPEARANCE: &str = "org.freedesktop.appearance";
const INTERFACE: &str = "org.gnome.desktop.interface";

/// 我们对外暴露的键（其余一律报错）
const EXPOSED: &[(&str, &str)] = &[
    (APPEARANCE, "color-scheme"),
    (APPEARANCE, "accent-color"),
    (INTERFACE, "gtk-theme"),
    (INTERFACE, "icon-theme"),
    (INTERFACE, "font-name"),
    (INTERFACE, "text-scaling-factor"),
    (INTERFACE, "cursor-theme"),
    (INTERFACE, "cursor-size"),
    (INTERFACE, "color-scheme"),
];

/// GNOME 的 color-scheme 字符串 → portal 的 u32
pub fn color_scheme_value(scheme: &str) -> u32 {
    match scheme {
        "prefer-dark" => 1,
        "prefer-light" => 2,
        _ => 0,
    }
}

/// GNOME 的 accent-color 名称 → portal 的下标（GNOME 47 的顺序）
pub fn accent_index(name: &str) -> u32 {
    match name {
        "blue" => 0,
        "teal" => 1,
        "green" => 2,
        "yellow" => 3,
        "orange" => 4,
        "red" => 5,
        "pink" => 6,
        "purple" => 7,
        "slate" => 8,
        _ => 0,
    }
}

/// 读一个 gsettings 值。
///
/// 为什么用 CLI 而不是 `gio::Settings`：`gio::Settings`（GObject）不是 `Sync`，
/// 而 zbus 的 interface 必须是 `Send + Sync`。settings portal 调用频率极低，
/// 走一次子进程完全可以接受；M4.x 再换成 dconf/GVariant 直读。
fn gsettings_get(schema: &str, key: &str) -> Option<String> {
    let output = std::process::Command::new("gsettings")
        .args(["get", schema, key])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    Some(text.trim_matches('\'').to_string())
}

struct SettingsService;

#[zbus::interface(name = "org.freedesktop.portal.Settings")]
impl SettingsService {
    fn read(&self, namespace: String, key: String) -> zbus::fdo::Result<OwnedValue> {
        read_value(&namespace, &key)
            .ok_or_else(|| zbus::fdo::Error::InvalidArgs(format!("未知设置 {namespace} {key}")))
    }

    // 新版接口名（Read 的别名）
    fn read_one(&self, namespace: String, key: String) -> zbus::fdo::Result<OwnedValue> {
        read_value(&namespace, &key)
            .ok_or_else(|| zbus::fdo::Error::InvalidArgs(format!("未知设置 {namespace} {key}")))
    }

    fn read_all(&self, namespaces: Vec<String>) -> HashMap<String, HashMap<String, OwnedValue>> {
        let mut result: HashMap<String, HashMap<String, OwnedValue>> = HashMap::new();
        for (namespace, key) in EXPOSED {
            if !namespaces.is_empty() && !namespaces.iter().any(|ns| ns == namespace) {
                continue;
            }
            if let Some(value) = read_value(namespace, key) {
                result
                    .entry(namespace.to_string())
                    .or_default()
                    .insert(key.to_string(), value);
            }
        }
        result
    }
}

/// 把 gsettings 的值翻译成 portal 期望的类型
fn read_value(namespace: &str, key: &str) -> Option<OwnedValue> {
    match (namespace, key) {
        (APPEARANCE, "color-scheme") => {
            let scheme = gsettings_get(INTERFACE, "color-scheme")?;
            Some(OwnedValue::from(color_scheme_value(&scheme)))
        }
        (APPEARANCE, "accent-color") => {
            let accent = gsettings_get(INTERFACE, "accent-color")?;
            Some(OwnedValue::from(accent_index(&accent)))
        }
        (INTERFACE, "text-scaling-factor") => {
            let factor: f64 = gsettings_get(INTERFACE, key)?.parse().ok()?;
            Some(OwnedValue::from(factor))
        }
        (INTERFACE, "cursor-size") => {
            let size: i32 = gsettings_get(INTERFACE, key)?.parse().ok()?;
            Some(OwnedValue::from(size))
        }
        (INTERFACE, _) => {
            let value = gsettings_get(INTERFACE, key)?;
            OwnedValue::try_from(Variant::from(value.as_str())).ok()
        }
        _ => None,
    }
}

/// 启动 portal Settings 服务（不需要 UI）
pub fn spawn_service() {
    info!("启动 portal Settings 服务线程");
    std::thread::Builder::new()
        .name("mojia-portal".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(err) => {
                    tracing::warn!(%err, "portal settings runtime 创建失败");
                    return;
                }
            };

            runtime.block_on(async move {
                let connection = zbus::connection::Builder::session()
                    .name("org.freedesktop.portal.Desktop")
                    .serve_at("/org/freedesktop/portal/desktop", SettingsService)
                    .build()
                    .await;

                match connection {
                    Ok(_connection) => {
                        info!("portal Settings 已就绪：org.freedesktop.portal.Settings");
                        std::future::pending::<()>().await;
                    }
                    Err(err) => info!(%err, "portal Settings 启动失败（可能已有 portal）"),
                }
            });
        })
        .ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_scheme_mapping() {
        assert_eq!(color_scheme_value("default"), 0);
        assert_eq!(color_scheme_value("prefer-dark"), 1);
        assert_eq!(color_scheme_value("prefer-light"), 2);
        assert_eq!(color_scheme_value("随便"), 0);
    }

    #[test]
    fn accent_mapping() {
        assert_eq!(accent_index("blue"), 0);
        assert_eq!(accent_index("purple"), 7);
        assert_eq!(accent_index("unknown"), 0);
    }
}
