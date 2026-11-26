//! Deployer: manages deployment tasks (dictionary rebuilds, workspace updates).
//!
//! Mirrors librime's `rime/deployer.h` and `rime/deployer.cc`

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::messenger::Messenger;

/// A deployment task that can be run by the Deployer.
pub trait DeploymentTask: Send + Sync {
    fn run(&mut self, deployer: &mut Deployer) -> bool;
}

/// Manages deployment: schema compilation, dictionary building, etc.
pub struct Deployer {
    // ── Paths (read-only after init) ──
    pub shared_data_dir: PathBuf,
    pub user_data_dir: PathBuf,
    pub prebuilt_data_dir: PathBuf,
    pub staging_dir: PathBuf,
    pub sync_dir: PathBuf,

    // ── Identity ──
    pub user_id: String,
    pub distribution_name: String,
    pub distribution_code_name: String,
    pub distribution_version: String,
    pub app_name: String,

    // ── Config ──
    pub backup_config_files: bool,

    // ── Internal ──
    pending_tasks: Mutex<VecDeque<Box<dyn DeploymentTask>>>,
    maintenance_mode: bool,
    pub messenger: Messenger,
}

impl Deployer {
    pub fn new() -> Self {
        Deployer {
            shared_data_dir: PathBuf::from("."),
            user_data_dir: PathBuf::from("."),
            prebuilt_data_dir: PathBuf::from("build"),
            staging_dir: PathBuf::from("build"),
            sync_dir: PathBuf::from("sync"),
            user_id: "unknown".to_string(),
            distribution_name: String::new(),
            distribution_code_name: String::new(),
            distribution_version: String::new(),
            app_name: String::new(),
            backup_config_files: true,
            pending_tasks: Mutex::new(VecDeque::new()),
            maintenance_mode: false,
            messenger: Messenger::new(),
        }
    }

    /// Run a task by name (in librime this uses the component system).
    pub fn run_task(&mut self, _task_name: &str, mut task: Box<dyn DeploymentTask>) -> bool {
        task.run(self)
    }

    /// Schedule a task.
    pub fn schedule_task(&mut self, task: Box<dyn DeploymentTask>) {
        let mut tasks = self.pending_tasks.lock().unwrap();
        tasks.push_back(task);
    }

    /// Get the next pending task.
    pub fn next_task(&mut self) -> Option<Box<dyn DeploymentTask>> {
        let mut tasks = self.pending_tasks.lock().unwrap();
        tasks.pop_front()
    }

    /// Check if there are pending tasks.
    pub fn has_pending_tasks(&self) -> bool {
        let tasks = self.pending_tasks.lock().unwrap();
        !tasks.is_empty()
    }

    /// Run all pending tasks.
    pub fn run(&mut self) -> bool {
        log::info!("running deployment tasks:");
        self.messenger.send("deploy", "start");
        let mut success = 0;
        let mut failure = 0;

        loop {
            if let Some(mut task) = self.next_task() {
                if task.run(self) {
                    success += 1;
                } else {
                    failure += 1;
                }
            } else {
                break;
            }
        }

        log::info!(
            "{} tasks ran: {} success, {} failure.",
            success + failure,
            success,
            failure
        );
        self.messenger.send(
            "deploy",
            if failure == 0 { "success" } else { "failure" },
        );
        failure == 0
    }

    /// Get the user data sync directory.
    pub fn user_data_sync_dir(&self) -> PathBuf {
        self.sync_dir.join(&self.user_id)
    }
}

impl Default for Deployer {
    fn default() -> Self {
        Self::new()
    }
}
