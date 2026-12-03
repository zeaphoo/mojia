//! 快捷键：`org.mojia.wm.keybindings` → 合成器。
//!
//! Shell 在这里只做三件事（解析交给 `mojia-settings-core::keymap`，合成器和设置中心用同一份）：
//!
//! 1. **首次运行继承一次** GNOME 的快捷键——只继承用户**显式改过**的值
//!    （`g_settings_get_user_value`），因为 GNOME 的 schema 默认值不是我们的模型
//!    （`switch-to-workspace-1` 默认是 `Super+Home`、`move-to-side-*` 是空的）。
//! 2. 读 `org.mojia.wm.keybindings`，经 ctl-socket 原样下发给合成器。
//! 3. 订阅变更，改完立刻生效（设置中心写同一个键）。

use std::cell::Cell;
use std::rc::Rc;

use gtk::gio;
use gtk::prelude::*;
use mojia_settings_core::keymap::ACTIONS;

use crate::client::{Client, KeyBinding, Request};

pub const SCHEMA: &str = "org.mojia.wm.keybindings";

pub fn install(client: Client) {
    let Some(settings) = open() else {
        tracing::warn!(
            "没有 {SCHEMA}：快捷键只用合成器的内置默认表。\
             开发时先 `. scripts/env.sh`（它会设 GSETTINGS_SCHEMA_DIR）"
        );
        return;
    };

    seed_from_gnome(&settings);
    push(&client, &settings);

    // 我们自己写的时候不要再触发一轮下发
    let pushing = Rc::new(Cell::new(false));
    let client_for_signal = client;
    settings.connect_changed(None::<&str>, move |settings, key| {
        if pushing.get() || key == "seeded" {
            return;
        }
        tracing::debug!(key, "快捷键变化：重新下发");
        client_for_signal.request(&Request::SetKeybindings { bindings: read(settings) });
    });
}

fn push(client: &Client, settings: &gio::Settings) {
    let bindings = read(settings);
    let configured = bindings.iter().filter(|binding| !binding.accels.is_empty()).count();
    tracing::info!(configured, total = bindings.len(), "快捷键表已下发");
    client.request(&Request::SetKeybindings { bindings });
}

fn read(settings: &gio::Settings) -> Vec<KeyBinding> {
    ACTIONS
        .iter()
        .map(|action| KeyBinding {
            action: action.id().to_string(),
            // 空列表 = 用户主动解绑（合成器不会退化成默认值）
            accels: settings.value(action.id()).get::<Vec<String>>().unwrap_or_default(),
        })
        .collect()
}

/// 只继承"用户在 GNOME 里改过"的值，然后打上标记，永远只做一次。
fn seed_from_gnome(our: &gio::Settings) {
    let supports_seed =
        our.settings_schema().map(|schema| schema.has_key("seeded")).unwrap_or(false);
    if !supports_seed || our.boolean("seeded") {
        return;
    }

    let mut inherited = 0usize;
    for action in ACTIONS {
        let Some((schema, key)) = action.gnome_source() else { continue };
        let Some(gnome) = open_schema(schema) else { continue };
        let Some(user_value) = gnome.user_value(key) else { continue };
        let accels: Vec<String> = user_value.get().unwrap_or_default();
        if accels.is_empty() {
            continue;
        }
        if let Err(err) = our.set_value(action.id(), &accels.to_variant()) {
            tracing::warn!(action = action.id(), %err, "继承快捷键失败");
            continue;
        }
        inherited += 1;
    }

    if let Err(err) = our.set_boolean("seeded", true) {
        tracing::warn!(%err, "写 seeded 标记失败（下次启动会再继承一次）");
    }
    tracing::info!(inherited, "已从 GNOME 继承快捷键（只取用户显式改过的）");
}

fn open() -> Option<gio::Settings> {
    open_schema(SCHEMA)
}

/// `gio::Settings::new` 在 schema 缺失时会 abort 进程，所以先 lookup。
fn open_schema(schema_id: &str) -> Option<gio::Settings> {
    let schema = gio::SettingsSchemaSource::default()?.lookup(schema_id, true)?;
    Some(gio::Settings::new_full(&schema, None::<&gio::SettingsBackend>, None))
}

#[cfg(test)]
mod tests {
    use mojia_settings_core::keymap::{KeyAction, ACTIONS_NOT_IN_GNOME};

    /// 只测纯数据映射：**不在这里读写真实 dconf**（会打乱正在用的桌面）。
    #[test]
    fn every_action_has_a_gnome_counterpart_or_is_deliberately_mojia_only() {
        let mojia_only: Vec<KeyAction> = ACTIONS_NOT_IN_GNOME.to_vec();
        for action in mojia_settings_core::keymap::ACTIONS {
            let has_source = action.gnome_source().is_some();
            let expected_mojia_only = mojia_only.contains(action);
            assert_eq!(
                has_source,
                !expected_mojia_only,
                "{} 的 gnome_source 与预期不一致",
                action.id()
            );
        }
    }
}
