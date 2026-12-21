pub mod import;
pub mod model;
pub mod otp;
pub mod secret;
pub mod state_machine;

pub use import::{
    ImportLineFormat, ImportParseError, ImportParseResult, ParsedImportAccount,
    apply_token_overrides, parse_import_text,
};
pub use model::{
    Account, AccountStatus, AppSettings, AttachmentMeta, CheckSummary, EmailAddress, Folder,
    MessageDetail, MessageSummary, ProtocolKind, SearchQuery, THUNDERBIRD_CLIENT_ID,
};
pub use otp::{OtpPriority, OtpResult, detect_otp, fold, search_key, sign_in_subject};
pub use secret::{SecretString, redact_secrets_in_text};
pub use state_machine::{
    AccountEvent, AccountStateSnapshot, AccountTransition, apply_transition, compute_backoff_ms,
    is_auto_poll_eligible,
};
