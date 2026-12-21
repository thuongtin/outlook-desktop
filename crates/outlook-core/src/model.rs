use serde::{Deserialize, Serialize};

/// Mozilla Thunderbird public Microsoft Entra ID application (client) ID.
pub const THUNDERBIRD_CLIENT_ID: &str = "9e5f94bc-e8a4-4e73-b8be-63364c29d753";

pub const MIN_CONCURRENT_THREADS: usize = 1;
pub const MAX_CONCURRENT_THREADS: usize = 64;
pub const DEFAULT_CONCURRENT_THREADS: usize = 8;
pub const DEFAULT_CHECK_INTERVAL_MINS: u32 = 5;
pub const DEFAULT_SYNC_TOP: usize = 25;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountStatus {
    NotLoggedIn,
    LoggingIn,
    Ok,
    TokenExpired,
    LockedNeedsVerification,
    RateLimited,
    Error,
}

impl AccountStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotLoggedIn => "not_logged_in",
            Self::LoggingIn => "logging_in",
            Self::Ok => "ok",
            Self::TokenExpired => "token_expired",
            Self::LockedNeedsVerification => "locked_needs_verification",
            Self::RateLimited => "rate_limited",
            Self::Error => "error",
        }
    }

    pub fn from_db_str(raw: &str) -> Self {
        match raw {
            "not_logged_in" => Self::NotLoggedIn,
            "logging_in" => Self::LoggingIn,
            "ok" | "active" => Self::Ok,
            "token_expired" | "reauth_required" => Self::TokenExpired,
            "locked_needs_verification" => Self::LockedNeedsVerification,
            "rate_limited" => Self::RateLimited,
            _ => Self::Error,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::NotLoggedIn => "Not logged in",
            Self::LoggingIn => "Logging in",
            Self::Ok => "OK",
            Self::TokenExpired => "Token expired",
            Self::LockedNeedsVerification => "Locked / Verify",
            Self::RateLimited => "Rate limited",
            Self::Error => "Error",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProtocolKind {
    #[default]
    Auto,
    Graph,
    Imap,
}

impl ProtocolKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Graph => "graph",
            Self::Imap => "imap",
        }
    }

    pub fn from_db_str(raw: &str) -> Self {
        match raw {
            "graph" => Self::Graph,
            "imap" => Self::Imap,
            _ => Self::Auto,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Graph => "Graph",
            Self::Imap => "IMAP",
        }
    }
}

