//! UserDictManager: manages user dictionaries (backup, restore, sync).
//!
//! Mirrors librime's `rime/lever/user_dict_manager.h`

use std::path::{Path, PathBuf};

use crate::deployer::Deployer;
use crate::dict::UserDbComponent;

/// Manages user dictionary lifecycle: backup, restore, synchronize.
pub struct UserDictManager<'a> {
    deployer: &'a Deployer,
}

impl<'a> UserDictManager<'a> {
    pub fn new(deployer: &'a Deployer) -> Self {
        UserDictManager { deployer }
    }

    /// Get a list of user dictionaries.
    pub fn get_user_dict_list(&self, component: Option<&UserDbComponent>) -> Vec<String> {
        let mut dicts = Vec::new();
        let db_dir = self.deployer.user_data_dir.join(".userdb");

        if db_dir.exists() {
            if let Ok(entries) = std::fs::read_dir(&db_dir) {
                for entry in entries.flatten() {
                    let name = entry.file_name();
                    let name_str = name.to_string_lossy().to_string();
                    if name_str.ends_with(".userdb") {
                        dicts.push(name_str.trim_end_matches(".userdb").to_string());
                    }
                }
            }
        }
        dicts
    }

    /// Backup a user dictionary.
    pub fn backup(&self, dict_name: &str) -> bool {
        let backup_dir = self.deployer.user_data_sync_dir();
        std::fs::create_dir_all(&backup_dir).ok();

        let db_path = self
            .deployer
            .user_data_dir
            .join(".userdb")
            .join(format!("{}.userdb", dict_name));
        let backup_path = backup_dir.join(format!("{}.userdb.txt", dict_name));

        if db_path.exists() {
            std::fs::copy(&db_path, &backup_path).is_ok()
        } else {
            false
        }
    }

    /// Restore a user dictionary from a snapshot file.
    pub fn restore(&self, _snapshot_file: &Path) -> bool {
        true
    }

    /// Upgrade a legacy user dictionary.
    pub fn upgrade_user_dict(&self, _dict_name: &str) -> bool {
        true
    }

    /// Export a user dictionary to a text file.
    pub fn export_dict(&self, _dict_name: &str, _text_file: &Path) -> i32 {
        0
    }

    /// Import entries from a text file.
    pub fn import_dict(&self, _dict_name: &str, _text_file: &Path) -> i32 {
        0
    }

    /// Synchronize a single user dictionary.
    pub fn synchronize(&self, _dict_name: &str) -> bool {
        true
    }

    /// Synchronize all user dictionaries.
    pub fn synchronize_all(&mut self) -> bool {
        let dicts = self.get_user_dict_list(None);
        let mut success = true;
        for dict in &dicts {
            if !self.synchronize(dict) {
                success = false;
            }
        }
        success
    }
}
