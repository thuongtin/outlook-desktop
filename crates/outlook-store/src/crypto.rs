use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use outlook_core::SecretString;
use thiserror::Error;
use zeroize::{Zeroize, ZeroizeOnDrop};

const KEY_BYTES: usize = 32;
const IV_BYTES: usize = 12;
const ENVELOPE_VERSION: &str = "v1";

pub const KEYCHAIN_SERVICE: &str = "com.thuongtin.outlook-desktop";
pub const KEYCHAIN_ACCOUNT: &str = "vault-master-dek";

#[derive(Debug, Error)]
pub enum VaultError {
    #[cfg_attr(target_os = "windows", error("Windows DPAPI access failed: {0}"))]
    #[cfg_attr(not(target_os = "windows"), error("keychain access failed: {0}"))]
    Keychain(String),
    #[error("invalid master key length (expected 32 bytes)")]
    InvalidKeyLength,
    #[error("random generation failed")]
    RandomFailed,
    #[error("encryption failed")]
    EncryptFailed,
    #[error("decryption failed or ciphertext tampered")]
    DecryptFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretKind {
    Refresh,
    Access,
    Password,
    TelegramBotToken,
}

impl SecretKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Refresh => "refresh",
            Self::Access => "access",
            Self::Password => "password",
            Self::TelegramBotToken => "telegram_bot_token",
        }
    }
}

pub fn token_aad(email: &str, kind: SecretKind) -> String {
    format!(
        "outlook-desktop:v1:{}:{}",
        kind.as_str(),
        email.trim().to_ascii_lowercase()
    )
}

#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct MasterKey([u8; KEY_BYTES]);

impl MasterKey {
    pub fn generate() -> Result<Self, VaultError> {
        let mut bytes = [0u8; KEY_BYTES];
        getrandom::fill(&mut bytes).map_err(|_| VaultError::RandomFailed)?;
        Ok(Self(bytes))
    }

    pub fn from_slice(slice: &[u8]) -> Result<Self, VaultError> {
        if slice.len() != KEY_BYTES {
            return Err(VaultError::InvalidKeyLength);
        }
        let mut bytes = [0u8; KEY_BYTES];
        bytes.copy_from_slice(slice);
        Ok(Self(bytes))
    }

    pub fn as_bytes(&self) -> &[u8; KEY_BYTES] {
        &self.0
    }
}

pub trait KeyProvider: Send + Sync {
    fn load_or_create_key(&self) -> Result<MasterKey, VaultError>;
    fn provider_label(&self) -> &'static str;
}

/// Ephemeral in-memory key provider for unit tests and isolated sandbox runs.
#[derive(Clone)]
pub struct InMemoryKeyProvider {
    key: MasterKey,
}

impl InMemoryKeyProvider {
    pub fn generate() -> Result<Self, VaultError> {
        Ok(Self {
            key: MasterKey::generate()?,
        })
    }

    pub fn from_bytes(bytes: [u8; KEY_BYTES]) -> Self {
        Self {
            key: MasterKey(bytes),
        }
    }
}

impl KeyProvider for InMemoryKeyProvider {
    fn load_or_create_key(&self) -> Result<MasterKey, VaultError> {
        Ok(self.key.clone())
    }

    fn provider_label(&self) -> &'static str {
        "In-Memory Test Vault (AES-256-GCM)"
    }
}

/// Stores a single 32-byte master DEK in the local macOS login Keychain
/// (non-synchronizable, plain generic password without `kSecAttrAccessControl`)
/// or Windows DPAPI (`%LOCALAPPDATA%\OutlookDesktop\vault*.dpapi`).
#[derive(Debug, Clone)]
pub struct KeychainKeyProvider {
    service: String,
    account: String,
}

impl Default for KeychainKeyProvider {
    fn default() -> Self {
        Self {
            service: KEYCHAIN_SERVICE.to_owned(),
            account: KEYCHAIN_ACCOUNT.to_owned(),
        }
    }
}

