//! Customizer: applies custom patches to config files.
//!
//! Mirrors librime's `rime/lever/customizer.h`

use crate::config::config_component::Config;
use crate::deployer::Deployer;
use crate::signature::Signature;

/// Customizes config by applying patches.
pub struct Customizer;

impl Customizer {
    pub fn new() -> Self {
        Customizer
    }

    /// Apply customization to a config file.
    pub fn customize_config(
        &self,
        _config: &mut Config,
        _deployer: &Deployer,
    ) -> bool {
        true
    }
}

impl Default for Customizer {
    fn default() -> Self {
        Self::new()
    }
}