/// Non-secret account view safe to hold in UI state, serialize, or copy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub id: i64,
    pub email: String,
    pub client_id: String,
    pub protocol: ProtocolKind,
    pub status: AccountStatus,
    pub has_refresh_token: bool,
    pub has_stored_password: bool,
    pub granted_scope: String,
    pub last_error_code: Option<String>,
    pub last_error_message: Option<String>,
    pub last_error_at: Option<i64>,
    pub consecutive_errors: u32,
    pub next_retry_at: Option<i64>,
    pub last_checked_at: Option<i64>,
    pub last_success_at: Option<i64>,
    pub last_refresh_at: Option<i64>,
    pub unread_count: u32,
    pub total_count: u32,
    pub enabled: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    pub id: i64,
    pub account_id: i64,
    pub remote_id: String,
    pub display_name: String,
    pub well_known_role: Option<String>,
    pub unread_count: u32,
    pub total_count: u32,
    pub imap_uidvalidity: Option<u32>,
    pub imap_last_uid: Option<u32>,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmailAddress {
    pub name: String,
    pub address: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentMeta {
    pub index: usize,
    pub filename: String,
    pub content_type: String,
    pub size_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageSummary {
    pub id: i64,
    pub account_id: i64,
    pub account_email: String,
    pub folder_id: i64,
    pub remote_id: String,
    pub internet_message_id: String,
    pub received_at: i64,
    pub first_seen_at: i64,
    pub subject: String,
    pub sender_name: String,
    pub sender_email: String,
    pub snippet: String,
    pub otp_code: Option<String>,
    pub priority: String,
    pub is_read: bool,
    pub has_attachments: bool,
    pub size_bytes: usize,
    pub has_cached_body: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageDetail {
    pub summary: MessageSummary,
    pub to: Vec<EmailAddress>,
    pub cc: Vec<EmailAddress>,
    pub body_text: Option<String>,
    pub body_html_sanitized: Option<String>,
    pub raw_headers: Option<String>,
    pub attachments: Vec<AttachmentMeta>,
    pub has_blocked_remote_images: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSettings {
    /// 0 disables periodic background checks.
    pub check_interval_minutes: u32,
    /// Global max concurrent network tasks (1..=64).
    pub max_concurrent_threads: usize,
    /// Number of newest messages synced per folder check (1..=100).
    pub sync_top: usize,
    /// Refresh tokens older than 24h to prevent sliding expiration.
    pub daily_keepalive_enabled: bool,
    /// Default protocol for new interactive logins (Graph or Imap).
    pub default_interactive_protocol: ProtocolKind,
    /// Allow non-Thunderbird client IDs during import (off by default).
    pub allow_custom_client_id: bool,
    #[serde(default = "default_on")]
    pub notifications_enabled: bool,
    #[serde(default)]
    pub notify_otp_only: bool,
    #[serde(default = "default_on")]
    pub notify_sound: bool,
}

fn default_on() -> bool {
    true
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            check_interval_minutes: DEFAULT_CHECK_INTERVAL_MINS,
            max_concurrent_threads: DEFAULT_CONCURRENT_THREADS,
            sync_top: DEFAULT_SYNC_TOP,
            daily_keepalive_enabled: true,
            default_interactive_protocol: ProtocolKind::Graph,
            allow_custom_client_id: false,
            notifications_enabled: true,
            notify_otp_only: false,
            notify_sound: true,
        }
    }
}

impl AppSettings {
    pub fn clamped(mut self) -> Self {
        self.max_concurrent_threads = self
            .max_concurrent_threads
            .clamp(MIN_CONCURRENT_THREADS, MAX_CONCURRENT_THREADS);
        self.check_interval_minutes = self.check_interval_minutes.min(1440);
        self.sync_top = self.sync_top.clamp(1, 100);
        if self.default_interactive_protocol == ProtocolKind::Auto {
            self.default_interactive_protocol = ProtocolKind::Graph;
        }
        self
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchQuery {
    pub text: String,
    pub account_id: Option<i64>,
    pub folder_id: Option<i64>,
    pub otp_only: bool,
    pub unread_only: bool,
    pub has_attachments: bool,
    pub limit: usize,
    pub include_server: bool,
}

/// Metadata from a newly inserted message, without subject, snippet or credentials.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewMessageNotice {
    pub account_id: i64,
    pub message_key: String,
    pub sender_email: String,
    pub otp_code: Option<String>,
    pub high_priority: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckSummary {
    pub account_id: i64,
    pub email: String,
    pub ok: bool,
    pub fetched: usize,
    pub new_messages: usize,
    pub new_otp_codes: Vec<String>,
    #[serde(skip)]
    pub new_message_notices: Vec<NewMessageNotice>,
    pub status: AccountStatus,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_settings_keep_user_values_and_get_notification_defaults() {
        let json = r#"{
            "check_interval_minutes": 15, "max_concurrent_threads": 7, "sync_top": 50,
            "daily_keepalive_enabled": false, "default_interactive_protocol": "imap",
            "allow_custom_client_id": true
        }"#;
        let mut settings: AppSettings = serde_json::from_str(json).unwrap();
        assert_eq!(settings.check_interval_minutes, 15);
        assert_eq!(settings.max_concurrent_threads, 7);
        assert!(!settings.daily_keepalive_enabled);
        assert!(settings.notifications_enabled);
        assert!(!settings.notify_otp_only);
        assert!(settings.notify_sound);

        settings.notifications_enabled = false;
        settings.notify_otp_only = true;
        settings.notify_sound = false;
        let encoded = serde_json::to_string(&settings).unwrap();
        assert_eq!(
            serde_json::from_str::<AppSettings>(&encoded).unwrap(),
            settings
        );
    }
}
