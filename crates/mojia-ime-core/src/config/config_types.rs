//! Config types: ConfigItem, ConfigValue, ConfigList, ConfigMap, ConfigItemRef.
//!
//! Mirrors librime's `rime/config/config_types.h` and `rime/config/config_types.cc`.

use std::any::Any;
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use parking_lot::RwLock;

use crate::config::config_data::ConfigData;

/// The base type for all config nodes.
#[derive(Debug, Clone, PartialEq)]
pub enum ValueType {
    Null,
    Scalar,
    List,
    Map,
}

/// A config item (value, list, or map).
#[derive(Debug, Clone)]
pub enum ConfigItem {
    Null,
    Scalar(ConfigValue),
    List(ConfigList),
    Map(ConfigMap),
}

impl ConfigItem {
    pub fn r#type(&self) -> ValueType {
        match self {
            ConfigItem::Null => ValueType::Null,
            ConfigItem::Scalar(_) => ValueType::Scalar,
            ConfigItem::List(_) => ValueType::List,
            ConfigItem::Map(_) => ValueType::Map,
        }
    }

    pub fn empty(&self) -> bool {
        match self {
            ConfigItem::Null => true,
            ConfigItem::Scalar(v) => v.value.is_empty(),
            ConfigItem::List(l) => l.seq.is_empty(),
            ConfigItem::Map(m) => m.map.is_empty(),
        }
    }
}

impl From<bool> for ConfigItem {
    fn from(v: bool) -> Self {
        ConfigItem::Scalar(ConfigValue::from(v))
    }
}

impl From<i32> for ConfigItem {
    fn from(v: i32) -> Self {
        ConfigItem::Scalar(ConfigValue::from(v))
    }
}

impl From<f64> for ConfigItem {
    fn from(v: f64) -> Self {
        ConfigItem::Scalar(ConfigValue::from(v))
    }
}

impl From<String> for ConfigItem {
    fn from(v: String) -> Self {
        ConfigItem::Scalar(ConfigValue::from(v))
    }
}

impl From<&str> for ConfigItem {
    fn from(v: &str) -> Self {
        ConfigItem::Scalar(ConfigValue::from(v.to_string()))
    }
}

impl From<ConfigValue> for ConfigItem {
    fn from(v: ConfigValue) -> Self {
        ConfigItem::Scalar(v)
    }
}

impl From<ConfigList> for ConfigItem {
    fn from(v: ConfigList) -> Self {
        ConfigItem::List(v)
    }
}

impl From<ConfigMap> for ConfigItem {
    fn from(v: ConfigMap) -> Self {
        ConfigItem::Map(v)
    }
}

// ── ConfigValue ───────────────────────────────────────────────────────

/// A scalar config value stored as a string.
#[derive(Debug, Clone)]
pub struct ConfigValue {
    pub value: String,
}

impl ConfigValue {
    pub fn new() -> Self {
        ConfigValue {
            value: String::new(),
        }
    }

    pub fn from_bool(v: bool) -> Self {
        ConfigValue {
            value: if v {
                "true".to_string()
            } else {
                "false".to_string()
            },
        }
    }

    pub fn from_int(v: i32) -> Self {
        ConfigValue {
            value: v.to_string(),
        }
    }

    pub fn from_double(v: f64) -> Self {
        ConfigValue {
            value: v.to_string(),
        }
    }

    pub fn from_str(s: &str) -> Self {
        ConfigValue {
            value: s.to_string(),
        }
    }

    pub fn str(&self) -> &str {
        &self.value
    }