impl KeychainKeyProvider {
    pub fn new(service: impl Into<String>, account: impl Into<String>) -> Self {
        Self {
            service: service.into(),
            account: account.into(),
        }
    }
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyStoreRead {
    Found([u8; KEY_BYTES]),
    NotFound,
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyStoreAdd {
    Added,
    Duplicate,
}

#[cfg(any(target_os = "macos", test))]
fn load_or_create_with_ops<R, A>(mut read_key: R, mut add_key: A) -> Result<MasterKey, VaultError>
where
    R: FnMut() -> Result<KeyStoreRead, VaultError>,
    A: FnMut(&MasterKey) -> Result<KeyStoreAdd, VaultError>,
{
    if let KeyStoreRead::Found(bytes) = read_key()? {
        return Ok(MasterKey(bytes));
    }
    let created = MasterKey::generate()?;
    match add_key(&created)? {
        KeyStoreAdd::Added => Ok(created),
        KeyStoreAdd::Duplicate => match read_key()? {
            KeyStoreRead::Found(bytes) => Ok(MasterKey(bytes)),
            KeyStoreRead::NotFound => Err(VaultError::Keychain(
                "duplicate key reported but subsequent read found no item".into(),
            )),
        },
    }
}

#[cfg(target_os = "macos")]
impl KeychainKeyProvider {
    fn read_existing_macos(&self) -> Result<KeyStoreRead, VaultError> {
        use security_framework::passwords::{PasswordOptions, generic_password};

        let mut lookup = PasswordOptions::new_generic_password(&self.service, &self.account);
        lookup.set_access_synchronized(Some(false));
        match generic_password(lookup) {
            Ok(bytes) => {
                let key = MasterKey::from_slice(&bytes)?;
                Ok(KeyStoreRead::Found(*key.as_bytes()))
            }
            // errSecItemNotFound is -25300 on macOS Security.framework.
            Err(err) if err.code() == -25300 => Ok(KeyStoreRead::NotFound),
            Err(err) => Err(VaultError::Keychain(format!("OSStatus {}", err.code()))),
        }
    }

    fn add_new_macos(&self, key: &MasterKey) -> Result<KeyStoreAdd, VaultError> {
        use security_framework::os::macos::keychain::SecKeychain;

        let keychain = SecKeychain::default().map_err(|err| {
            VaultError::Keychain(format!("default keychain OSStatus {}", err.code()))
        })?;
        match keychain.add_generic_password(&self.service, &self.account, key.as_bytes()) {
            Ok(()) => Ok(KeyStoreAdd::Added),
            // errSecDuplicateItem is -25299: another process created the key concurrently.
            // Never overwrite an existing master key that may encrypt existing database rows.
            Err(err) if err.code() == -25299 => Ok(KeyStoreAdd::Duplicate),
            Err(err) => Err(VaultError::Keychain(format!(
                "store failed OSStatus {}",
                err.code()
            ))),
        }
    }

    pub fn delete_key(&self) -> Result<(), VaultError> {
        use security_framework::passwords::{PasswordOptions, delete_generic_password_options};

        let mut opts = PasswordOptions::new_generic_password(&self.service, &self.account);
        opts.set_access_synchronized(Some(false));
        match delete_generic_password_options(opts) {
            Ok(()) => Ok(()),
            Err(err) if err.code() == -25300 => Ok(()),
            Err(err) => Err(VaultError::Keychain(format!(
                "delete failed OSStatus {}",
                err.code()
            ))),
        }
    }
}

#[cfg(target_os = "macos")]
impl KeyProvider for KeychainKeyProvider {
    fn load_or_create_key(&self) -> Result<MasterKey, VaultError> {
        load_or_create_with_ops(|| self.read_existing_macos(), |key| self.add_new_macos(key))
    }

    fn provider_label(&self) -> &'static str {
        "macOS Keychain Master DEK (AES-256-GCM)"
    }
}

#[cfg(target_os = "windows")]
impl KeychainKeyProvider {
    fn dpapi_key_path(
        &self,
    ) -> Result<(std::path::PathBuf, std::path::PathBuf, Vec<u8>), VaultError> {
        let base = std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("."));
        let dir = base.join("OutlookDesktop");
        let entropy = format!("{}:{}", self.service, self.account).into_bytes();
        let key_filename = if self.service == KEYCHAIN_SERVICE && self.account == KEYCHAIN_ACCOUNT {
            "vault.dpapi".to_owned()
        } else {
            let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
            for b in &entropy {
                hash ^= u64::from(*b);
                hash = hash.wrapping_mul(0x0100_0000_01b3);
            }
            format!("vault-{hash:016x}.dpapi")
        };
        let key_path = dir.join(key_filename);
        Ok((dir, key_path, entropy))
    }

