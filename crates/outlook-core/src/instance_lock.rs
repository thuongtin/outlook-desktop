//! Single owner of background work (sending, recovery) for one database.

use std::ffi::OsString;
use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};

/// Holds an exclusive OS lock on `<db>.lock` for as long as it is alive.
#[derive(Debug)]
pub struct InstanceLock {
    _file: File,
}

impl InstanceLock {
    pub fn path_for(db_path: &Path) -> PathBuf {
        let mut name = OsString::from(db_path.as_os_str());
        name.push(".lock");
        PathBuf::from(name)
    }

    /// Returns `Ok(None)` when another instance already holds the lock.
    pub fn try_acquire(db_path: &Path) -> io::Result<Option<Self>> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(Self::path_for(db_path))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self { _file: file })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(err)) => Err(err),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_handle_holds_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("vault.db");
        let first = InstanceLock::try_acquire(&db).unwrap();
        assert!(first.is_some());
        assert!(InstanceLock::try_acquire(&db).unwrap().is_none());
        drop(first);
        assert!(InstanceLock::try_acquire(&db).unwrap().is_some());
        assert_eq!(
            InstanceLock::path_for(&db),
            dir.path().join("vault.db.lock")
        );
    }
}