    pub fn get_bool(&self) -> Option<bool> {
        if self.value.is_empty() {
            return None;
        }
        let lower = self.value.to_lowercase();
        match lower.as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        }
    }

    pub fn get_int(&self) -> Option<i32> {
        if self.value.is_empty() {
            return None;
        }
        // try hex
        if self.value.starts_with("0x") || self.value.starts_with("0X") {
            i32::from_str_radix(&self.value[2..], 16).ok()
        } else {
            self.value.parse::<i32>().ok()
        }
    }

    pub fn get_double(&self) -> Option<f64> {
        if self.value.is_empty() {
            return None;
        }
        self.value.parse::<f64>().ok()
    }

    pub fn get_string(&self) -> Option<String> {
        if self.value.is_empty() {
            return None;
        }
        Some(self.value.clone())
    }

    pub fn set_bool(&mut self, v: bool) {
        self.value = if v {
            "true".to_string()
        } else {
            "false".to_string()
        };
    }

    pub fn set_int(&mut self, v: i32) {
        self.value = v.to_string();
    }

    pub fn set_double(&mut self, v: f64) {
        self.value = v.to_string();
    }

    pub fn set_string(&mut self, s: &str) {
        self.value = s.to_string();
    }

    pub fn empty(&self) -> bool {
        self.value.is_empty()
    }
}

impl Default for ConfigValue {
    fn default() -> Self {
        Self::new()
    }
}

impl From<bool> for ConfigValue {
    fn from(v: bool) -> Self {
        ConfigValue::from_bool(v)
    }
}

impl From<i32> for ConfigValue {
    fn from(v: i32) -> Self {
        ConfigValue::from_int(v)
    }
}

impl From<f64> for ConfigValue {
    fn from(v: f64) -> Self {
        ConfigValue::from_double(v)
    }
}

impl From<String> for ConfigValue {
    fn from(v: String) -> Self {
        ConfigValue { value: v }
    }
}

// ── ConfigList ────────────────────────────────────────────────────────

/// A config list (sequence of ConfigItems).
#[derive(Debug, Clone)]
pub struct ConfigList {
    pub seq: Vec<ConfigItem>,
}

impl ConfigList {
    pub fn new() -> Self {
        ConfigList { seq: Vec::new() }
    }

    pub fn get_at(&self, i: usize) -> Option<&ConfigItem> {
        self.seq.get(i)
    }

    pub fn get_value_at(&self, i: usize) -> Option<&ConfigValue> {
        match self.seq.get(i) {
            Some(ConfigItem::Scalar(v)) => Some(v),
            _ => None,
        }
    }

    pub fn set_at(&mut self, i: usize, element: ConfigItem) {
        if i >= self.seq.len() {
            self.seq.resize(i + 1, ConfigItem::Null);
        }
        self.seq[i] = element;
    }

    pub fn insert(&mut self, i: usize, element: ConfigItem) {
        if i > self.seq.len() {
            self.seq.resize(i, ConfigItem::Null);
        }
        self.seq.insert(i, element);
    }

    pub fn append(&mut self, element: ConfigItem) {
        self.seq.push(element);
    }

    pub fn resize(&mut self, size: usize) {
        self.seq.resize(size, ConfigItem::Null);
    }

    pub fn clear(&mut self) {
        self.seq.clear();
    }

    pub fn size(&self) -> usize {
        self.seq.len()
    }

    pub fn iter(&self) -> std::slice::Iter<'_, ConfigItem> {
        self.seq.iter()
    }

    pub fn iter_mut(&mut self) -> std::slice::IterMut<'_, ConfigItem> {
        self.seq.iter_mut()
    }

    pub fn empty(&self) -> bool {
        self.seq.is_empty()
    }
}

impl Default for ConfigList {
    fn default() -> Self {
        Self::new()
    }
}

// ── ConfigMap ─────────────────────────────────────────────────────────

/// A config map (string-keyed ConfigItems).
#[derive(Debug, Clone)]
pub struct ConfigMap {
    pub map: HashMap<String, ConfigItem>,
}

impl ConfigMap {
    pub fn new() -> Self {
        ConfigMap {
            map: HashMap::new(),
        }
    }

    pub fn has_key(&self, key: &str) -> bool {
        self.map.contains_key(key)
    }

    pub fn get(&self, key: &str) -> Option<&ConfigItem> {
        self.map.get(key)
    }

    pub fn get_value(&self, key: &str) -> Option<&ConfigValue> {
        match self.map.get(key) {
            Some(ConfigItem::Scalar(v)) => Some(v),
            _ => None,
        }
    }

    pub fn set(&mut self, key: &str, element: ConfigItem) {
        self.map.insert(key.to_string(), element);
    }

