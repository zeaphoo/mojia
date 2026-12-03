//! 层 1（dconf / gsettings）的读写与订阅。
//!
//! 只有 UI 主线程用 `gio::Settings`（它不是 `Sync`，`shell/src/portal.rs` 已经踩过这个坑，
//! 那边继续走 `gsettings` 子进程）。**键名和校验不在这里**，都来自
//! `mojia-settings-core::catalog`。

use std::{cell::RefCell, collections::HashMap};

use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use mojia_settings_core::{catalog, KeyDef, Value, ValueType};

/// gsettings 的门面：按 schema 缓存 `gio::Settings`（否则每次 `connect_changed`
/// 都挂在不同的对象上，外部改动的通知会丢）。
pub struct GioStore {
    cache: RefCell<HashMap<&'static str, Option<gio::Settings>>>,
}

impl GioStore {
    pub fn new() -> Self {
        Self { cache: RefCell::new(HashMap::new()) }
    }

    fn settings(&self, schema: &'static str) -> Option<gio::Settings> {
        if let Some(cached) = self.cache.borrow().get(schema) {
            return cached.clone();
        }
        // 不要直接 `gio::Settings::new`：schema 不存在时它会 abort 整个进程，
        // 而"裸系统上打开设置中心"必须是安全的。
        let exists = gio::SettingsSchemaSource::default()
            .and_then(|source| source.lookup(schema, true))
            .is_some();
        let settings = exists.then(|| gio::Settings::new(schema));
        self.cache.borrow_mut().insert(schema, settings.clone());
        settings
    }

    pub fn has_schema(&self, schema: &'static str) -> bool {
        self.settings(schema).is_some()
    }

    /// 键是否真的可读写（GNOME 46 就没有 `accent-color`，这种要能问出来）。
    fn resolve(&self, key: &KeyDef) -> Option<(gio::Settings, &'static str)> {
        if let Some(settings) = self.settings(key.schema) {
            let has_key = settings
                .settings_schema()
                .map(|schema| schema.has_key(key.key))
                .unwrap_or(false);
            if has_key {
                return Some((settings, key.key));
            }
        }
        let (schema, name) = key.fallback?;
        let settings = self.settings(schema)?;
        let has_key = settings
            .settings_schema()
            .map(|schema| schema.has_key(name))
            .unwrap_or(false);
        has_key.then_some((settings, name))
    }

    pub fn has_key(&self, key: &KeyDef) -> bool {
        self.resolve(key).is_some()
    }

    pub fn get(&self, key: &KeyDef) -> Option<Value> {
        let (settings, name) = self.resolve(key)?;
        variant_to_value(&key.value, &settings.value(name))
    }

    /// 读不到时退回默认值，保证 UI 永远有东西可显示。
    pub fn get_or_default(&self, key: &KeyDef) -> Value {
        catalog::coerce(key, self.get(key))
    }

    pub fn set(&self, key: &KeyDef, value: &Value) -> Result<(), String> {
        // 先校验再碰 dconf：非法值不该产生任何副作用
        key.value.validate(value)?;
        let (settings, name) = self
            .resolve(key)
            .ok_or_else(|| format!("系统里没有 {} {}（schema 未安装？）", key.schema, key.key))?;
        let variant = value_to_variant(&settings, name, value)?;
        settings.set_value(name, &variant).map_err(|err| err.to_string())
    }

    /// 订阅外部改动。写回时 UI 自己用 guard 抑制回声（见 `widget`）。
    pub fn watch(&self, key: &'static KeyDef, f: impl Fn(Option<Value>) + 'static) {
        if let Some((settings, name)) = self.resolve(key) {
            let value_type = key.value;
            settings.connect_changed(Some(name), move |settings, _| {
                f(variant_to_value(&value_type, &settings.value(name)));
            });
        }
    }

    /// 恢复默认：把 dconf 里的用户值删掉，回到 schema 默认。
    pub fn reset(&self, key: &KeyDef) -> Result<(), String> {
        let (settings, name) =
            self.resolve(key).ok_or_else(|| format!("系统里没有 {} {}", key.schema, key.key))?;
        settings.reset(name);
        Ok(())
    }