    pub fn delete_key(&self) -> Result<(), VaultError> {
        let (_, key_path, _) = self.dpapi_key_path()?;
        match std::fs::remove_file(&key_path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(VaultError::Keychain(format!(
                "failed to delete DPAPI key: {e}"
            ))),
        }
    }
}

#[cfg(target_os = "windows")]
impl KeyProvider for KeychainKeyProvider {
    fn load_or_create_key(&self) -> Result<MasterKey, VaultError> {
        use std::path::PathBuf;
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        };

        let (dir, key_path, mut entropy) = self.dpapi_key_path()?;
        std::fs::create_dir_all(&dir)
            .map_err(|e| VaultError::Keychain(format!("failed to create vault dir: {e}")))?;

        let entropy_len = u32::try_from(entropy.len())
            .map_err(|_| VaultError::Keychain("DPAPI entropy too large".into()))?;
        let entropy_blob = CRYPT_INTEGER_BLOB {
            cbData: entropy_len,
            pbData: entropy.as_mut_ptr(),
        };

        let unprotect_from_disk = |path: &PathBuf| -> Result<MasterKey, VaultError> {
            let mut sealed = std::fs::read(path)
                .map_err(|e| VaultError::Keychain(format!("failed to read DPAPI key: {e}")))?;
            let sealed_len = u32::try_from(sealed.len())
                .map_err(|_| VaultError::Keychain("DPAPI blob too large".into()))?;
            let in_blob = CRYPT_INTEGER_BLOB {
                cbData: sealed_len,
                pbData: sealed.as_mut_ptr(),
            };
            let mut out_blob = CRYPT_INTEGER_BLOB {
                cbData: 0,
                pbData: std::ptr::null_mut(),
            };
            let ok = unsafe {
                CryptUnprotectData(
                    &in_blob,
                    std::ptr::null_mut(),
                    &entropy_blob,
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut out_blob,
                )
            };
            if ok == 0 || out_blob.pbData.is_null() {
                return Err(VaultError::Keychain("CryptUnprotectData failed".into()));
            }
            let plain =
                unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) };
            let res = MasterKey::from_slice(plain);
            unsafe {
                std::ptr::write_bytes(out_blob.pbData, 0, out_blob.cbData as usize);
                LocalFree(out_blob.pbData as _);
            }
            res
        };

        if key_path.exists() {
            return unprotect_from_disk(&key_path);
        }

        let created = MasterKey::generate()?;
        let mut raw = *created.as_bytes();
        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: KEY_BYTES as u32,
            pbData: raw.as_mut_ptr(),
        };
        let mut out_blob = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        let ok = unsafe {
            CryptProtectData(
                &in_blob,
                std::ptr::null(),
                &entropy_blob,
                std::ptr::null_mut(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        };
        raw.zeroize();
        if ok == 0 || out_blob.pbData.is_null() {
            return Err(VaultError::Keychain("CryptProtectData failed".into()));
        }
        let sealed_bytes =
            unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) }
                .to_vec();
        unsafe {
            LocalFree(out_blob.pbData as _);
        }

        let mut suffix = [0u8; 8];
        getrandom::fill(&mut suffix).map_err(|_| VaultError::RandomFailed)?;
        let tmp_path = dir.join(format!(
            ".vault-{}-{:016x}.tmp",
            std::process::id(),
            u64::from_le_bytes(suffix)
        ));
        std::fs::write(&tmp_path, &sealed_bytes)
            .map_err(|e| VaultError::Keychain(format!("failed to write temp DPAPI key: {e}")))?;
        let publish = std::fs::hard_link(&tmp_path, &key_path);
        let _ = std::fs::remove_file(&tmp_path);
        match publish {
            Ok(()) => Ok(created),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                unprotect_from_disk(&key_path)
            }
            Err(e) => Err(VaultError::Keychain(format!(
                "failed to publish DPAPI key: {e}"
            ))),
        }
    }

    fn provider_label(&self) -> &'static str {
        "Windows DPAPI Master DEK (AES-256-GCM)"
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
impl KeychainKeyProvider {
    pub fn delete_key(&self) -> Result<(), VaultError> {
        Err(VaultError::Keychain(
            "OS credential vault is supported on macOS and Windows".into(),
        ))
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
impl KeyProvider for KeychainKeyProvider {
    fn load_or_create_key(&self) -> Result<MasterKey, VaultError> {
        Err(VaultError::Keychain(
            "OS credential vault is supported on macOS and Windows".into(),
        ))
    }

    fn provider_label(&self) -> &'static str {
        "Unavailable"
    }
}

/// Runs a headless end-to-end check against the OS Keychain / DPAPI store using a
/// throwaway service and account so it never modifies the production master key.
pub fn self_test_keychain() -> Result<(), VaultError> {
    let mut suffix = [0u8; 8];
    getrandom::fill(&mut suffix).map_err(|_| VaultError::RandomFailed)?;
    let account = format!(
        "selftest-{}-{:016x}",
        std::process::id(),
        u64::from_le_bytes(suffix)
    );
    let provider = KeychainKeyProvider::new("com.thuongtin.outlook-desktop.selftest", account);

    let test_result = (|| -> Result<(), VaultError> {
        let first = provider.load_or_create_key()?;
        let second = provider.load_or_create_key()?;
        if first.as_bytes() != second.as_bytes() {
            return Err(VaultError::Keychain(
                "keychain self-test returned a different key on second read".into(),
            ));
        }
        let crypto = VaultCrypto::from_key(first, provider.provider_label());
        let probe = SecretString::new("outlook-desktop-keychain-selftest");
        let enc = crypto.encrypt("selftest@outlook.com", SecretKind::Refresh, &probe)?;
        let dec = crypto.decrypt("selftest@outlook.com", SecretKind::Refresh, &enc)?;
        if dec.expose() != probe.expose() {
            return Err(VaultError::DecryptFailed);
        }
        Ok(())
    })();

    let cleanup_result = provider.delete_key();
    test_result?;
    cleanup_result
}

#[derive(Clone)]
pub struct VaultCrypto {
    key: MasterKey,
    provider_label: &'static str,
}

impl VaultCrypto {
    pub fn from_provider(provider: &dyn KeyProvider) -> Result<Self, VaultError> {
        let key = provider.load_or_create_key()?;
        Ok(Self {
            key,
            provider_label: provider.provider_label(),
        })
    }

