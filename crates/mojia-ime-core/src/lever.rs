//! Lever: deployment and settings management.
//!
//! Mirrors librime's `rime/lever/` directory.

pub mod custom_settings;
pub mod customizer;
pub mod deployment_tasks;
pub mod levers_module;
pub mod switcher_settings;
pub mod user_dict_manager;

pub use levers_module::{levers_finalize, levers_initialize, register_levers_module};
