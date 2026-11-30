//! Levers module: registers deployment task components.
//!
//! Mirrors librime's `rime/lever/levers_module.cc`.

use crate::registry::Registry;

/// Initialize levers components (deployment tasks).
pub fn levers_initialize() {
    log::info!("registering levers components.");

    // Deployment tasks are available as types in lever/deployment_tasks.rs:
    // - DetectModifications
    // - InstallationUpdate
    // - WorkspaceUpdate
    // - SchemaUpdate
    // - ConfigFileUpdate
    // - PrebuildAllSchemas
    // - UserDictUpgrade
    // - CleanupTrash
    // - UserDictSync
    // - BackupConfigFiles
    // - CleanOldLogFiles

    // These are used by the Deployer directly, not through the Registry.
}

/// Finalize levers.
pub fn levers_finalize() {}

/// Get the levers API — exposes lever operations for external use.
pub fn levers_get_api() -> Option<Box<dyn std::any::Any>> {
    // In C++ librime, this returns a RimeLeversApi structure.
    // In Rust, the lever operations are available through the lever module directly.
    None
}

/// Register the levers module with ModuleManager.
pub fn register_levers_module() {
    use crate::module::{register_module, RimeModule};

    register_module(
        "levers",
        RimeModule {
            module_name: "levers".to_string(),
            initialize: Some(levers_initialize),
            finalize: Some(levers_finalize),
            get_api: Some(levers_get_api),
        },
    );
}
