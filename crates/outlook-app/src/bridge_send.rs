//! Replying to a stored message: draft preparation and the calls into `SendService`.

use std::sync::Arc;

use outlook_core::{
    EmailAddress, MessageDetail, OutgoingState, RecipientSource, ReplyHeaders, ReplyMode,
    quote_original, reply_recipients, reply_subject,
};
use outlook_mail::{headers_truncated, parse_reply_headers};
use outlook_scheduler::{MailScheduler, SendService};
use outlook_store::{DraftContent, NewOutgoing, OutgoingMessage, Store};

/// How the header block of the original message is completed when the cached one is not enough.
#[derive(Clone)]
pub enum HeaderSource {
    Server {
        scheduler: Arc<MailScheduler>,
    },
    /// Demo and test vault: only what is already stored, never the network.
    CacheOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendAction {
    Send,
    SendAgain,
    CheckStatus,
}

#[derive(Clone)]
pub struct ReplyController {
    store: Store,
    /// `None` when another instance holds the database lock.
    service: Option<Arc<SendService>>,
    headers: HeaderSource,
}

const HEADERS_UNAVAILABLE: &str = "Could not load the full message headers. Try again.";
const ALREADY_CHANGED: &str = "This reply changed or is already being sent.";

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

impl ReplyController {
    pub fn new(store: Store, service: Option<Arc<SendService>>, headers: HeaderSource) -> Self {
        Self {
            store,
            service,
            headers,
        }
    }

    pub fn can_send(&self) -> bool {
        self.service.is_some()
    }

    pub fn is_offline(&self) -> bool {
        matches!(self.headers, HeaderSource::CacheOnly)
    }

    pub fn get(&self, id: i64) -> Option<OutgoingMessage> {
        self.store.get_outgoing(id).ok().flatten()
    }

    /// The reply to show under a message: the newest one that has not been sent.
    pub fn unsent_for(&self, message_id: i64) -> Option<OutgoingMessage> {
        self.store
            .latest_outgoing_for_message(message_id)
            .ok()
            .flatten()
            .filter(|row| row.state != OutgoingState::Sent)
    }

    /// Returns the unsent reply for the message, creating it with complete headers.
    pub async fn prepare(
        &self,
        message_id: i64,
        mode: ReplyMode,
    ) -> Result<OutgoingMessage, String> {
        if let Some(row) = self.unsent_for(message_id) {
            if row.state.is_editable() && row.content.mode != mode {
                return self.set_mode(row.id, mode);
            }
            return Ok(row);
        }
        let new = self.compose(message_id, mode).await?;
        self.store
            .open_outgoing_draft(&new, now_ms())
            .map_err(|err| format!("Could not save the reply: {err}"))
    }

    /// An empty reply to the message with its recipients and quote. Writes no reply.
    pub async fn compose(&self, message_id: i64, mode: ReplyMode) -> Result<NewOutgoing, String> {
        let mut detail = self.detail(message_id)?;
        if detail.raw_headers.is_none()
            && let HeaderSource::Server { scheduler, .. } = &self.headers
        {
            detail = scheduler.load_message_body(message_id, false).await?;
        }
        let headers = self.reply_headers(&detail).await?;
        let summary = &detail.summary;
        let sender = sender_of(&detail);
        let (to, cc) = recipients(mode, &detail, &headers);
        let body = detail.body_text.as_deref().unwrap_or(&summary.snippet);
        Ok(NewOutgoing {
            account_id: summary.account_id,
            source_message_id: message_id,
            source_remote_id: summary.remote_id.clone(),
            source_internet_id: summary.internet_message_id.clone(),
            content: DraftContent {
                mode,
                to,
                cc,
                subject: reply_subject(&summary.subject),
                body_text: String::new(),
            },
            quoted_text: quote_original(&sender, summary.received_at, body),
            headers,
        })
    }

