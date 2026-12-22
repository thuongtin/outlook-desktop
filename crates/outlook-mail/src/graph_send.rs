//! Replying through Microsoft Graph: create a reply draft, fill it, send it.
//!
//! The client follows no redirects and retries nothing: a send that did not get
//! a clear answer is reported as `Unknown`.

use std::time::Duration;

use async_trait::async_trait;
use outlook_auth::OUTLOOK_USER_AGENT;
use outlook_core::{
    EmailAddress, OutgoingState, ReplyMode, ReplyRequest, SecretString, SendFailure, SendOutcome,
};
use reqwest::{Method, RequestBuilder, Response, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::graph::DEFAULT_GRAPH_BASE;
use crate::reply_headers::bracketed;
use crate::sender::{DraftIdSink, MailSender};

const PREFER_IMMUTABLE: &str = r#"IdType="ImmutableId""#;

#[derive(Clone)]
pub struct GraphSender {
    client: reqwest::Client,
    base_url: String,
}

#[derive(Deserialize)]
struct Draft {
    id: String,
    body: Option<DraftBody>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DraftBody {
    content_type: String,
    content: String,
}

/// Why a request did not produce a usable answer.
enum CallError {
    Status(StatusCode, Option<u64>),
    Connect,
    Transport,
}

impl CallError {
    /// Outcome for a step that runs before the send request: nothing was sent.
    fn before_send(self) -> SendOutcome {
        SendOutcome::Failed(match self {
            Self::Status(status, retry_after_ms) => status_failure(status, retry_after_ms),
            Self::Connect => SendFailure::NotSent {
                code: "connect".into(),
            },
            Self::Transport => SendFailure::NotSent {
                code: "network".into(),
            },
        })
    }

    fn status(&self) -> Option<StatusCode> {
        match self {
            Self::Status(status, _) => Some(*status),
            _ => None,
        }
    }
}

fn status_failure(status: StatusCode, retry_after_ms: Option<u64>) -> SendFailure {
    match status.as_u16() {
        401 => SendFailure::Unauthorized,
        403 => SendFailure::MissingPermission,
        429 => SendFailure::RateLimited { retry_after_ms },
        400..=499 => SendFailure::Rejected {
            code: format!("http_{}", status.as_u16()),
        },
        other => SendFailure::NotSent {
            code: format!("http_{other}"),
        },
    }
}

impl GraphSender {
    pub fn new(base_url: impl Into<String>) -> Result<Self, String> {
        Self::with_timeout(base_url, Duration::from_secs(30))
    }

    pub fn with_timeout(base_url: impl Into<String>, timeout: Duration) -> Result<Self, String> {
        let client = reqwest::Client::builder()
            .user_agent(OUTLOOK_USER_AGENT)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(timeout)
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            client,
            base_url: base_url.into().trim_end_matches('/').to_owned(),
        })
    }

    pub fn production() -> Result<Self, String> {
        Self::new(DEFAULT_GRAPH_BASE)
    }

    fn request(&self, token: &SecretString, method: Method, path: &str) -> RequestBuilder {
        self.client
            .request(method, format!("{}{path}", self.base_url))
            .bearer_auth(token.expose())
            .header("Prefer", PREFER_IMMUTABLE)
    }

    async fn call(request: RequestBuilder) -> Result<Response, CallError> {
        let response = request.send().await.map_err(|e| {
            if e.is_connect() {
                CallError::Connect
            } else {
                CallError::Transport
            }
        })?;
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        let retry_after_ms = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map(|secs| secs.saturating_mul(1000));
        Err(CallError::Status(status, retry_after_ms))
    }

    async fn is_draft(&self, token: &SecretString, id: &str) -> Result<bool, CallError> {
        let path = format!("/me/messages/{}?$select=isDraft", segment(id));
        let response = Self::call(self.request(token, Method::GET, &path)).await?;
        let value: Value = response.json().await.map_err(|_| CallError::Transport)?;
        value["isDraft"].as_bool().ok_or(CallError::Transport)
    }

    async fn find_by_internet_id(
        &self,
        token: &SecretString,
        internet_message_id: &str,
    ) -> Result<Option<String>, CallError> {
        let filter = format!(
            "internetMessageId eq '{}'",
            internet_message_id.replace('\'', "''")
        );
        let request = self
            .request(token, Method::GET, "/me/messages")
            .query(&[("$filter", filter.as_str()), ("$select", "id")]);
        let value: Value = Self::call(request)
            .await?
            .json()
            .await
            .map_err(|_| CallError::Transport)?;
        Ok(value["value"][0]["id"].as_str().map(str::to_owned))
    }

    async fn create_reply(
        &self,
        token: &SecretString,
        req: &ReplyRequest,
        source_id: &str,
    ) -> Result<Draft, CallError> {
        let action = match req.mode {
            ReplyMode::Reply => "createReply",
            ReplyMode::ReplyAll => "createReplyAll",
        };
        let path = format!("/me/messages/{}/{action}", segment(source_id));
        let request = self
            .request(token, Method::POST, &path)
            .header(reqwest::header::CONTENT_LENGTH, 0);
        Self::call(request)
            .await?
            .json()
            .await
            .map_err(|_| CallError::Transport)
    }

    /// Creates the reply draft, looking the source up again if it moved folders
    /// or its stored id is not a Graph id (mail synced over IMAP before the
    /// account signed in with Graph).
    async fn create_draft(
        &self,
        token: &SecretString,
        req: &ReplyRequest,
    ) -> Result<Draft, CallError> {
        match self.create_reply(token, req, &req.source_remote_id).await {
            Err(err)
                if matches!(
                    err.status(),
                    Some(StatusCode::NOT_FOUND | StatusCode::BAD_REQUEST)
                ) =>
            {
                // IMAP sync stores the id without brackets; Graph compares with them.
                let Some(internet_id) = bracketed(&req.source_message_id) else {
                    return Err(err);
                };
                match self.find_by_internet_id(token, &internet_id).await? {
                    Some(id) => self.create_reply(token, req, &id).await,
                    None => Err(err),
                }
            }
            other => other,
        }
    }

    async fn fill_draft(
        &self,
        token: &SecretString,
        req: &ReplyRequest,
        draft: &Draft,
    ) -> Result<(), CallError> {
        let body = draft.body.as_ref();
        let (content_type, content) = match body {
            Some(b) if b.content_type.eq_ignore_ascii_case("text") => {
                ("Text", format!("{}\n\n{}", req.body_text, b.content))
            }
            _ => {
                let html = body.map(|b| b.content.as_str()).unwrap_or_default();
                ("HTML", insert_reply_text(html, &req.body_text))
            }
        };
        let payload = json!({
            "subject": req.subject,
            "body": { "contentType": content_type, "content": content },
            "toRecipients": recipients(&req.to),
            "ccRecipients": recipients(&req.cc),
        });
        let path = format!("/me/messages/{}", segment(&draft.id));
        Self::call(self.request(token, Method::PATCH, &path).json(&payload))
            .await
            .map(drop)
    }

    async fn post_send(&self, token: &SecretString, draft_id: &str) -> SendOutcome {
        let path = format!("/me/messages/{}/send", segment(draft_id));
        let request = self
            .request(token, Method::POST, &path)
            .header(reqwest::header::CONTENT_LENGTH, 0);
        let unknown = |code: String| SendOutcome::Unknown { code };
        match Self::call(request).await {
            Ok(_) => SendOutcome::Accepted,
            Err(CallError::Status(status, retry_after_ms)) if status.is_client_error() => {
                SendOutcome::Failed(status_failure(status, retry_after_ms))
            }
            Err(CallError::Status(status, _)) => unknown(format!("http_{}", status.as_u16())),
            Err(err @ CallError::Connect) => err.before_send(),
            Err(CallError::Transport) => unknown("network".into()),
        }
    }

    /// The user asked to send an `unknown` reply again: the same draft, unchanged.
    async fn resend(&self, token: &SecretString, draft_id: &str) -> SendOutcome {
        match self.is_draft(token, draft_id).await {
            Ok(false) => SendOutcome::Accepted,
            Ok(true) => self.post_send(token, draft_id).await,
            Err(err) if err.status() == Some(StatusCode::UNAUTHORIZED) => err.before_send(),
            Err(err) => SendOutcome::Unknown {
                code: if err.status() == Some(StatusCode::NOT_FOUND) {
                    "draft_missing".into()
                } else {
                    "status_check_failed".into()
                },
            },
        }
    }

    /// Best effort: a leftover draft is harmless.
    async fn delete_draft(&self, token: &SecretString, draft_id: &str) {
        let path = format!("/me/messages/{}", segment(draft_id));
        let _ = Self::call(self.request(token, Method::DELETE, &path)).await;
    }

    /// Removes the draft left by a failed attempt so a fresh one can be built from
    /// the current text without inserting it twice.
    async fn drop_old_draft(
        &self,
        token: &SecretString,
        draft_id: &str,
        sink: &dyn DraftIdSink,
    ) -> Option<SendOutcome> {
        let exists = match self.is_draft(token, draft_id).await {
            Ok(true) => true,
            // The draft left Drafts (sent by hand?): let the user check first.
            Ok(false) => {
                return Some(SendOutcome::Unknown {
                    code: "previous_draft_sent".into(),
                });
            }
            Err(err) if err.status() == Some(StatusCode::NOT_FOUND) => false,
            Err(err) => return Some(err.before_send()),
        };
        // Forgotten first, so the stored id never points at a deleted draft.
        if sink.save(None).await.is_err() {
            return Some(draft_save_failed());
        }
        if exists {
            self.delete_draft(token, draft_id).await;
        }
        None
    }
}

