//! Unix socket in the data directory, mode 0600, same user only.

use std::fs;
use std::io;
use std::os::unix::fs::{FileTypeExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

use tokio::net::{UnixListener, UnixStream};

const SOCKET_FILE: &str = "mcp.sock";

pub(crate) struct Listener {
    inner: UnixListener,
    address: String,
}

impl Listener {
    pub fn bind(data_dir: &Path) -> io::Result<Self> {
        remove_stale(data_dir);
        let path = data_dir.join(SOCKET_FILE);
        let address = path
            .to_str()
            .ok_or_else(|| io::Error::other("data directory is not valid UTF-8"))?
            .to_owned();
        let inner = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        Ok(Self { inner, address })
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    pub async fn accept(&mut self) -> io::Result<UnixStream> {
        loop {
            let (stream, _) = self.inner.accept().await?;
            if same_user(stream.peer_cred()?.uid(), current_uid()) {
                return Ok(stream);
            }
            tracing::warn!("refused an mcp ipc connection from another user");
        }
    }
}

fn current_uid() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

fn same_user(peer: u32, own: u32) -> bool {
    peer == own
}

/// Only a socket is ever removed.
pub(crate) fn remove_stale(data_dir: &Path) {
    let path: PathBuf = data_dir.join(SOCKET_FILE);
    if fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_socket()) {
        let _ = fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_user_is_refused() {
        assert!(same_user(501, 501));
        assert!(!same_user(502, 501));
        assert!(!same_user(0, 501));
    }
}
