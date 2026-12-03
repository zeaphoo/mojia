//! 按 `org.mojia.ime.enabled-engines` 拉起输入法前端。
//!
//! 边界（docs/22 §2.4）：会话只负责"清单里有哪些、按顺序拉起"；
//! 引擎自己的配置由引擎读（`mojia-ime-wayland` 读 `~/.config/mojia/ime/config.yaml`）。

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

use gio::prelude::*;
use mojia_settings_core::ime as registry;
use tracing::{info, warn};

pub const SCHEMA: &str = "org.mojia.ime";

/// 读 dconf 的启用清单。
///
/// schema 缺失时（没 `GSETTINGS_SCHEMA_DIR`、也没系统安装）**保守地**拉起默认引擎：
/// 输入法不能因为一个 schema 就没了。
pub fn enabled_engines() -> Vec<String> {
    let Some(settings) = open() else {
        warn!("没有 {SCHEMA}（GSETTINGS_SCHEMA_DIR 没设？）——按默认引擎继续");
        return vec!["mojia".to_string()];
    };
    settings.value("enabled-engines").get::<Vec<String>>().unwrap_or_else(|| vec!["mojia".into()])
}

fn open() -> Option<gio::Settings> {
    // `Settings::new` 在 schema 缺失时会 abort 进程
    let schema = gio::SettingsSchemaSource::default()?.lookup(SCHEMA, true)?;
    Some(gio::Settings::new_full(&schema, None::<&gio::SettingsBackend>, None))
}

/// 要拉起的可执行文件（纯函数：便于测试）。
///
/// `explicit` 是 `--ime <路径>` 的调试覆盖；否则按清单顺序从注册表取。
pub fn plan(explicit: Option<&str>, enabled: &[String]) -> Vec<String> {
    match explicit {
        Some(path) if !path.is_empty() => vec![path.to_string()],
        _ => registry::launch_plan(enabled).iter().map(|engine| engine.binary.to_string()).collect(),
    }
}

/// 裸名字先找"本程序旁边的兄弟二进制"（`cargo build` 的布局），否则交给 PATH。
pub fn resolve(binary: &str) -> PathBuf {
    if binary.contains('/') {
        return PathBuf::from(binary);
    }
    if let Ok(exe) = std::env::current_exe() {
        let sibling = exe.with_file_name(binary);
        if sibling.exists() {
            return sibling;
        }
    }
    PathBuf::from(binary)
}

pub fn spawn_all(explicit: Option<&str>, enabled: &[String]) -> Vec<(String, Child)> {
    let mut children = Vec::new();
    for binary in plan(explicit, enabled) {
        let path = resolve(&binary);
        // 输入法不要继承 stdin（会话在终端里跑时会被抢）
        match Command::new(&path).stdin(Stdio::null()).spawn() {
            Ok(child) => {
                info!(engine = %binary, pid = child.id(), "输入法已拉起");
                children.push((binary, child));
            }
            Err(err) => {
                warn!(engine = %binary, %err, "输入法拉起失败（cargo build 过了吗？）");
            }
        }
    }
    children
}

/// 等合成器的 Wayland socket 出现再拉输入法（否则前端一连就失败）。
pub fn wait_for_socket(socket: &str, timeout: std::time::Duration) {
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    let path = std::path::Path::new(&dir).join(socket);
    let deadline = std::time::Instant::now() + timeout;
    while std::time::Instant::now() < deadline {
        if path.exists() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    warn!(?path, "等 Wayland socket 超时，照常拉起输入法（可能失败）");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_follows_enabled_list() {
        let enabled = vec!["mojia".to_string()];
        assert_eq!(plan(None, &enabled), vec!["mojia-ime-wayland"]);
        assert!(plan(None, &[]).is_empty(), "空清单 = 用户关掉输入法");
        assert!(plan(None, &["ibus-rime".to_string()]).is_empty(), "外部引擎不归会话拉起");
    }

    #[test]
    fn explicit_override_wins() {
        assert_eq!(plan(Some("/tmp/ime"), &["mojia".to_string()]), vec!["/tmp/ime"]);
    }

    #[test]
    fn resolve_keeps_absolute_paths() {
        assert_eq!(resolve("/usr/bin/foo"), PathBuf::from("/usr/bin/foo"));
        // 裸名字在没有兄弟二进制时退回 PATH 查找
        assert_eq!(resolve("definitely-not-a-real-binary"), PathBuf::from("definitely-not-a-real-binary"));
    }
}
