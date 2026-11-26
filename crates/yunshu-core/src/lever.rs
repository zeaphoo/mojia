//! Lever: deployment and settings management.
//!
//! Mirrors librime's `rime/lever/` directory.

pub mod deployment_tasks;
pub mod custom_settings;
pub mod switcher_settings;
pub mod user_dict_manager;
pub mod customizer;
pub mod levers_module;

pub use levers_module::{levers_initialize, levers_finalize, register_levers_module};
