//! Config component: the public Config API and component infrastructure.
//!
//! Mirrors librime's `rime/config/config_component.h` and `rime/config/config_component.cc`
//!
//! NOTE: The component/module/registry system (Class<>) is simplified for Rust.
//! Config is a standalone struct wrapping ConfigData.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::RwLock;

use crate::config::config_compiler::{ConfigCompiler, ConfigResource};
use crate::config::config_data::ConfigData;
use crate::config::config_types::*;
use crate::config::plugins::ConfigCompilerPlugin;
use crate::resource::{ResourceResolver, ResourceType, FallbackResourceResolver};

/// The public Config API.
///
/// Wraps a ConfigData and provides path-based access to configuration values.
/// Mirrors librime's rime::Config.
pub struct Config {
    data: Arc<RwLock<ConfigData>>,
}

impl Config {
    /// Create a new empty Config.
    pub fn new() -> Self {
        Config {
            data: Arc::new(RwLock::new(ConfigData::new())),
        }
    }

    /// Create from existing ConfigData.
    pub fn from_data(data: ConfigData) -> Self {
        Config {
            data: Arc::new(RwLock::new(data)),
        }
    }

    /// Create from an Arc<ConfigData>.
    pub fn from_arc_data(data: Arc<RwLock<ConfigData>>) -> Self {
        Config { data }
    }

    /// Get the underlying ConfigData reference.
    pub fn data(&self) -> Arc<RwLock<ConfigData>> {
        self.data.clone()
    }

    /// Save to file.
    pub fn save(&self) -> bool {
        self.data.write().save()
    }

    /// Load from YAML string.
    pub fn load_from_str(&mut self, yaml: &str) -> bool {
        self.data.write().load_from_str(yaml)
    }

    /// Save to YAML string.
    pub fn save_to_string(&self) -> Option<String> {
        self.data.read().save_to_string()
    }

    /// Load from file with dependency resolution (__include, __patch).
    pub fn load_from_file(&mut self, file_path: &Path) -> bool {
        use crate::config::config_compiler::ConfigCompiler;
        let mut compiler = ConfigCompiler::new(None);
        let resource = compiler.compile(file_path.to_string_lossy().as_ref());
        let resource_id = resource.resource_id.clone();
        if resource.loaded {
            // Resolve all dependencies
            compiler.resolve_dependencies(&format!("{}:", resource_id));
            // Get the resolved resource
            if let Some(resolved) = compiler.get_compiled_resource(&resource_id) {
                *self.data.write() = resolved.data.clone();
                return true;
            }
        }
        // Fallback: load without resolution
        self.data.write().load_from_file(file_path, None)
    }

    /// Save to file.
    pub fn save_to_file(&self, file_path: &Path) -> bool {
        self.data.write().save_to_file(file_path)
    }

    /// Check if a path is null.
    pub fn is_null(&self, path: &str) -> bool {
        self.data
            .read()
            .traverse(path)
            .map(|item| matches!(item, ConfigItem::Null))
            .unwrap_or(true)
    }

    /// Check if a path is a value.
    pub fn is_value(&self, path: &str) -> bool {
        self.data
            .read()
            .traverse(path)
            .map(|item| matches!(item, ConfigItem::Scalar(_)))
            .unwrap_or(false)
    }

    /// Check if a path is a list.
    pub fn is_list(&self, path: &str) -> bool {
        self.data
            .read()
            .traverse(path)
            .map(|item| matches!(item, ConfigItem::List(_)))
            .unwrap_or(false)
    }

    /// Check if a path is a map.
    pub fn is_map(&self, path: &str) -> bool {
        self.data
            .read()
            .traverse(path)
            .map(|item| matches!(item, ConfigItem::Map(_)))
            .unwrap_or(false)
    }

    /// Get a bool at path.
    pub fn get_bool(&self, path: &str) -> Option<bool> {
        self.data
            .read()
            .traverse(path)
            .and_then(|item| {
                if let ConfigItem::Scalar(v) = item {
                    v.get_bool()
                } else {
                    None
                }
            })
    }

    /// Get an int at path.
    pub fn get_int(&self, path: &str) -> Option<i32> {
        self.data
            .read()
            .traverse(path)
            .and_then(|item| {
                if let ConfigItem::Scalar(v) = item {
                    v.get_int()
                } else {
                    None
                }
            })
    }

    /// Get a double at path.
    pub fn get_double(&self, path: &str) -> Option<f64> {
        self.data
            .read()
            .traverse(path)
            .and_then(|item| {
                if let ConfigItem::Scalar(v) = item {
                    v.get_double()
                } else {
                    None
                }
            })
    }

    /// Get a string at path.
    pub fn get_string(&self, path: &str) -> Option<String> {
        self.data
            .read()
            .traverse(path)
            .and_then(|item| {
                if let ConfigItem::Scalar(v) = item {
                    v.get_string()
                } else {
                    None
                }
            })
    }

    /// Get list size at path.
    pub fn get_list_size(&self, path: &str) -> usize {
        self.data
            .read()
            .traverse(path)
            .and_then(|item| {
                if let ConfigItem::List(list) = item {
                    Some(list.size())
                } else {
                    None
                }
            })
            .unwrap_or(0)
    }

    /// Get item at path.
    pub fn get_item(&self, path: &str) -> Option<ConfigItem> {
        self.data.read().traverse(path).cloned()
    }

    /// Get value at path.
    pub fn get_value(&self, path: &str) -> Option<ConfigValue> {
        self.data.read().traverse(path).and_then(|item| {
            if let ConfigItem::Scalar(v) = item {
                Some(v.clone())
            } else {
                None
            }
        })
    }