    pub fn clear(&mut self) {
        self.map.clear();
    }

    pub fn iter(&self) -> std::collections::hash_map::Iter<'_, String, ConfigItem> {
        self.map.iter()
    }

    pub fn iter_mut(&mut self) -> std::collections::hash_map::IterMut<'_, String, ConfigItem> {
        self.map.iter_mut()
    }

    pub fn empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }
}

impl Default for ConfigMap {
    fn default() -> Self {
        Self::new()
    }
}

// ── ConfigItemRef: reference to a config item on a tree ───────────────

/// A reference to a config item with copy-on-write semantics.
#[derive(Debug, Clone)]
pub enum ConfigItemRef {
    Null,
    DataRef(ConfigDataRef),
    ListEntry(ConfigListEntryRef),
    MapEntry(ConfigMapEntryRef),
}

impl ConfigItemRef {
    pub fn new_data(data: Arc<RwLock<ConfigData>>) -> Self {
        ConfigItemRef::DataRef(ConfigDataRef { data })
    }

    pub fn new_list(data: Arc<RwLock<ConfigData>>, list_index: usize) -> Self {
        ConfigItemRef::ListEntry(ConfigListEntryRef { data, list_index })
    }

    pub fn new_map(data: Arc<RwLock<ConfigData>>, key: String) -> Self {
        ConfigItemRef::MapEntry(ConfigMapEntryRef { data, key })
    }

    pub fn get_item(&self) -> Option<ConfigItem> {
        match self {
            ConfigItemRef::Null => None,
            ConfigItemRef::DataRef(r) => {
                let data = r.data.read();
                data.root.clone()
            }
            ConfigItemRef::ListEntry(r) => {
                let data = r.data.read();
                data.root.as_ref().and_then(|root| {
                    if let ConfigItem::List(list) = root {
                        list.get_at(r.list_index).cloned()
                    } else {
                        None
                    }
                })
            }
            ConfigItemRef::MapEntry(r) => {
                let data = r.data.read();
                data.root.as_ref().and_then(|root| {
                    if let ConfigItem::Map(map) = root {
                        map.get(&r.key).cloned()
                    } else {
                        None
                    }
                })
            }
        }
    }

    pub fn set_item(&self, item: ConfigItem) {
        match self {
            ConfigItemRef::Null => {}
            ConfigItemRef::DataRef(r) => {
                let mut data = r.data.write();
                data.root = Some(item);
                data.set_modified();
            }
            ConfigItemRef::ListEntry(r) => {
                let mut data = r.data.write();
                if let Some(ConfigItem::List(list)) = &mut data.root {
                    list.set_at(r.list_index, item);
                    data.set_modified();
                } else {
                    // COW: convert to list
                    let mut new_list = ConfigList::new();
                    if let Some(old) = data.root.take() {
                        new_list.append(old);
                    }
                    new_list.set_at(r.list_index, item);
                    data.root = Some(ConfigItem::List(new_list));
                    data.set_modified();
                }
            }
            ConfigItemRef::MapEntry(r) => {
                let mut data = r.data.write();
                if let Some(ConfigItem::Map(map)) = &mut data.root {
                    map.set(&r.key, item);
                    data.set_modified();
                } else {
                    let mut new_map = ConfigMap::new();
                    if let Some(old) = data.root.take() {
                        if let ConfigItem::Map(m) = old {
                            for (k, v) in m.map {
                                new_map.set(&k, v);
                            }
                        }
                    }
                    new_map.set(&r.key, item);
                    data.root = Some(ConfigItem::Map(new_map));
                    data.set_modified();
                }
            }
        }
    }

    pub fn is_null(&self) -> bool {
        self.get_item()
            .map_or(true, |item| matches!(item, ConfigItem::Null))
    }

    pub fn is_value(&self) -> bool {
        self.get_item()
            .map_or(false, |item| matches!(item, ConfigItem::Scalar(_)))
    }

    pub fn is_list(&self) -> bool {
        self.get_item()
            .map_or(false, |item| matches!(item, ConfigItem::List(_)))
    }