#[async_trait]
impl MailSender for GraphSender {
    async fn send_reply(
        &self,
        token: &SecretString,
        req: &ReplyRequest,
        sink: &dyn DraftIdSink,
    ) -> SendOutcome {
        if let Some(old) = req.remote_draft_id.as_deref() {
            if req.resend {
                return self.resend(token, old).await;
            }
            if let Some(outcome) = self.drop_old_draft(token, old, sink).await {
                return outcome;
            }
        }
        let draft = match self.create_draft(token, req).await {
            Ok(draft) => draft,
            Err(err) => return err.before_send(),
        };
        if let Err(err) = self.fill_draft(token, req, &draft).await {
            self.delete_draft(token, &draft.id).await;
            return err.before_send();
        }
        // Saved only now: "send again" posts a stored draft as it is.
        if sink.save(Some(&draft.id)).await.is_err() {
            return draft_save_failed();
        }
        self.post_send(token, &draft.id).await
    }

    async fn check_unknown(
        &self,
        token: &SecretString,
        req: &ReplyRequest,
    ) -> Option<OutgoingState> {
        let Some(id) = req.remote_draft_id.as_deref() else {
            return Some(OutgoingState::Unknown);
        };
        Some(match self.is_draft(token, id).await {
            Ok(false) => OutgoingState::Sent,
            _ => OutgoingState::Unknown,
        })
    }
}

