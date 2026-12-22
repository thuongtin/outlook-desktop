//! The per-launch token and the file that tells the sidecar where to connect.

use std::fs;
use std::io::{self, Write as _};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::protocol::PROTOCOL_VERSION;

pub const ENDPOINT_FILE: &str = "mcp-ipc.json";

#[derive(Serialize, Deserialize)]
pub(crate) struct Endpoint {
    pub v: u32,
    pub address: String,
    pub token: String,
}

pub(crate) fn random_hex<const N: usize>() -> io::Result<String> {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).map_err(|_| io::Error::other("no system randomness"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Takes the same time wherever the first difference is.
pub(crate) fn tokens_match(expected: &str, given: &str) -> bool {
    let (a, b) = (expected.as_bytes(), given.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Writes the file under a temporary name, readable by the owner only, then
/// renames it over the old one.
pub(crate) fn write_endpoint(data_dir: &Path, address: &str, token: &str) -> io::Result<()> {
    let endpoint = Endpoint {
        v: PROTOCOL_VERSION,
        address: address.to_owned(),
        token: token.to_owned(),
    };
    let json = serde_json::to_vec(&endpoint).map_err(io::Error::other)?;
    let temp = data_dir.join(format!("{ENDPOINT_FILE}.tmp-{}", random_hex::<8>()?));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let result = options
        .open(&temp)
        .and_then(|mut file| file.write_all(&json))
        .and_then(|()| fs::rename(&temp, data_dir.join(ENDPOINT_FILE)));
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

pub(crate) fn remove_endpoint(data_dir: &Path) {
    let _ = fs::remove_file(data_dir.join(ENDPOINT_FILE));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_exact_token_matches() {
        assert!(tokens_match("abc123", "abc123"));
        for wrong in ["", "abc12", "abc1234", "abc124", "ABC123"] {
            assert!(!tokens_match("abc123", wrong), "{wrong}");
        }
    }

    #[test]
    fn endpoint_file_is_private_and_replaced_whole() {
        let dir = tempfile::tempdir().unwrap();
        write_endpoint(dir.path(), "first", "one").unwrap();
        write_endpoint(dir.path(), "second", "two").unwrap();
        let path = dir.path().join(ENDPOINT_FILE);
        let endpoint: Endpoint = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!((endpoint.v, endpoint.address.as_str()), (1, "second"));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        remove_endpoint(dir.path());
        assert!(!path.exists());
    }
}