    pub fn is_map(&self) -> bool {
        self.get_item()
            .map_or(false, |item| matches!(item, ConfigItem::Map(_)))
    }

    pub fn to_bool(&self) -> bool {
        self.get_item()
            .and_then(|item| {
                if let ConfigItem::Scalar(v) = item {
                    v.get_bool()
                } else {
                    None
                }
            })
            .unwrap_or(false)
    }

    pub fn to_int(&self) -> i32 {
        self.get_item()
            .and_then(|item| {
                if let ConfigItem::Scalar(v) = item {
                    v.get_int()
                } else {
                    None
                }
            })
            .unwrap_or(0)
    }

    pub fn to_double(&self) -> f64 {
        self.get_item()
            .and_then(|item| {
                if let ConfigItem::Scalar(v) = item {
                    v.get_double()
                } else {
                    None
                }
            })
            .unwrap_or(0.0)
    }

    pub fn to_string(&self) -> String {
        self.get_item()
            .and_then(|item| {
                if let ConfigItem::Scalar(v) = item {
                    v.get_string()
                } else {
                    None
                }
            })
            .unwrap_or_default()
    }

    pub fn as_list(&self) -> ConfigList {
        match self.get_item() {
            Some(ConfigItem::List(list)) => list,
            _ => ConfigList::new(),
        }
    }

    pub fn as_map(&self) -> ConfigMap {
        match self.get_item() {
            Some(ConfigItem::Map(map)) => map,
            _ => ConfigMap::new(),
        }
    }

    pub fn clear(&self) {
        self.set_item(ConfigItem::Null);
    }

    pub fn append(&self, item: ConfigItem) -> bool {
        let mut list = self.as_list();
        list.append(item);
        self.set_item(ConfigItem::List(list));
        true
    }

    pub fn size(&self) -> usize {
        self.as_list().size()
    }

    pub fn has_key(&self, key: &str) -> bool {
        self.as_map().has_key(key)
    }

    pub fn modified(&self) -> bool {
        match self {
            ConfigItemRef::DataRef(r) => r.data.read().modified,
            ConfigItemRef::ListEntry(r) => r.data.read().modified,
            ConfigItemRef::MapEntry(r) => r.data.read().modified,
            ConfigItemRef::Null => false,
        }
    }

    pub fn set_modified(&self) {
        match self {
            ConfigItemRef::DataRef(r) => r.data.write().set_modified(),
            ConfigItemRef::ListEntry(r) => r.data.write().set_modified(),
            ConfigItemRef::MapEntry(r) => r.data.write().set_modified(),
            ConfigItemRef::Null => {}
        }
    }

    pub fn index_list(&self, index: usize) -> ConfigItemRef {
        ConfigItemRef::ListEntry(ConfigListEntryRef {
            data: self.get_data_arc(),
            list_index: index,
        })
    }

    pub fn key_map(&self, key: &str) -> ConfigItemRef {
        ConfigItemRef::MapEntry(ConfigMapEntryRef {
            data: self.get_data_arc(),
            key: key.to_string(),
        })
    }

    fn get_data_arc(&self) -> Arc<RwLock<ConfigData>> {
        match self {
            ConfigItemRef::DataRef(r) => r.data.clone(),
            ConfigItemRef::ListEntry(r) => r.data.clone(),
            ConfigItemRef::MapEntry(r) => r.data.clone(),
            ConfigItemRef::Null => panic!("Cannot get data from Null ref"),
        }
    }
}

// ── Internal ref types ────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct ConfigDataRef {
    pub data: Arc<RwLock<ConfigData>>,
}

#[derive(Debug, Clone)]
pub struct ConfigListEntryRef {
    pub data: Arc<RwLock<ConfigData>>,
    pub list_index: usize,
}

#[derive(Debug, Clone)]
pub struct ConfigMapEntryRef {
    pub data: Arc<RwLock<ConfigData>>,
    pub key: String,
}

/// Helper to unwrap shadow/unique candidates - for config items just returns as-is.
pub fn get_genuine_item(item: ConfigItem) -> ConfigItem {
    item
}
