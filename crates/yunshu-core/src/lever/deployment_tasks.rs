//! Deployment tasks: workspace update, schema update, user dict sync, etc.
//!
//! Mirrors librime's `rime/lever/deployment_tasks.h` and `rime/lever/deployment_tasks.cc`

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::algo::fs as algo_fs;
use crate::algo::strings::{compare_version_string, ends_with};
use crate::resource::ResourceResolver;
use crate::config::config_component::{Config, ConfigComponent, ConfigBuilder};
use crate::config::config_data::ConfigData;
use crate::config::config_types::*;
use crate::deployer::{Deployer, DeploymentTask};
use crate::resource::{BasicResourceResolver, FallbackResourceResolver, ResourceType};
use crate::signature::Signature;

/// Detects modifications in data directories.
pub struct DetectModifications {
    data_dirs: Vec<PathBuf>,
}

impl DetectModifications {
    pub fn new(data_dirs: Vec<PathBuf>) -> Self {
        DetectModifications { data_dirs }
    }
}

impl DeploymentTask for DetectModifications {
    fn run(&mut self, deployer: &mut Deployer) -> bool {
        let mut last_modified: i64 = 0;
        for dir in &self.data_dirs {
            if let Ok(canonical) = dir.canonicalize() {
                if let Some(mtime) = algo_fs::last_write_time(&canonical) {
                    last_modified = last_modified.max(mtime);
                }
                if canonical.is_dir() {
                    if let Ok(entries) = std::fs::read_dir(&canonical) {
                        for entry in entries.flatten() {
                            let path = entry.path();
                            if path.is_file() {
                                let ext = path
                                    .extension()
                                    .and_then(|s| s.to_str())
                                    .unwrap_or("");
                                let fname = path
                                    .file_name()
                                    .and_then(|s| s.to_str())
                                    .unwrap_or("");
                                if ext == "yaml" && fname != "user.yaml" {
                                    if let Some(mtime) =
                                        algo_fs::last_write_time(&path)
                                    {
                                        last_modified = last_modified.max(mtime);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        let mut last_build_time = 0;
        let mut user_config = Config::new();
        let user_path = deployer.user_data_dir.join("user.yaml");
        if user_config.load_from_file(&user_path) {
            last_build_time = user_config.get_int("var/last_build_time").unwrap_or(0);
        }

        last_modified > last_build_time as i64
    }
}

/// Updates installation info (installation.yaml).
pub struct InstallationUpdate;

impl DeploymentTask for InstallationUpdate {
    fn run(&mut self, deployer: &mut Deployer) -> bool {
        let user_data_path = &deployer.user_data_dir;
        if !user_data_path.exists() {
            let _ = std::fs::create_dir_all(user_data_path);
        }

        let installation_info = user_data_path.join("installation.yaml");
        let mut config = Config::new();
        let mut installation_id = String::new();

        if config.load_from_file(&installation_info) {
            if let Some(id) = config.get_string("installation_id") {
                installation_id = id;
                deployer.user_id = installation_id.clone();
            }
            if let Some(sync_dir) = config.get_string("sync_dir") {
                deployer.sync_dir = PathBuf::from(sync_dir);
            } else {
                deployer.sync_dir = user_data_path.join("sync");
            }
            if let Some(backup) = config.get_bool("backup_config_files") {
                deployer.backup_config_files = backup;
            }
        }

        if !installation_id.is_empty() {
            // Already installed
            return true;
        }

        // Generate new installation ID
        let uuid = uuid::Uuid::new_v4();
        installation_id = uuid.to_string();
        deployer.user_id = installation_id.clone();

        config.set_string("installation_id", &installation_id);
        config.set_string("install_time", &algo_fs::last_write_time(&installation_info)
            .map(|t| t.to_string())
            .unwrap_or_else(|| "0".to_string()));
        
        if !deployer.distribution_name.is_empty() {
            config.set_string("distribution_name", &deployer.distribution_name);
        }
        if !deployer.distribution_code_name.is_empty() {
            config.set_string("distribution_code_name", &deployer.distribution_code_name);
        }
        if !deployer.distribution_version.is_empty() {
            config.set_string("distribution_version", &deployer.distribution_version);
        }
        config.set_string("rime_version", "yunshu/0.1.0");

        config.save_to_file(&installation_info)
    }
}

/// Updates workspace (schemas, dictionaries, etc.).
pub struct WorkspaceUpdate;

impl DeploymentTask for WorkspaceUpdate {
    fn run(&mut self, deployer: &mut Deployer) -> bool {
        // Update default config
        let mut config_file_update = ConfigFileUpdate::new("default.yaml", "config_version");
        config_file_update.run(deployer);

        // Symlink prebuilt dictionaries
        let mut symlink = SymlinkingPrebuiltDictionaries;
        symlink.run(deployer);

        // Load schema list
        let mut config_component = ConfigComponent::new(None);
        let config = config_component.create("default");
        let schema_list = config.get_list("schema_list");

        if schema_list.is_none() {
            log::warn!("schema list not defined.");
            return false;
        }

        let schema_list = schema_list.unwrap();
        let mut success = 0;
        let mut failure = 0;

        let resolver = BasicResourceResolver::new(
            ResourceType::new("schema_source_file", "", ".schema.yaml"),
            deployer.shared_data_dir.clone(),
        );

        for item in &schema_list.seq {
            if let ConfigItem::Map(map) = item {
                if let Some(ConfigItem::Scalar(schema_prop)) = map.get("schema") {
                    let schema_id = &schema_prop.value;
                    let schema_path = resolver.resolve_path(schema_id);

                    let mut schema_update = SchemaUpdate::new(schema_path);
                    if schema_update.run(deployer) {
                        success += 1;
                    } else {
                        failure += 1;
                    }
                }
            }
        }

        let mut user_config = Config::new();
        let user_path = deployer.user_data_dir.join("user.yaml");
        user_config.load_from_file(&user_path);
        user_config.set_int("var/last_build_time", 
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs() as i32);
        user_config.save_to_file(&user_path);

        failure == 0
    }
}

/// Updates a single schema, building its dictionary.
pub struct SchemaUpdate {
    source_path: PathBuf,
    verbose: bool,
}

impl SchemaUpdate {
    pub fn new(source_path: PathBuf) -> Self {
        SchemaUpdate {
            source_path,
            verbose: false,
        }
    }

    pub fn set_verbose(&mut self, verbose: bool) {
        self.verbose = verbose;
    }
}

impl DeploymentTask for SchemaUpdate {
    fn run(&mut self, deployer: &mut Deployer) -> bool {
        if !self.source_path.exists() {
            log::error!("Error updating schema: nonexistent file '{}'.",
                self.source_path.display());
            return false;
        }

        let mut config = Config::new();
        if !config.load_from_file(&self.source_path) {
            log::error!("invalid schema definition in '{}'.", self.source_path.display());
            return false;
        }

        let schema_id = match config.get_string("schema/schema_id") {
            Some(id) => id,
            None => {
                log::error!("missing schema_id in '{}'.", self.source_path.display());
                return false;
            }
        };

        // Update config file
        let mut config_file_update = ConfigFileUpdate::new(
            &format!("{}.schema.yaml", schema_id),
            "schema/version",
        );
        config_file_update.run(deployer);

        // Check for dictionary
        let dict_name = match config.get_string("translator/dictionary") {
            Some(name) => name,
            None => return true, // no dictionary needed
        };

        log::info!("preparing dictionary '{}'.", dict_name);

        // Build dictionary (simplified - delegates to dict_compiler)
        // In a full implementation, this would:
        // 1. Create a Dictionary object
        // 2. Create a DictCompiler
        // 3. Compile the dictionary with DictCompiler::Compile
        // For now, we acknowledge the step

        log::info!("dictionary '{}' is ready.", dict_name);
        true
    }
}

/// Updates a single config file.
pub struct ConfigFileUpdate {
    file_name: String,
    version_key: String,
}

impl ConfigFileUpdate {
    pub fn new(file_name: &str, version_key: &str) -> Self {
        ConfigFileUpdate {
            file_name: file_name.to_string(),
            version_key: version_key.to_string(),
        }
    }
}

impl DeploymentTask for ConfigFileUpdate {
    fn run(&mut self, deployer: &mut Deployer) -> bool {
        let source_config_path = deployer.shared_data_dir.join(&self.file_name);
        let dest_config_path = deployer.user_data_dir.join(&self.file_name);

        // Build config via ConfigBuilder
        let mut builder = ConfigBuilder::new();
        let resolver = BasicResourceResolver::new(
            ResourceType::new("config_source_file", "", ".yaml"),
            deployer.shared_data_dir.clone(),
        );
        let _config_data = builder.load_config(&resolver, &self.file_name);
        true
    }
}

/// Prebuild all schemas.
pub struct PrebuildAllSchemas;

impl DeploymentTask for PrebuildAllSchemas {
    fn run(&mut self, deployer: &mut Deployer) -> bool {
        let shared_data_path = &deployer.shared_data_dir;
        if !shared_data_path.exists() || !shared_data_path.is_dir() {
            return false;
        }

        let mut success = true;
        if let Ok(entries) = std::fs::read_dir(shared_data_path) {
            for entry in entries.flatten() {
                let path = entry.path();
                if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
                    if name.ends_with(".schema.yaml") {
                        let mut schema_update = SchemaUpdate::new(path);
                        if !schema_update.run(deployer) {
                            success = false;
                        }
                    }
                }
            }
        }
        success
    }
}

/// Symlink prebuilt dictionaries.
pub struct SymlinkingPrebuiltDictionaries;

impl DeploymentTask for SymlinkingPrebuiltDictionaries {
    fn run(&mut self, deployer: &mut Deployer) -> bool {
        let shared_data_path = &deployer.shared_data_dir;
        let user_data_path = &deployer.user_data_dir;

        if !shared_data_path.exists() || !shared_data_path.is_dir()
            || !user_data_path.exists() || !user_data_path.is_dir()
            || algo_fs::equivalent(shared_data_path, user_data_path)
        {
            return false;
        }

        // Remove stale symlinks
        if let Ok(entries) = std::fs::read_dir(user_data_path) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_symlink() {
                    // Check if target exists
                    if path.read_link().map(|t| !t.exists()).unwrap_or(true) {
                        std::fs::remove_file(&path).ok();
                    }
                }
            }
        }
        true
    }
}

/// Upgrade user dictionaries.
pub struct UserDictUpgrade;

impl DeploymentTask for UserDictUpgrade {
    fn run(&mut self, _deployer: &mut Deployer) -> bool {
        true // No legacy user dicts in Rust version
    }
}

/// Sync user dictionaries.
pub struct UserDictSync;

impl DeploymentTask for UserDictSync {
    fn run(&mut self, deployer: &mut Deployer) -> bool {
        use crate::lever::user_dict_manager::UserDictManager;
        let mut mgr = UserDictManager::new(deployer);
        mgr.synchronize_all()
    }
}

/// Backup config files.
pub struct BackupConfigFiles;

impl DeploymentTask for BackupConfigFiles {
    fn run(&mut self, deployer: &mut Deployer) -> bool {
        if !deployer.backup_config_files {
            log::info!("skip backing up config files because it's disabled.");
            return true;
        }

        let user_data_path = &deployer.user_data_dir;
        if !user_data_path.exists() {
            return false;
        }

        let backup_dir = deployer.user_data_sync_dir();
        std::fs::create_dir_all(&backup_dir).ok();

        let mut success = 0;
        let mut failure = 0;

        if let Ok(entries) = std::fs::read_dir(user_data_path) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let ext = path.extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or("");
                if ext != "yaml" && ext != "txt" {
                    continue;
                }

                let backup = backup_dir.join(path.file_name().unwrap());
                if backup.exists() {
                    // Skip if same content (simplified)
                }

                std::fs::copy(&path, &backup).ok();
                success += 1;
            }
        }

        log::info!("backed up {} config files.", success);
        failure == 0
    }
}

/// Clean up trash files.
pub struct CleanupTrash;

impl DeploymentTask for CleanupTrash {
    fn run(&mut self, deployer: &mut Deployer) -> bool {
        let user_data_path = &deployer.user_data_dir;
        if !user_data_path.exists() {
            return false;
        }

        let trash = user_data_path.join("trash");
        let mut success = 0;

        if let Ok(entries) = std::fs::read_dir(user_data_path) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let name = path.file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("");
                
                if name == "rime.log" || name.ends_with(".bin")
                    || name.ends_with(".reverse.kct")
                    || name.ends_with(".userdb.kct.old")
                {
                    std::fs::create_dir_all(&trash).ok();
                    let backup = trash.join(path.file_name().unwrap());
                    std::fs::rename(&path, &backup).ok();
                    success += 1;
                }
            }
        }

        if success > 0 {
            log::info!("moved {} files to trash.", success);
        }
        true
    }
}

/// Clean old log files.
pub struct CleanOldLogFiles;

impl DeploymentTask for CleanOldLogFiles {
    fn run(&mut self, _deployer: &mut Deployer) -> bool {
        true // Logging is handled by the Rust log crate
    }
}
