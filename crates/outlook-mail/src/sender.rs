//! Sending replies. Separate from [`crate::MailBackend`] so reading code and its
//! mocks are unaffected.

use async_trait::async_trait;
use outlook_core::{OutgoingState, ReplyRequest, SecretString, SendOutcome};

/// Persists the id of the server draft that may be sent. An id is stored only
/// once the draft holds the user's reply, and before anything is sent; `None`
/// forgets a draft that is being replaced.
#[async_trait]
pub trait DraftIdSink: Send + Sync {
    async fn save(&self, remote_draft_id: Option<&str>) -> Result<(), String>;
}

#[async_trait]
pub trait MailSender: Send + Sync {
    /// Never retries a send on its own. `Unknown` means the message may be out.
    async fn send_reply(
        &self,
        token: &SecretString,
        req: &ReplyRequest,
        sink: &dyn DraftIdSink,
    ) -> SendOutcome;

    /// `None` when the protocol cannot tell what happened to a sent message.
    async fn check_unknown(
        &self,
        token: &SecretString,
        req: &ReplyRequest,
    ) -> Option<OutgoingState>;
}
