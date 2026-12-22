//! Wire format. Error messages are fixed text: nothing from the store, the mail
//! servers or the request is echoed back.

use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u32 = 1;
pub const MAX_REQUEST_BYTES: usize = 64 * 1024;
pub const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

#[derive(Serialize, Deserialize)]
pub struct IpcRequest {
    pub v: u32,
    pub token: String,
    pub id: String,
    pub method: String,
    #[serde(default)]
    pub params: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcResponse {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<IpcError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[error("{code}: {message}")]
pub struct IpcError {
    pub code: String,
    pub message: String,
}

impl IpcError {
    fn new(code: &str, message: &str) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }

    pub(crate) fn unauthorized() -> Self {
        Self::new("UNAUTHORIZED", "The request was not accepted.")
    }

    pub(crate) fn bad_request() -> Self {
        Self::new("BAD_REQUEST", "The request could not be read.")
    }

    pub(crate) fn request_too_large() -> Self {
        Self::new("REQUEST_TOO_LARGE", "The request is larger than 64 KB.")
    }

    pub(crate) fn response_too_large() -> Self {
        Self::new(
            "RESPONSE_TOO_LARGE",
            "The answer is larger than 1 MB. Ask for less, for example a lower limit or max_chars.",
        )
    }

    pub(crate) fn timeout() -> Self {
        Self::new(
            "TIMEOUT",
            "Outlook Desktop did not answer within 30 seconds.",
        )
    }

    pub(crate) fn disabled() -> Self {
        Self::new(
            "MCP_DISABLED",
            "MCP access is turned off in Outlook Desktop settings.",
        )
    }

    pub(crate) fn permission_denied() -> Self {
        Self::new(
            "PERMISSION_DENIED",
            "The MCP access level set in Outlook Desktop does not allow this.",
        )
    }

    pub(crate) fn unknown_method() -> Self {
        Self::new(
            "UNKNOWN_METHOD",
            "This version of the app has no such method.",
        )
    }

    pub(crate) fn invalid_params() -> Self {
        Self::new("INVALID_PARAMS", "The parameters are not valid.")
    }

    pub(crate) fn not_found() -> Self {
        Self::new("NOT_FOUND", "There is no such message.")
    }

    pub(crate) fn draft_exists() -> Self {
        Self::new(
            "DRAFT_EXISTS",
            "This message already has an unsent reply in Outlook Desktop. It was not changed.",
        )
    }

    pub(crate) fn request_id_reused() -> Self {
        Self::new(
            "REQUEST_ID_REUSED",
            "This request_id already created a different draft. Use a new one.",
        )
    }

    pub(crate) fn reply_unavailable() -> Self {
        Self::new(
            "REPLY_UNAVAILABLE",
            "Outlook Desktop could not prepare a reply to this message. Nothing was created.",
        )
    }

    pub(crate) fn no_recipient() -> Self {
        Self::new(
            "NO_RECIPIENT",
            "The original message has no one to reply to.",
        )
    }

    pub(crate) fn draft_not_found() -> Self {
        Self::new("DRAFT_NOT_FOUND", "There is no such draft.")
    }

    pub(crate) fn not_mcp_draft() -> Self {
        Self::new(
            "NOT_MCP_DRAFT",
            "Only drafts created by create_reply_draft can be sent. The user sends their own drafts.",
        )
    }

    pub(crate) fn draft_changed() -> Self {
        Self::new(
            "DRAFT_CHANGED",
            "This draft was edited or the revision does not match. Nothing was sent. The user can send it from the app.",
        )
    }

    pub(crate) fn rate_limited() -> Self {
        Self::new(
            "RATE_LIMITED",
            "The limit of 10 sends per hour through MCP is reached. Nothing was sent.",
        )
    }

    pub(crate) fn internal() -> Self {
        Self::new(
            "INTERNAL",
            "Outlook Desktop could not complete the request.",
        )
    }
}
