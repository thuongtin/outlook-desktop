pub mod crypto;
mod mcp_config;
mod mcp_outgoing;
pub mod messages;
mod notify_config;
mod outbox;
pub mod outgoing;
pub mod rules;
pub mod schema;
mod schema_v3;
mod schema_v4;
pub mod search;
pub mod store;

pub use crypto::{
    InMemoryKeyProvider, KeyProvider, KeychainKeyProvider, SecretKind, VaultCrypto, VaultError,
    self_test_keychain, token_aad,
};
pub use mcp_config::McpConfig;
pub use mcp_outgoing::McpDraft;
pub use messages::{NewStoredMessage, UpdateMessageBodyInput, UpsertFolderInput};
pub use notify_config::TelegramConfig;
pub use outbox::{ClaimedNotification, NotificationCounts};
pub use outgoing::{DraftContent, NewOutgoing, OutgoingMessage};
pub use rules::{NotifyEntry, NotifyRule, QueuedCheck, RuleCandidate, RuleFolder, RuleRef};
pub use search::{ContactRole, ContactSuggestion, PaletteRecent, RecentSearch};
pub use store::{ImportSummary, RotateTokensInput, Store, StoreError};
