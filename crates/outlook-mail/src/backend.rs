use async_trait::async_trait;
use outlook_core::{EmailAddress, SecretString};
use thiserror::Error;

pub const MAX_RAW_MIME_BYTES: usize = 20 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum MailError {
    #[error("unauthorized (401 / auth failed): {0}")]
    Unauthorized(String),
    #[error("rate limited: {message}")]
    RateLimited {
        retry_after_ms: Option<i64>,
        message: String,
    },
    #[error("message exceeds maximum MIME size ({0} bytes)")]
    TooLarge(usize),
    #[error("http error {status} ({code}): {message}")]
    Http {
        status: u16,
        code: String,
        message: String,
    },
    #[error("imap error: {0}")]
    Imap(String),
    #[error("network error: {0}")]
    Network(String),
}

impl MailError {
    pub fn code(&self) -> String {
        match self {
            Self::Unauthorized(_) => "mail_401".into(),
            Self::RateLimited { .. } => "mail_429".into(),
            Self::TooLarge(_) => "mime_too_large".into(),
            Self::Http { status, .. } => format!("graph_{status}"),
            Self::Imap(_) => "imap_error".into(),
            Self::Network(_) => "network_error".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteFolder {
    pub remote_id: String,
    pub display_name: String,
    pub well_known_role: Option<String>,
    pub unread_count: u32,
    pub total_count: u32,
    pub imap_uidvalidity: Option<u32>,
    pub imap_last_uid: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteMessageMeta {
    pub remote_id: String,
    pub parent_folder_remote_id: Option<String>,
    pub internet_message_id: String,
    pub received_at: i64,
    pub subject: String,
    pub sender_name: String,
    pub sender_email: String,
    pub to_recipients: Vec<EmailAddress>,
    pub cc_recipients: Vec<EmailAddress>,
    pub snippet: String,
    pub is_read: bool,
    pub has_attachments: bool,
    pub size_bytes: usize,
}

/// Opaque continuations stay in memory. Graph URLs may contain sensitive
/// query strings, so cursors deliberately do not implement Debug or Serialize.
#[derive(Clone, PartialEq, Eq, Hash)]
pub enum MessageCursor {
    Graph(String),
    Imap { uidvalidity: u32, through: u32 },
}

pub struct MessagePage {
    pub messages: Vec<RemoteMessageMeta>,
    pub next: Option<MessageCursor>,
}

#[async_trait]
pub trait MailBackend: Send + Sync {
    async fn list_folders(
        &self,
        access_token: &SecretString,
        email: &str,
    ) -> Result<Vec<RemoteFolder>, MailError>;

    /// The Junk folder among `folders`, or `None` when the account has none.
    async fn find_junk_folder(
        &self,
        _access_token: &SecretString,
        _email: &str,
        folders: &[RemoteFolder],
    ) -> Result<Option<RemoteFolder>, MailError> {
        Ok(folders
            .iter()
            .find(|f| f.well_known_role.as_deref() == Some("junk"))
            .cloned())
    }

    /// A bounded head read for backends without history support.
    async fn fetch_message_page(
        &self,
        access_token: &SecretString,
        email: &str,
        folder: &RemoteFolder,
        top: usize,
        cursor: Option<&MessageCursor>,
    ) -> Result<MessagePage, MailError> {
        if cursor.is_some() {
            return Err(MailError::Network("Unsupported continuation".into()));
        }
        Ok(MessagePage {
            messages: self
                .fetch_messages(access_token, email, folder, top)
                .await?,
            next: None,
        })
    }

    async fn fetch_messages(
        &self,
        access_token: &SecretString,
        email: &str,
        folder: &RemoteFolder,
        top: usize,
    ) -> Result<Vec<RemoteMessageMeta>, MailError>;

    async fn fetch_raw_mime(
        &self,
        access_token: &SecretString,
        email: &str,
        folder_remote_id: &str,
        message_remote_id: &str,
        max_bytes: usize,
    ) -> Result<Vec<u8>, MailError>;

    /// The id this backend needs for a message stored under another protocol's
    /// id, or `None` when the stored id can be used as it is.
    async fn resolve_remote_id(
        &self,
        _access_token: &SecretString,
        _stored_id: &str,
        _internet_message_id: &str,
    ) -> Result<Option<String>, MailError> {
        Ok(None)
    }

    async fn search_server(
        &self,
        access_token: &SecretString,
        email: &str,
        query: &str,
        top: usize,
    ) -> Result<Vec<RemoteMessageMeta>, MailError>;

    async fn whoami_emails(&self, access_token: &SecretString) -> Result<Vec<String>, MailError>;
}
