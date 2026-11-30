//! CustomSettings: manages custom config patches.
//!
//! Mirrors librime's `rime/lever/custom_settings.h` and `rime/lever/custom_settings.cc`

use std::path::Path;

use crate::config::config_component::Config;
use crate::config::config_types::*;
use crate::deployer::Deployer;
use crate::signature::Signature;

/// Removes suffix from a string (like ".schema").
fn remove_suffix<'a>(input: &'a str, suffix: &str) -> &'a str {
    if input.ends_with(suffix) {
        &input[..input.len() - suffix.len()]
    } else {
        input
    }
}

/// Gets the custom config file path for a config id.
fn custom_config_file(config_id: &str) -> String {
    format!("{}.custom.yaml", remove_suffix(config_id, ".schema"))
}

/// Manages a config file with custom patches.
pub struct CustomSettings<'a> {
    deployer: &'a Deployer,
    config_id: String,
    generator_id: String,
    modified: bool,
    config: Config,
    custom_config: Config,
}

impl<'a> CustomSettings<'a> {
    pub fn new(deployer: &'a Deployer, config_id: &str, generator_id: &str) -> Self {
        CustomSettings {
            deployer,
            config_id: config_id.to_string(),
            generator_id: generator_id.to_string(),
            modified: false,
            config: Config::new(),
            custom_config: Config::new(),
        }
    }

    /// Load the config files.
    pub fn load(&mut self) -> bool {
        // Try staging dir first, then prebuilt
        let config_path = self
            .deployer
            .staging_dir
            .join(format!("{}.yaml", self.config_id));
        if !self.config.load_from_file(&config_path) {
            let prebuilt_path = self
                .deployer
                .prebuilt_data_dir
                .join(format!("{}.yaml", self.config_id));
            if !self.config.load_from_file(&prebuilt_path) {
                log::warn!("cannot find '{}.yaml'.", self.config_id);
            }
        }

        self.modified = false;
        let custom_path = self
            .deployer
            .user_data_dir
            .join(custom_config_file(&self.config_id));
        if !self.custom_config.load_from_file(&custom_path) {
            log::warn!(
                "cannot find '{}' in {:?}",
                custom_config_file(&self.config_id),
                custom_path
            );
            return false;
        }
        true
    }

    /// Save the custom config.
    pub fn save(&mut self) -> bool {
        if !self.modified {
            return false;
        }

        let signature = Signature::new(&self.generator_id, "customization");
        signature.sign(&self.custom_config, self.deployer);

        let custom_path = self
            .deployer
            .user_data_dir
            .join(custom_config_file(&self.config_id));
        self.custom_config.save_to_file(&custom_path);
        self.modified = false;
        true
    }

    /// Get a value from the config.
    pub fn get_value(&self, key: &str) -> Option<ConfigValue> {
        self.config.get_value(key)
    }

    /// Get a list from the config.
    pub fn get_list(&self, key: &str) -> Option<ConfigList> {
        self.config.get_list(key)
    }

    /// Get a map from the config.
    pub fn get_map(&self, key: &str) -> Option<ConfigMap> {
        self.config.get_map(key)
    }

    /// Customize a config key.
    pub fn customize(&mut self, key: &str, item: ConfigItem) -> bool {
        let mut patch = self.custom_config.get_map("patch").unwrap_or_default();
        patch.set(key, item);
        self.custom_config.set_item("patch", ConfigItem::Map(patch));
        self.modified = true;
        true
    }

    /// Check if this is the first run.
    pub fn is_first_run(&self) -> bool {
        !self.custom_config.is_null("patch")
    }

    /// Check if modified.
    pub fn is_modified(&self) -> bool {
        self.modified
    }

    /// Get the config.
    pub fn config(&self) -> &Config {
        &self.config
    }
}
