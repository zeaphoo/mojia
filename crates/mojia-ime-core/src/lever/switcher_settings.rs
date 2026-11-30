//! SwitcherSettings: manages schema switching options.
//!
//! Mirrors librime's `rime/lever/switcher_settings.h`

use crate::config::config_component::Config;
use crate::deployer::Deployer;

/// Manages switcher options (hotkeys, save options, etc.).
pub struct SwitcherSettings {
    deployer: Option<Deployer>,
}

impl SwitcherSettings {
    pub fn new() -> Self {
        SwitcherSettings { deployer: None }
    }

    pub fn new_with_deployer(deployer: Deployer) -> Self {
        SwitcherSettings {
            deployer: Some(deployer),
        }
    }

    /// Load switcher settings from config.
    pub fn load_settings(&self, _config: &Config) {
        // Load hotkeys, save_options, etc.
    }

    /// Get hotkeys for schema switching.
    pub fn get_hotkeys(&self, _config: &Config) -> Vec<String> {
        vec!["Control+Shift+grave".to_string()]
    }

    /// Get options that should be saved.
    pub fn get_save_options(&self, _config: &Config) -> Vec<String> {
        Vec::new()
    }
}

impl Default for SwitcherSettings {
    fn default() -> Self {
        Self::new()
    }
}
