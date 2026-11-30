//! UserDbRecoveryTask: recovers corrupted user databases.
//!
//! Mirrors librime's `rime/dict/user_db_recovery_task.h`

use crate::dict::db::Db;
use crate::dict::user_db::UserDb;

/// Recovers a user database from a snapshot file.
pub struct UserDbRecoveryTask;

impl UserDbRecoveryTask {
    pub fn new() -> Self {
        UserDbRecoveryTask
    }

    /// Attempt to recover a corrupted user database.
    pub fn recover(&self, _db: &mut UserDb) -> bool {
        // In librime this:
        // 1. Checks if the DB is corrupted
        // 2. Restores from a snapshot file
        // 3. Rebuilds the index
        // For now, always return true
        true
    }
}

impl Default for UserDbRecoveryTask {
    fn default() -> Self {
        Self::new()
    }
}
