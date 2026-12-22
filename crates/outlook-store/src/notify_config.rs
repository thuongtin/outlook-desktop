//! Telegram settings. The bot token is only ever stored encrypted.

use outlook_core::SecretString;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::crypto::SecretKind;
use crate::store::{Store, StoreError};

const CONFIG_KEY: &str = "telegram_config";
const TOKEN_KEY: &str = "telegram_token_enc";
const REJECTED_KEY: &str = "telegram_token_rejected";
/// Binds the token ciphertext to this use, the way account secrets bind to an address.
const TOKEN_IDENTITY: &str = "telegram:default";
const PAUSED_KEY: &str = "telegram_paused_until";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TelegramConfig {
    pub chat_id: String,
    pub enabled: bool,
    /// Whether a message quotes the start of the mail.
    pub include_excerpt: bool,
}

impl Default for TelegramConfig {
    fn default() -> Self {
        Self {
            chat_id: String::new(),
            enabled: false,
            include_excerpt: true,
        }
    }
}

impl Store {
    pub(crate) fn setting(&self, key: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .reader_conn()
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![key],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub(crate) fn put_setting(&self, key: &str, value: Option<&str>) -> Result<(), StoreError> {
        let conn = self.writer_conn();
        match value {
            Some(value) => conn.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
                params![key, value],
            )?,
            None => conn.execute("DELETE FROM settings WHERE key = ?1", params![key])?,
        };
        Ok(())
    }

    pub fn load_telegram_config(&self) -> Result<TelegramConfig, StoreError> {
        Ok(self
            .setting(CONFIG_KEY)?
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default())
    }

    pub fn save_telegram_config(&self, config: &TelegramConfig) -> Result<(), StoreError> {
        let json = serde_json::to_string(config).unwrap_or_else(|_| "{}".into());
        self.put_setting(CONFIG_KEY, Some(&json))
    }

    /// Saves a new token and forgets that the previous one was refused.
    pub fn set_telegram_token(&self, token: &SecretString) -> Result<(), StoreError> {
        let sealed = self
            .vault()
            .encrypt(TOKEN_IDENTITY, SecretKind::TelegramBotToken, token)?;
        self.put_setting(TOKEN_KEY, Some(&sealed))?;
        self.put_setting(REJECTED_KEY, None)
    }

    pub fn telegram_token(&self) -> Result<Option<SecretString>, StoreError> {
        match self.setting(TOKEN_KEY)? {
            Some(sealed) => Ok(Some(self.vault().decrypt(
                TOKEN_IDENTITY,
                SecretKind::TelegramBotToken,
                &sealed,
            )?)),
            None => Ok(None),
        }
    }

    pub fn has_telegram_token(&self) -> Result<bool, StoreError> {
        Ok(self.setting(TOKEN_KEY)?.is_some())
    }

    pub fn remove_telegram_token(&self) -> Result<(), StoreError> {
        self.put_setting(TOKEN_KEY, None)?;
        self.put_setting(REJECTED_KEY, None)
    }

    /// Set when Telegram answers that the token is wrong; nothing is sent until it changes.
    pub fn set_telegram_token_rejected(&self) -> Result<(), StoreError> {
        self.put_setting(REJECTED_KEY, Some("1"))
    }

    pub fn telegram_token_rejected(&self) -> Result<bool, StoreError> {
        Ok(self.setting(REJECTED_KEY)?.is_some())
    }

    /// Whether `token` is still the stored one. An answer about a removed or replaced
    /// token says nothing about the current settings.
    pub fn is_current_telegram_token(&self, token: &SecretString) -> Result<bool, StoreError> {
        Ok(self
            .telegram_token()?
            .is_some_and(|current| current.expose() == token.expose()))
    }

    /// Forgets an earlier refusal without touching the token.
    pub fn clear_telegram_token_rejected(&self) -> Result<(), StoreError> {
        self.put_setting(REJECTED_KEY, None)
    }

