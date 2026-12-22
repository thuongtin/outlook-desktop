//! The two methods that write: creating a reply draft and sending it. The client
//! never names a recipient, and the stored row is the only source for the answer
//! to "was it sent".

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use outlook_core::{McpAccessLevel, OutgoingState, ReplyMode};
use outlook_store::{McpDraft, NewOutgoing, OutgoingMessage, Store};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::handlers::{Fence, Handlers};
use crate::protocol::IpcError;

pub(crate) const SENDS_PER_HOUR: usize = 10;
const MAX_REPLY_CHARS: usize = 20_000;
const MAX_REQUEST_ID_CHARS: usize = 128;
/// Shorter than the request deadline, so a slow send is still answered.
const SEND_WAIT: Duration = Duration::from_secs(25);

/// What only the app can do.
#[async_trait]
pub trait ReplyActions: Send + Sync {
    /// Recipients, subject and quote for a reply, without writing anything.
    async fn compose(&self, message_id: i64, mode: ReplyMode) -> Result<NewOutgoing, ()>;
    /// Sends the draft if it is still at `revision`. The outcome is read from the row.
    async fn send(&self, draft_id: i64, revision: i64);
    /// Tells the user that a reply left, or may have left, on a client's request.
    fn sent_via_mcp(&self, state: OutgoingState);
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Mode {
    Reply,
    ReplyAll,
}

impl From<Mode> for ReplyMode {
    fn from(mode: Mode) -> Self {
        match mode {
            Mode::Reply => Self::Reply,
            Mode::ReplyAll => Self::ReplyAll,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CreateParams {
    message_id: i64,
    mode: Mode,
    body: String,
    request_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SendParams {
    draft_id: i64,
    revision: i64,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn valid_request_id(id: &str) -> bool {
    (1..=MAX_REQUEST_ID_CHARS).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
}

fn draft_answer(row: &OutgoingMessage) -> Result<Value, IpcError> {
    // Recipients and subject come from the mail, so they are marked like it.
    let fence = Fence::new()?;
    let list = |addresses: &[outlook_core::EmailAddress]| -> Vec<String> {
        addresses.iter().map(|a| fence.address(a)).collect()
    };
    Ok(json!({
        "untrusted_content": true,
        "marker": format!("mail-{}", fence.0),
        "draft_id": row.id,
        "revision": row.revision,
        "state": row.state.as_str(),
        "message_id": row.source_message_id,
        "mode": row.content.mode.as_str(),
        "to": list(&row.content.to),
        "cc": list(&row.content.cc),
        "subject": fence.wrap(&row.content.subject),
    }))
}

/// Only codes listed here reach a client: others may carry a server's own text.
fn failure_reason(code: Option<&str>) -> &'static str {
    match code {
        Some("missing_permission") => "missing_permission",
        Some("smtp_disabled") => "smtp_disabled",
        Some("unauthorized") => "unauthorized",
        Some("rate_limited") => "rate_limited",
        _ => "send_failed",
    }
}

fn send_answer(row: Option<&OutgoingMessage>) -> Value {
    match row.map(|row| (row.state, row)) {
        Some((OutgoingState::Sent, _)) => json!({
            "result": "accepted",
            "message": "The mail server accepted the reply. That is not proof of delivery.",
        }),
        Some((OutgoingState::Failed | OutgoingState::Draft, row)) => json!({
            "result": "failed",
            "reason": failure_reason(row.error_code.as_deref()),
            "message": "The reply was not sent. The draft is kept in Outlook Desktop.",
        }),
        _ => unknown_answer(),
    }
}

fn unknown_answer() -> Value {
    json!({
        "result": "unknown",
        "message": "It is not known whether the reply was sent. Do not retry and do not \
                    create another reply: ask the user to check it in Outlook Desktop.",
    })
}

impl Handlers {
    pub(crate) async fn create_reply_draft(
        &self,
        request: CreateParams,
    ) -> Result<Value, IpcError> {
        let length = request.body.chars().count();
        if request.body.trim().is_empty()
            || length > MAX_REPLY_CHARS
            || !valid_request_id(&request.request_id)
        {
            return Err(IpcError::invalid_params());
        }
        let mode = ReplyMode::from(request.mode);
        let replay = |row: OutgoingMessage| {
            let same = row.source_message_id == Some(request.message_id)
                && row.content.mode == mode
                // Past revision 1 the user has edited it, so the text may differ.
                && (row.revision != 1 || row.content.body_text == request.body);
            if same {
                draft_answer(&row)
            } else {
                Err(IpcError::request_id_reused())
            }
        };
        if let Some(row) = self
            .store
            .mcp_draft_by_request(&request.request_id)
            .map_err(|_| IpcError::internal())?
        {
            return replay(row);
        }
        self.detail(request.message_id)?;
        let unsent = self
            .store
            .latest_outgoing_for_message(request.message_id)
            .map_err(|_| IpcError::internal())?
            .is_some_and(|row| row.state != OutgoingState::Sent);
        if unsent {
            return Err(IpcError::draft_exists());
        }
        let mut new = self
            .replies
            .compose(request.message_id, mode)
            .await
            .map_err(|()| IpcError::reply_unavailable())?;
        if new.content.to.is_empty() {
            return Err(IpcError::no_recipient());
        }
        new.content.body_text = request.body.clone();
        // Composing may have gone to the server; the level may be lower by now.
        self.require(McpAccessLevel::ReadAndDraft)?;
        match self
            .store
            .create_mcp_draft(&new, &request.request_id, now_ms())
            .map_err(|_| IpcError::internal())?
        {
            McpDraft::Created(row) => draft_answer(&row),
            McpDraft::Replayed(row) => replay(row),
            McpDraft::Exists => Err(IpcError::draft_exists()),
        }
    }

    pub(crate) async fn send_reply(&self, request: SendParams) -> Result<Value, IpcError> {
        let row = self
            .store
            .get_outgoing(request.draft_id)
            .map_err(|_| IpcError::internal())?
            .ok_or_else(IpcError::draft_not_found)?;
        if !self
            .store
            .is_mcp_draft(row.id)
            .map_err(|_| IpcError::internal())?
        {
            return Err(IpcError::not_mcp_draft());
        }
        // An edit by the user moves the revision: their text is theirs to send.
        if row.revision != 1 || request.revision != row.revision {
            return Err(IpcError::draft_changed());
        }
        match row.state {
            OutgoingState::Draft | OutgoingState::Failed => {}
            _ => return Ok(send_answer(Some(&row))),
        }
        if !self
            .store
            .reserve_mcp_send(SENDS_PER_HOUR, now_ms())
            .map_err(|_| IpcError::internal())?
        {
            return Err(IpcError::rate_limited());
        }
        // Nothing may be awaited between this check and the send.
        self.require(McpAccessLevel::ReadDraftAndSend)?;
        // Its own task: a client that goes away, or access being turned off, must
        // not cancel a send halfway.
        let task = tokio::spawn(send_and_report(
            self.store.clone(),
            Arc::clone(&self.replies),
            row.id,
            row.revision,
        ));
        Ok(match tokio::time::timeout(SEND_WAIT, task).await {
            Ok(Ok(row)) => send_answer(row.as_ref()),
            _ => unknown_answer(),
        })
    }
}

async fn send_and_report(
    store: Store,
    replies: Arc<dyn ReplyActions>,
    draft_id: i64,
    revision: i64,
) -> Option<OutgoingMessage> {
    replies.send(draft_id, revision).await;
    let row = store.get_outgoing(draft_id).ok().flatten();
    match row.as_ref().map(|row| row.state) {
        Some(state @ (OutgoingState::Sent | OutgoingState::Unknown)) => replies.sent_via_mcp(state),
        // The row could not be read back: the reply may be gone.
        None => replies.sent_via_mcp(OutgoingState::Unknown),
        _ => {}
    }
    row
}
