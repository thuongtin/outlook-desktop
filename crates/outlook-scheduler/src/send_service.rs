//! Sends stored replies. The store's guarded state changes decide who may touch
//! the network; this service never retries a send, except once after refreshing
//! an access token the server refused.

use std::sync::Arc;

use async_trait::async_trait;
use outlook_auth::{AuthError, TokenManager, ValidAccessToken};
use outlook_core::{
    InstanceLock, OutgoingState, ProtocolKind, ReplyRequest, SendCapability, SendFailure,
    SendOutcome, send_capability,
};
use outlook_mail::{DraftIdSink, MailSender};
use outlook_store::{OutgoingMessage, Store, StoreError};

#[derive(Debug, thiserror::Error)]
pub enum SendError {
    #[error("reply not found")]
    NotFound,
    /// Stale revision, or the reply is not in a state that allows this action.
    #[error("reply changed or is already being sent")]
    Conflict,
    #[error(transparent)]
    Store(#[from] StoreError),
}

pub struct MailSenders {
    pub graph: Arc<dyn MailSender>,
    pub imap: Arc<dyn MailSender>,
}

impl MailSenders {
    fn for_protocol(&self, protocol: ProtocolKind) -> &dyn MailSender {
        match protocol {
            ProtocolKind::Imap => self.imap.as_ref(),
            ProtocolKind::Graph | ProtocolKind::Auto => self.graph.as_ref(),
        }
    }
}

pub struct SendService {
    store: Store,
    tokens: TokenManager,
    senders: MailSenders,
    /// Held so that only the instance owning the database can send.
    _lock: Arc<InstanceLock>,
}

struct DraftSink<'a> {
    store: &'a Store,
    id: i64,
    now_ms: i64,
}

#[async_trait]
impl DraftIdSink for DraftSink<'_> {
    async fn save(&self, remote_draft_id: Option<&str>) -> Result<(), String> {
        match self
            .store
            .set_outgoing_remote_draft(self.id, remote_draft_id, self.now_ms)
        {
            Ok(true) => Ok(()),
            Ok(false) => Err("reply is no longer being sent".into()),
            Err(err) => Err(err.to_string()),
        }
    }
}

fn token_failure(err: &AuthError) -> SendFailure {
    match err {
        AuthError::NoRefreshToken(_) | AuthError::OAuth { .. } => SendFailure::Unauthorized,
        AuthError::Network(_) => SendFailure::NotSent {
            code: "token_network".into(),
        },
        _ => SendFailure::NotSent {
            code: "token_error".into(),
        },
    }
}

impl SendService {
    pub fn new(
        store: Store,
        tokens: TokenManager,
        senders: MailSenders,
        lock: Arc<InstanceLock>,
    ) -> Self {
        Self {
            store,
            tokens,
            senders,
            _lock: lock,
        }
    }

    /// Sends a `draft` or `failed` reply at exactly the revision the user saw.
    pub async fn send_draft(
        &self,
        draft_id: i64,
        revision: i64,
        now_ms: i64,
    ) -> Result<OutgoingState, SendError> {
        self.load(draft_id)?;
        if !self.store.begin_send(draft_id, revision, now_ms)? {
            return Err(SendError::Conflict);
        }
        self.deliver(draft_id, false, now_ms).await
    }

    /// Sends an `unknown` reply again. Only for an explicit user request.
    pub async fn send_again(
        &self,
        draft_id: i64,
        revision: i64,
        now_ms: i64,
    ) -> Result<OutgoingState, SendError> {
        self.load(draft_id)?;
        if !self.store.begin_resend(draft_id, revision, now_ms)? {
            return Err(SendError::Conflict);
        }
        self.deliver(draft_id, true, now_ms).await
    }