    pub fn from_key(key: MasterKey, provider_label: &'static str) -> Self {
        Self {
            key,
            provider_label,
        }
    }

    pub fn provider_label(&self) -> &'static str {
        self.provider_label
    }

    /// Encrypts plaintext into `v1.<base64url(12-byte iv)>.<base64url(ciphertext+tag)>`.
    pub fn encrypt(
        &self,
        email: &str,
        kind: SecretKind,
        plaintext: &SecretString,
    ) -> Result<String, VaultError> {
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(self.key.as_bytes()));
        let mut iv = [0u8; IV_BYTES];
        getrandom::fill(&mut iv).map_err(|_| VaultError::RandomFailed)?;
        let aad = token_aad(email, kind);
        let ciphertext = cipher
            .encrypt(
                Nonce::from_slice(&iv),
                Payload {
                    msg: plaintext.expose().as_bytes(),
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| VaultError::EncryptFailed)?;
        Ok(format!(
            "{ENVELOPE_VERSION}.{}.{}",
            URL_SAFE_NO_PAD.encode(iv),
            URL_SAFE_NO_PAD.encode(ciphertext)
        ))
    }

    pub fn decrypt(
        &self,
        email: &str,
        kind: SecretKind,
        envelope: &str,
    ) -> Result<SecretString, VaultError> {
        let mut parts = envelope.split('.');
        let version = parts.next().ok_or(VaultError::DecryptFailed)?;
        let iv_b64 = parts.next().ok_or(VaultError::DecryptFailed)?;
        let ct_b64 = parts.next().ok_or(VaultError::DecryptFailed)?;
        if version != ENVELOPE_VERSION || parts.next().is_some() {
            return Err(VaultError::DecryptFailed);
        }
        let iv = URL_SAFE_NO_PAD
            .decode(iv_b64)
            .map_err(|_| VaultError::DecryptFailed)?;
        let ct = URL_SAFE_NO_PAD
            .decode(ct_b64)
            .map_err(|_| VaultError::DecryptFailed)?;
        if iv.len() != IV_BYTES || ct.len() < 16 {
            return Err(VaultError::DecryptFailed);
        }
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(self.key.as_bytes()));
        let aad = token_aad(email, kind);
        let plain_bytes = cipher
            .decrypt(
                Nonce::from_slice(&iv),
                Payload {
                    msg: &ct,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| VaultError::DecryptFailed)?;
        let plain = String::from_utf8(plain_bytes).map_err(|_| VaultError::DecryptFailed)?;
        Ok(SecretString::new(plain))
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn aes_gcm_round_trip_and_aad_isolation() {
        let provider = InMemoryKeyProvider::generate().unwrap();
        let crypto = VaultCrypto::from_provider(&provider).unwrap();
        let secret = SecretString::new("M.C501_BAY_secret_token_value_12345678901234567890");
        let enc = crypto
            .encrypt("Alice@Outlook.com", SecretKind::Refresh, &secret)
            .unwrap();
        assert!(enc.starts_with("v1."));
        assert!(!enc.contains("secret_token_value"));

        let dec = crypto
            .decrypt("alice@outlook.com", SecretKind::Refresh, &enc)
            .unwrap();
        assert_eq!(dec.expose(), secret.expose());

        // Cross-account ciphertext swap must fail AAD check.
        assert!(
            crypto
                .decrypt("bob@outlook.com", SecretKind::Refresh, &enc)
                .is_err()
        );
        // Cross-kind ciphertext swap must fail AAD check.
        assert!(
            crypto
                .decrypt("alice@outlook.com", SecretKind::Access, &enc)
                .is_err()
        );
    }

    #[test]
    fn load_or_create_reads_existing_and_never_overwrites_on_error_or_race() {
        let existing = [0x42u8; KEY_BYTES];

        // 1. Existing key is returned without ever calling add_key.
        let mut add_called = false;
        let loaded = load_or_create_with_ops(
            || Ok(KeyStoreRead::Found(existing)),
            |_| {
                add_called = true;
                Ok(KeyStoreAdd::Added)
            },
        )
        .unwrap();
        assert_eq!(loaded.as_bytes(), &existing);
        assert!(!add_called);

        // 2. Non-NotFound read error aborts without creating a replacement key.
        let mut add_called = false;
        let err = load_or_create_with_ops(
            || Err(VaultError::Keychain("OSStatus -25308".into())),
            |_| {
                add_called = true;
                Ok(KeyStoreAdd::Added)
            },
        );
        assert!(err.is_err());
        assert!(!add_called);

        // 3. Concurrent creation race (Duplicate) re-reads and returns the winner's key.
        let mut reads = 0usize;
        let loaded = load_or_create_with_ops(
            || {
                reads += 1;
                if reads == 1 {
                    Ok(KeyStoreRead::NotFound)
                } else {
                    Ok(KeyStoreRead::Found(existing))
                }
            },
            |_| Ok(KeyStoreAdd::Duplicate),
        )
        .unwrap();
        assert_eq!(reads, 2);
        assert_eq!(loaded.as_bytes(), &existing);

        // 4. First-time creation succeeds and returns the generated key.
        let mut stored: Option<[u8; KEY_BYTES]> = None;
        let created = load_or_create_with_ops(
            || Ok(KeyStoreRead::NotFound),
            |k| {
                stored = Some(*k.as_bytes());
                Ok(KeyStoreAdd::Added)
            },
        )
        .unwrap();
        assert_eq!(stored.as_ref(), Some(created.as_bytes()));
    }

    proptest! {
        #[test]
        fn arbitrary_secret_round_trips_and_tamper_fails(
            secret in ".{1,512}"
        ) {
            let provider = InMemoryKeyProvider::from_bytes([7u8; 32]);
            let crypto = VaultCrypto::from_provider(&provider).unwrap();
            let s = SecretString::new(secret.clone());
            let enc = crypto.encrypt("u@outlook.com", SecretKind::Refresh, &s).unwrap();
            let dec = crypto.decrypt("u@outlook.com", SecretKind::Refresh, &enc).unwrap();
            prop_assert_eq!(dec.expose(), secret.as_str());

            // Flip last character of ciphertext to verify auth tag check.
            let mut tampered = enc.clone();
            let last = tampered.pop().unwrap();
            tampered.push(if last == 'A' { 'B' } else { 'A' });
            prop_assert!(crypto.decrypt("u@outlook.com", SecretKind::Refresh, &tampered).is_err());
        }
    }
}
