pub mod compose;
pub mod fuzzy;
pub mod import;
pub mod instance_lock;
pub mod mcp;
pub mod model;
pub mod otp;
// Rattle proves the explicit branches of page_size, not usize::clamp.
#[allow(clippy::manual_clamp)]
pub mod pagination {
    include!(concat!(env!("OUT_DIR"), "/pagination.rs"));
}
pub mod rules;
pub mod search_query;
pub mod secret;
pub mod state_machine;

pub use compose::{
    OutgoingState, RecipientSource, ReplyHeaders, ReplyMode, ReplyRequest, SendCapability,
    SendFailure, SendOutcome, quote_original, reply_recipients, reply_subject, send_capability,
};
pub use fuzzy::{FuzzyMatch, fuzzy_match};
pub use import::{
    ImportLineFormat, ImportMaskedSummary, ImportParseError, ImportParseResult,
    ParsedImportAccount, apply_token_overrides, mask_import_line, parse_import_text,
    summarize_import_input,
};
pub use instance_lock::InstanceLock;
pub use mcp::McpAccessLevel;
pub use model::{
    Account, AccountStatus, AppSettings, AttachmentMeta, CheckSummary, EmailAddress, Folder,
    MessageDetail, MessageSummary, NewMessageNotice, ProtocolKind, SearchQuery,
    THUNDERBIRD_CLIENT_ID,
};
pub use otp::{OtpPriority, OtpResult, detect_otp, fold, search_key, sign_in_subject};
pub use search_query::{
    ALL_QUERY_OPERATORS, CompletionContext, CompletionKind, DateBound, ParsedSearchQuery,
    QueryOperatorKind, QueryOperatorSpec, apply_completion, extract_completion_context,
    has_query_operators, parse_search_query,
};
pub use secret::{SecretString, redact_secrets_in_text, sanitize_error_message};
pub use state_machine::{
    AccountEvent, AccountStateSnapshot, AccountTransition, apply_transition, compute_backoff_ms,
    is_auto_poll_eligible,
};
