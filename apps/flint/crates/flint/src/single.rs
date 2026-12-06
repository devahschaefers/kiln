//! One Flint at a time: two outbox workers draining one `ops` table could
//! send a message twice, so a second copy refuses to start. (The lock is
//! `kiln_core::single`'s.)

use kiln_core::single::{InstanceLock, LockError};
use std::path::Path;

/// Lock `<store>.gpui.lock` next to the store (`mail.db.gpui.lock`), for the
/// life of the process
pub fn acquire(db_path: &Path) -> Result<InstanceLock, String> {
    let lock_path = db_path.with_extension("db.gpui.lock");
    InstanceLock::acquire(&lock_path).map_err(|e| match e {
        LockError::Create { .. } => e.to_string(),
        LockError::Held | LockError::Lock(_) => "Flint is already running.".to_string(),
    })
}
