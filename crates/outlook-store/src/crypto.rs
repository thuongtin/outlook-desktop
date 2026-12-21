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
    #[error("keychain access failed: {0}")]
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
}

impl SecretKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Refresh => "refresh",
            Self::Access => "access",
            Self::Password => "password",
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

/// Stores a single 32-byte master DEK in macOS Keychain with
/// `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly`.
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

#[cfg(target_os = "macos")]
impl KeyProvider for KeychainKeyProvider {
    fn load_or_create_key(&self) -> Result<MasterKey, VaultError> {
        use security_framework::passwords::{
            PasswordOptions, generic_password, set_generic_password_options,
        };
        use security_framework::passwords_options::AccessControlOptions;

        let lookup = PasswordOptions::new_generic_password(&self.service, &self.account);
        match generic_password(lookup) {
            Ok(bytes) => return MasterKey::from_slice(&bytes),
            Err(err) => {
                // errSecItemNotFound is -25300 on macOS Security.framework.
                if err.code() != -25300 {
                    return Err(VaultError::Keychain(format!("OSStatus {}", err.code())));
                }
            }
        }

        let created = MasterKey::generate()?;
        let mut store_opts = PasswordOptions::new_generic_password(&self.service, &self.account);
        store_opts.set_access_control_options(AccessControlOptions::empty());
        store_opts.set_access_synchronized(Some(false));
        store_opts.set_label("Outlook Desktop Vault Master Key");
        set_generic_password_options(created.as_bytes(), store_opts)
            .map_err(|err| VaultError::Keychain(format!("store failed OSStatus {}", err.code())))?;
        Ok(created)
    }

    fn provider_label(&self) -> &'static str {
        "macOS Keychain Master DEK (AES-256-GCM)"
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

        let base = std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        let dir = base.join("OutlookDesktop");
        std::fs::create_dir_all(&dir)
            .map_err(|e| VaultError::Keychain(format!("failed to create vault dir: {e}")))?;

        let mut entropy = format!("{}:{}", self.service, self.account).into_bytes();
        let entropy_len = u32::try_from(entropy.len())
            .map_err(|_| VaultError::Keychain("DPAPI entropy too large".into()))?;
        let entropy_blob = CRYPT_INTEGER_BLOB {
            cbData: entropy_len,
            pbData: entropy.as_mut_ptr(),
        };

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
