//! Config: configuration system.
//!
//! Mirrors librime's `rime/config.h` and `rime/config/config_component.h`.
//! Provides Config, ConfigData, ConfigValue, ConfigList, ConfigMap, ConfigItemRef.

pub mod config_types;
pub mod config_data;
pub mod config_compiler;
pub mod config_component;
pub mod config_cow_ref;

// Plugin files (implemented separately)
pub mod plugins;

pub use config_component::Config;
