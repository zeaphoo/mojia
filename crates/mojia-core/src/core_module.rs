//! Core module: registers fundamental components (config, schema).
//!
//! Mirrors librime's `rime/core_module.cc`.

use crate::registry::Registry;

/// Initialize core components: config builders, config loaders, schema.
pub fn core_initialize() {
    log::info!("registering core components.");

    let mut reg = Registry::instance().write();

    // Register core config components:
    // - config_builder (with all plugins)
    // - config (deployed config)
    // - schema
    // - user_config

    // These are registered via the Registry as factories.
    // In the Rust implementation, the ConfigBuilder and ConfigLoader
    // are created directly rather than via the component system,
    // but we register them for compatibility.

    // Nothing specific to register beyond what setup.rs does.
    // This module exists for structural 1:1 mapping.
}

/// Finalize core components.
pub fn core_finalize() {
    // Registered components are cleaned up on drop
}

/// Register the core module with ModuleManager.
pub fn register_core_module() {
    use crate::module::{register_module, RimeModule};

    register_module(
        "core",
        RimeModule {
            module_name: "core".to_string(),
            initialize: Some(core_initialize),
            finalize: Some(core_finalize),
            get_api: None,
        },
    );
}