    /// No message before this time (epoch ms), after Telegram asked to slow down.
    pub fn telegram_paused_until(&self) -> Result<i64, StoreError> {
        Ok(self
            .setting(PAUSED_KEY)?
            .and_then(|value| value.parse().ok())
            .unwrap_or(0))
    }

    /// Only ever pushes the pause back: the sender and the test message both
    /// report one, and a shorter wait must not cut a longer one.
    pub fn set_telegram_paused_until(&self, until_ms: i64) -> Result<(), StoreError> {
        self.writer_conn().execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value
             WHERE CAST(excluded.value AS INTEGER) > CAST(settings.value AS INTEGER)",
            params![PAUSED_KEY, until_ms.to_string()],
        )?;
        Ok(())
    }

    /// Switched on, with a chat and a token Telegram has not refused.
    pub fn telegram_ready(&self) -> Result<bool, StoreError> {
        let config = self.load_telegram_config()?;
        Ok(config.enabled
            && !config.chat_id.trim().is_empty()
            && self.has_telegram_token()?
            && !self.telegram_token_rejected()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{InMemoryKeyProvider, VaultCrypto};

    const TOKEN: &str = "123456789:AAsampleTOKENvalue_for_tests-only";

    fn store() -> Store {
        let provider = InMemoryKeyProvider::from_bytes([3u8; 32]);
        Store::open_in_memory(VaultCrypto::from_provider(&provider).unwrap()).unwrap()
    }

    #[test]
    fn token_is_sealed_and_absent_from_raw_rows_and_diagnostics() {
        let store = store();
        let token = SecretString::new(TOKEN);
        store.set_telegram_token(&token).unwrap();
        store
            .save_telegram_config(&TelegramConfig {
                chat_id: "-100200".into(),
                enabled: true,
                include_excerpt: true,
            })
            .unwrap();
        assert_eq!(store.telegram_token().unwrap().unwrap().expose(), TOKEN);
        assert!(!format!("{token} {token:?}").contains("sample"));

        let rows: Vec<String> = {
            let conn = store.reader_conn();
            let mut stmt = conn.prepare("SELECT value FROM settings").unwrap();
            stmt.query_map([], |r| r.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        assert!(rows.iter().all(|row| !row.contains("sample")));
        assert!(
            !store
                .export_diagnostics_redacted()
                .unwrap()
                .contains("sample")
        );
    }

    #[test]
    fn a_shorter_telegram_pause_does_not_cut_a_longer_one() {
        let store = store();
        store.set_telegram_paused_until(9_000).unwrap();
        store.set_telegram_paused_until(10_000).unwrap();
        store.set_telegram_paused_until(2_000).unwrap();
        assert_eq!(store.telegram_paused_until().unwrap(), 10_000);
    }

    #[test]
    fn readiness_needs_switch_chat_and_an_accepted_token() {
        let store = store();
        assert!(store.load_telegram_config().unwrap().include_excerpt);
        assert!(!store.telegram_ready().unwrap());
        let mut config = TelegramConfig {
            chat_id: "42".into(),
            enabled: true,
            include_excerpt: false,
        };
        store.save_telegram_config(&config).unwrap();
        assert!(!store.telegram_ready().unwrap());
        store.set_telegram_token(&SecretString::new(TOKEN)).unwrap();
        assert!(store.telegram_ready().unwrap());
        store.set_telegram_token_rejected().unwrap();
        assert!(!store.telegram_ready().unwrap());
        store.set_telegram_token(&SecretString::new(TOKEN)).unwrap();
        assert!(store.telegram_ready().unwrap());
        config.enabled = false;
        store.save_telegram_config(&config).unwrap();
        assert!(!store.telegram_ready().unwrap());
        store.remove_telegram_token().unwrap();
        assert!(store.telegram_token().unwrap().is_none());
    }
}
