//! MCP settings, kept under their own key and never inside the app settings.

use outlook_core::McpAccessLevel;
use serde::{Deserialize, Serialize};

use crate::store::{Store, StoreError};

const CONFIG_KEY: &str = "mcp_config";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct McpConfig {
    pub level: McpAccessLevel,
}

impl Store {
    /// An unreadable value counts as switched off.
    pub fn load_mcp_config(&self) -> Result<McpConfig, StoreError> {
        Ok(self
            .setting(CONFIG_KEY)?
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default())
    }

    pub fn save_mcp_config(&self, config: &McpConfig) -> Result<(), StoreError> {
        let json = serde_json::to_string(config).unwrap_or_else(|_| "{}".into());
        self.put_setting(CONFIG_KEY, Some(&json))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{InMemoryKeyProvider, VaultCrypto};

    #[test]
    fn missing_or_unreadable_config_is_off() {
        let provider = InMemoryKeyProvider::from_bytes([4u8; 32]);
        let store = Store::open_in_memory(VaultCrypto::from_provider(&provider).unwrap()).unwrap();
        assert_eq!(store.load_mcp_config().unwrap().level, McpAccessLevel::Off);
        store
            .put_setting(CONFIG_KEY, Some(r#"{"level":"admin"}"#))
            .unwrap();
        assert_eq!(store.load_mcp_config().unwrap().level, McpAccessLevel::Off);
        store
            .save_mcp_config(&McpConfig {
                level: McpAccessLevel::Read,
            })
            .unwrap();
        assert_eq!(store.load_mcp_config().unwrap().level, McpAccessLevel::Read);
    }

    #[test]
    fn a_database_written_before_mcp_existed_opens_as_off() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("outlook.db");
        let provider = InMemoryKeyProvider::from_bytes([4u8; 32]);
        let open = || Store::open(&path, VaultCrypto::from_provider(&provider).unwrap()).unwrap();
        // What an older version leaves behind: settings, and no MCP key.
        open()
            .put_setting("app_settings", Some(r#"{"sync_top":25}"#))
            .unwrap();
        assert_eq!(open().load_mcp_config().unwrap().level, McpAccessLevel::Off);
    }
}
