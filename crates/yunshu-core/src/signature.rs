//! Signature: signs config files with version/timestamp metadata.
//!
//! Mirrors librime's `rime/signature.h` and `rime/signature.cc`

use std::time::{SystemTime, UNIX_EPOCH};

use crate::config::config_component::Config;
use crate::deployer::Deployer;

/// Signs config files with generator info, timestamps, and distribution info.
pub struct Signature {
    generator: String,
    key: String,
}

impl Signature {
    /// Create a signature with the given generator name and config key.
    pub fn new(generator: &str, key: &str) -> Self {
        Signature {
            generator: generator.to_string(),
            key: key.to_string(),
        }
    }

    /// Create a default signature for a generator.
    pub fn new_default(generator: &str) -> Self {
        Signature {
            generator: generator.to_string(),
            key: "signature".to_string(),
        }
    }

    /// Sign the given config with metadata from deployer.
    pub fn sign(&self, config: &Config, deployer: &Deployer) -> bool {
        let key_path = |sub: &str| -> String {
            if self.key.is_empty() {
                sub.to_string()
            } else {
                format!("{}/{}", self.key, sub)
            }
        };

        config.set_string(&key_path("generator"), &self.generator);

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let time_str = format!("{}", now.as_secs());
        config.set_string(&key_path("modified_time"), &time_str);

        if !deployer.distribution_code_name.is_empty() {
            config.set_string(
                &key_path("distribution_code_name"),
                &deployer.distribution_code_name,
            );
        }

        if !deployer.distribution_version.is_empty() {
            config.set_string(
                &key_path("distribution_version"),
                &deployer.distribution_version,
            );
        }

        config.set_string(&key_path("rime_version"), "yunshu/0.1.0");
        true
    }
}