    fn detail(&self, message_id: i64) -> Result<MessageDetail, String> {
        self.store
            .get_message_detail(message_id)
            .ok()
            .flatten()
            .ok_or_else(|| "This message is no longer stored.".to_owned())
    }

    /// Sending must not start from a partial header block: `Reply-To` may be in the lost part.
    async fn reply_headers(&self, detail: &MessageDetail) -> Result<ReplyHeaders, String> {
        let cached = detail.raw_headers.as_deref();
        match &self.headers {
            HeaderSource::CacheOnly => {
                Ok(parse_reply_headers(cached.unwrap_or_default().as_bytes()))
            }
            HeaderSource::Server { scheduler } => {
                if let Some(raw) = cached
                    && !headers_truncated(raw)
                {
                    return Ok(parse_reply_headers(raw.as_bytes()));
                }
                let raw = scheduler
                    .engine()
                    .fetch_message_mime(detail, now_ms())
                    .await
                    .map_err(|_| HEADERS_UNAVAILABLE)?;
                Ok(parse_reply_headers(&raw))
            }
        }
    }

    /// Switches between Reply and Reply all, recomputing the recipients.
    pub fn set_mode(&self, id: i64, mode: ReplyMode) -> Result<OutgoingMessage, String> {
        let row = self.get(id).ok_or(ALREADY_CHANGED)?;
        let message_id = row
            .source_message_id
            .ok_or("The original message is no longer stored.")?;
        let detail = self.detail(message_id)?;
        let (to, cc) = recipients(mode, &detail, &row.headers);
        let content = DraftContent {
            mode,
            to,
            cc,
            ..row.content.clone()
        };
        self.save(id, row.revision, &content)
            .ok_or(ALREADY_CHANGED)?;
        self.get(id).ok_or_else(|| ALREADY_CHANGED.to_owned())
    }

    /// Returns the new revision, or `None` when the stored reply moved on.
    pub fn save(&self, id: i64, revision: i64, content: &DraftContent) -> Option<i64> {
        match self
            .store
            .save_outgoing_draft(id, revision, content, now_ms())
        {
            Ok(saved) => saved,
            Err(err) => {
                tracing::warn!("could not save a reply draft: {err}");
                None
            }
        }
    }

    /// Runs one explicit user action. Nothing here is retried on its own.
    pub async fn run(
        &self,
        action: SendAction,
        id: i64,
        revision: i64,
    ) -> Result<OutgoingState, String> {
        let service = self
            .service
            .as_ref()
            .ok_or("Another window is already running background tasks")?;
        let result = match action {
            SendAction::Send => service.send_draft(id, revision, now_ms()).await,
            SendAction::SendAgain => service.send_again(id, revision, now_ms()).await,
            SendAction::CheckStatus => service.check_status(id, now_ms()).await,
        };
        result.map_err(|err| err.to_string())
    }

    pub fn mark_sent(&self, id: i64) -> bool {
        // Only the instance that sends may rewrite the outcome of a send.
        self.can_send()
            && self
                .store
                .confirm_unknown_sent(id, now_ms())
                .unwrap_or(false)
    }

    pub fn discard(&self, id: i64) -> bool {
        self.store.discard_outgoing(id).unwrap_or(false)
    }
}

fn sender_of(detail: &MessageDetail) -> EmailAddress {
    EmailAddress {
        name: detail.summary.sender_name.clone(),
        address: detail.summary.sender_email.clone(),
    }
}

fn recipients(
    mode: ReplyMode,
    detail: &MessageDetail,
    headers: &ReplyHeaders,
) -> (Vec<EmailAddress>, Vec<EmailAddress>) {
    reply_recipients(
        mode,
        &RecipientSource {
            own_address: &detail.summary.account_email,
            from: sender_of(detail),
            reply_to: &headers.reply_to,
            to: &detail.to,
            cc: &detail.cc,
        },
    )
}

#[cfg(test)]
#[path = "bridge_send_tests.rs"]
mod tests;