    /// Asks the server what happened to an `unknown` reply. Never sends.
    pub async fn check_status(
        &self,
        draft_id: i64,
        now_ms: i64,
    ) -> Result<OutgoingState, SendError> {
        let row = self.load(draft_id)?;
        if row.state != OutgoingState::Unknown {
            return Ok(row.state);
        }
        let Ok(token) = self
            .tokens
            .get_valid_access_token(row.account_id, now_ms, false)
            .await
        else {
            return Ok(row.state);
        };
        let req = self.request(&row, true)?;
        let found = self
            .senders
            .for_protocol(token.protocol)
            .check_unknown(&token.access_token, &req)
            .await;
        if found == Some(OutgoingState::Sent) {
            self.store.confirm_unknown_sent(draft_id, now_ms)?;
        }
        Ok(self.load(draft_id)?.state)
    }

    fn load(&self, draft_id: i64) -> Result<OutgoingMessage, SendError> {
        self.store
            .get_outgoing(draft_id)?
            .ok_or(SendError::NotFound)
    }

    fn request(&self, row: &OutgoingMessage, resend: bool) -> Result<ReplyRequest, SendError> {
        let account = self
            .store
            .get_account(row.account_id)?
            .ok_or(SendError::NotFound)?;
        Ok(ReplyRequest {
            source_remote_id: row.source_remote_id.clone(),
            source_message_id: row.source_internet_id.clone(),
            mode: row.content.mode,
            from: account.email,
            to: row.content.to.clone(),
            cc: row.content.cc.clone(),
            subject: row.content.subject.clone(),
            body_text: row.content.body_text.clone(),
            quoted_text: row.quoted_text.clone(),
            headers: row.headers.clone(),
            remote_draft_id: row.remote_draft_id.clone(),
            resend,
            local_id: format!("{}.{}", row.id, row.created_at),
        })
    }

    /// Runs the send for a row already claimed as `sending`, then records the result.
    async fn deliver(
        &self,
        draft_id: i64,
        resend: bool,
        now_ms: i64,
    ) -> Result<OutgoingState, SendError> {
        let outcome = self.attempt(draft_id, resend, now_ms).await?;
        let (state, code) = match &outcome {
            SendOutcome::Accepted => (OutgoingState::Sent, None),
            // A failed resend says nothing about the first attempt.
            SendOutcome::Failed(failure) if resend => {
                (OutgoingState::Unknown, Some(failure.code()))
            }
            SendOutcome::Failed(failure) => (OutgoingState::Failed, Some(failure.code())),
            SendOutcome::Unknown { code } => (OutgoingState::Unknown, Some(code.as_str())),
        };
        self.store.finish_send(draft_id, state, code, now_ms)?;
        Ok(self.load(draft_id)?.state)
    }

    async fn attempt(
        &self,
        draft_id: i64,
        resend: bool,
        now_ms: i64,
    ) -> Result<SendOutcome, SendError> {
        let account_id = self.load(draft_id)?.account_id;
        let token = match self
            .tokens
            .get_valid_access_token(account_id, now_ms, false)
            .await
        {
            Ok(token) => token,
            Err(err) => return Ok(SendOutcome::Failed(token_failure(&err))),
        };
        let outcome = self.submit(draft_id, resend, now_ms, &token).await?;
        if outcome != SendOutcome::Failed(SendFailure::Unauthorized) {
            return Ok(outcome);
        }
        match self
            .tokens
            .get_valid_access_token(account_id, now_ms, true)
            .await
        {
            Ok(fresh) => self.submit(draft_id, resend, now_ms, &fresh).await,
            Err(err) => Ok(SendOutcome::Failed(token_failure(&err))),
        }
    }

    async fn submit(
        &self,
        draft_id: i64,
        resend: bool,
        now_ms: i64,
        token: &ValidAccessToken,
    ) -> Result<SendOutcome, SendError> {
        if send_capability(token.protocol, &token.scope) == SendCapability::Missing {
            return Ok(SendOutcome::Failed(SendFailure::MissingPermission));
        }
        // Reloaded each time: an earlier attempt may have saved a server draft id.
        let req = self.request(&self.load(draft_id)?, resend)?;
        let sink = DraftSink {
            store: &self.store,
            id: draft_id,
            now_ms,
        };
        Ok(self
            .senders
            .for_protocol(token.protocol)
            .send_reply(&token.access_token, &req, &sink)
            .await)
    }
}

#[cfg(test)]
#[path = "send_service_tests.rs"]
mod tests;