    /// Get list at path.
    pub fn get_list(&self, path: &str) -> Option<ConfigList> {
        self.data.read().traverse(path).and_then(|item| {
            if let ConfigItem::List(list) = item {
                Some(list.clone())
            } else {
                None
            }
        })
    }

    /// Get map at path.
    pub fn get_map(&self, path: &str) -> Option<ConfigMap> {
        self.data.read().traverse(path).and_then(|item| {
            if let ConfigItem::Map(map) = item {
                Some(map.clone())
            } else {
                None
            }
        })
    }

    /// Set bool at path.
    pub fn set_bool(&self, path: &str, value: bool) -> bool {
        self.set_item(path, ConfigItem::Scalar(ConfigValue::from_bool(value)))
    }

    /// Set int at path.
    pub fn set_int(&self, path: &str, value: i32) -> bool {
        self.set_item(path, ConfigItem::Scalar(ConfigValue::from_int(value)))
    }

    /// Set double at path.
    pub fn set_double(&self, path: &str, value: f64) -> bool {
        self.set_item(path, ConfigItem::Scalar(ConfigValue::from_double(value)))
    }

    /// Set string at path.
    pub fn set_string(&self, path: &str, value: &str) -> bool {
        self.set_item(path, ConfigItem::Scalar(ConfigValue::from_str(value)))
    }

    /// Set item at path.
    pub fn set_item(&self, path: &str, item: ConfigItem) -> bool {
        self.data.write().traverse_write(path, item)
    }

    /// Get a ConfigItemRef for path-based traversal.
    pub fn get_ref(&self, path: &str) -> ConfigItemRef {
        ConfigItemRef::DataRef(ConfigDataRef {
            data: self.data.clone(),
        })
    }

    /// Check if modified.
    pub fn modified(&self) -> bool {
        self.data.read().modified
    }
}

impl Default for Config {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Config {
    fn drop(&mut self) {
        // auto-save is handled by ConfigData::drop
    }
}

// ── ConfigComponent ───────────────────────────────────────────────────
// Simplified for Rust - no dynamic component system.

pub struct ConfigComponent {
    resource_resolver: Option<Box<dyn ResourceResolver>>,
    cache: HashMap<String, Arc<RwLock<ConfigData>>>,
}

impl ConfigComponent {
    pub fn new(resource_resolver: Option<Box<dyn ResourceResolver>>) -> Self {
        ConfigComponent {
            resource_resolver,
            cache: HashMap::new(),
        }
    }

    pub fn create(&mut self, file_name: &str) -> Config {
        let config_id = self
            .resource_resolver
            .as_ref()
            .map(|r| r.to_resource_id(file_name))
            .unwrap_or_else(|| file_name.to_string());

        if let Some(data) = self.cache.get(&config_id) {
            return Config::from_arc_data(data.clone());
        }

        let mut data = ConfigData::new();
        if let Some(resolver) = &self.resource_resolver {
            let resolved_path = resolver.resolve_path(&config_id);
            data.load_from_file(&resolved_path, None);
        }
        let arc = Arc::new(RwLock::new(data));
        self.cache.insert(config_id, arc.clone());
        Config::from_arc_data(arc)
    }
}

// ── ConfigLoader ──────────────────────────────────────────────────────

pub struct ConfigLoader {
    auto_save: bool,
}

impl ConfigLoader {
    pub fn new() -> Self {
        ConfigLoader { auto_save: false }
    }

    pub fn set_auto_save(&mut self, auto_save: bool) {
        self.auto_save = auto_save;
    }

    pub fn load_config(
        &self,
        resource_resolver: &dyn ResourceResolver,
        config_id: &str,
    ) -> ConfigData {
        let path = resource_resolver.resolve_path(config_id);
        let mut data = ConfigData::new();
        data.load_from_file(&path, None);
        data.auto_save = self.auto_save;
        data
    }
}

impl Default for ConfigLoader {
    fn default() -> Self {
        Self::new()
    }
}

// ── ConfigBuilder ─────────────────────────────────────────────────────

pub struct ConfigBuilder {
    plugins: Vec<Box<dyn ConfigCompilerPlugin>>,
}

impl ConfigBuilder {
    pub fn new() -> Self {
        ConfigBuilder { plugins: Vec::new() }
    }

    pub fn install_plugin(&mut self, plugin: Box<dyn ConfigCompilerPlugin>) {
        self.plugins.push(plugin);
    }

    pub fn load_config(
        &mut self,
        resource_resolver: &dyn ResourceResolver,
        config_id: &str,
    ) -> ConfigData {
        let mut compiler = ConfigCompiler::new(None);
        let resource = compiler.compile(config_id);
        resource.data
    }
}

impl Default for ConfigBuilder {
    fn default() -> Self {
        Self::new()
    }
}

// ── Resource provider types ───────────────────────────────────────────

pub struct ConfigResourceProvider;

impl ConfigResourceProvider {
    pub const fn default_resource_type() -> ResourceType {
        ResourceType {
            name: String::new(),
            prefix: String::new(),
            suffix: String::new(),
        }
    }
}

pub struct DeployedConfigResourceProvider;

impl DeployedConfigResourceProvider {
    pub const fn default_resource_type() -> ResourceType {
        ResourceType {
            name: String::new(),
            prefix: String::new(),
            suffix: String::new(),
        }
    }
}

pub struct UserConfigResourceProvider;

impl UserConfigResourceProvider {
    pub const fn default_resource_type() -> ResourceType {
        ResourceType {
            name: String::new(),
            prefix: String::new(),
            suffix: String::new(),
        }
    }
}