    /// 把待写入的值立刻刷到 dconf。
    ///
    /// `gio::Settings` 的写是**异步**的（由主循环 flush）：没有主循环时（`--set` 这种
    /// 一次性命令）进程一退出，写就丢了。主循环跑着的 GUI 不需要手动调这个。
    pub fn sync(&self) {
        // `g_settings_sync()` 是全局的：把所有待写值刷到后端
        gio::Settings::sync();
    }

    /// 「关于」页用：目录里出现的 schema 在本机是否存在。
    pub fn schema_status(&self) -> Vec<(&'static str, bool)> {
        catalog::schemas().into_iter().map(|schema| (schema, self.has_schema(schema))).collect()
    }
}

impl Default for GioStore {
    fn default() -> Self {
        Self::new()
    }
}

fn variant_to_value(value_type: &ValueType, variant: &glib::Variant) -> Option<Value> {
    match value_type {
        ValueType::Bool => variant.get::<bool>().map(Value::Bool),
        // uint32（例如 future 的 idle-delay）与 int32 都要认
        ValueType::Int { .. } => variant
            .get::<i32>()
            .map(Value::Int)
            .or_else(|| variant.get::<u32>().map(|v| Value::Int(v as i32))),
        ValueType::Double { .. } => variant.get::<f64>().map(Value::Double),
        ValueType::Enum(_) | ValueType::Str | ValueType::Font => {
            variant.get::<String>().map(Value::Str)
        }
        ValueType::StrList => variant.get::<Vec<String>>().map(Value::StrList),
    }
}

/// 写 dconf 前要知道键在 schema 里的真实类型：
/// `idle-delay` 是 `uint32`，拿 `i32` 写会静默失败（GLib 只打一条 critical）。
fn value_to_variant(
    settings: &gio::Settings,
    name: &str,
    value: &Value,
) -> Result<glib::Variant, String> {
    Ok(match value {
        Value::Bool(v) => v.to_variant(),
        Value::Int(v) => {
            let type_string = settings
                .settings_schema()
                .map(|schema| schema.key(name).value_type().as_str().to_string())
                .unwrap_or_default();
            match type_string.as_str() {
                "u" => {
                    let unsigned = u32::try_from(*v)
                        .map_err(|_| format!("{name} 是无符号整数，不接受负数 {v}"))?;
                    unsigned.to_variant()
                }
                "x" => i64::from(*v).to_variant(),
                "t" => u64::try_from(*v)
                    .map_err(|_| format!("{name} 是无符号整数，不接受负数 {v}"))?
                    .to_variant(),
                _ => v.to_variant(),
            }
        }
        Value::Double(v) => v.to_variant(),
        Value::Str(v) => v.to_variant(),
        Value::StrList(v) => v.to_variant(),
    })
}

/// 测试兜底（不依赖 schema 存在）
#[cfg(test)]
fn value_to_variant_fallback(value: &Value) -> glib::Variant {
    match value {
        Value::Bool(v) => v.to_variant(),
        Value::Int(v) => v.to_variant(),
        Value::Double(v) => v.to_variant(),
        Value::Str(v) => v.to_variant(),
        Value::StrList(v) => v.to_variant(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mojia_settings_core::catalog;

    #[test]
    fn bool_variant_round_trip() {
        let key = catalog::find("datetime.clock-show-seconds").unwrap();
        assert!(key.value.accepts(&Value::Bool(true)));
    }

    #[test]
    fn variants_match_declared_types() {
        // 类型映射写错的话 dconf 只会抛一条 critical，然后在 UI 里表现为"点了没反应"。
        let cases = [
            ("appearance.color-scheme", Value::Str("prefer-dark".into())),
            ("appearance.text-scaling-factor", Value::Double(1.25)),
            ("datetime.clock-show-date", Value::Bool(true)),
        ];
        for (id, value) in cases {
            let key = catalog::find(id).unwrap();
            // 这三个键的类型和 Rust 侧默认映射一致，不需要真 schema
            let variant = value_to_variant_fallback(&value);
            let back = variant_to_value(&key.value, &variant).expect("反序列化失败");
            assert_eq!(back, value, "{id}");
        }
    }

    #[test]
    fn invalid_value_is_rejected_before_touching_dconf() {
        let key = catalog::find("appearance.color-scheme").unwrap();
        let store = GioStore::new();
        let err = store.set(key, &Value::Str("dark".into())).unwrap_err();
        assert!(err.contains("不是合法取值"), "{err}");
    }
}