fn draft_save_failed() -> SendOutcome {
    SendOutcome::Failed(SendFailure::NotSent {
        code: "draft_save_failed".into(),
    })
}

fn segment(id: &str) -> String {
    url::form_urlencoded::byte_serialize(id.as_bytes()).collect()
}

fn recipients(list: &[EmailAddress]) -> Vec<Value> {
    list.iter()
        .map(|a| json!({ "emailAddress": { "address": a.address, "name": a.name } }))
        .collect()
}

/// Escapes plain text, keeping line breaks and indentation.
fn text_to_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 64);
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    for (index, line) in normalized.split('\n').enumerate() {
        if index > 0 {
            out.push_str("<br>");
        }
        let mut after_space = true;
        for c in line.chars() {
            match c {
                ' ' if after_space => out.push_str("&nbsp;"),
                '\t' => out.push_str("&nbsp;&nbsp;&nbsp;&nbsp;"),
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                '\'' => out.push_str("&#39;"),
                other => out.push(other),
            }
            after_space = c == ' ';
        }
    }
    out
}

/// Byte offset just after the opening `<body ...>` tag, or 0 without one.
fn body_start(html: &str) -> usize {
    let lower = html.to_ascii_lowercase();
    let Some(open) = lower.match_indices("<body").map(|(i, _)| i).find(|i| {
        lower[i + 5..].starts_with(|c: char| c == '>' || c == '/' || c.is_ascii_whitespace())
    }) else {
        return 0;
    };
    let mut quote = None;
    for (offset, c) in html[open..].char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, '>') => return open + offset + 1,
            _ => {}
        }
    }
    0
}

fn insert_reply_text(html: &str, text: &str) -> String {
    let at = body_start(html);
    format!(
        "{}<div>{}<br><br></div>{}",
        &html[..at],
        text_to_html(text),
        &html[at..]
    )
}

#[cfg(test)]
#[path = "graph_send_tests.rs"]
mod tests;
