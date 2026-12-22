//! The methods clients may call. The access level is read from the store on
//! every call, and answers are built from dedicated types so that no account
//! secret, identifier or raw error can slip into them.

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat};
use outlook_core::{EmailAddress, McpAccessLevel, MessageDetail, SearchQuery};
use outlook_store::Store;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::auth::random_hex;
use crate::protocol::IpcError;
use crate::replies::ReplyActions;

const DEFAULT_SEARCH_LIMIT: usize = 20;
const MAX_SEARCH_LIMIT: usize = 50;
const DEFAULT_BODY_CHARS: usize = 10_000;
const MAX_BODY_CHARS: usize = 40_000;
const MAX_QUERY_CHARS: usize = 500;
const MAX_LISTED_ADDRESSES: usize = 50;

/// Downloads a message that is not stored in full yet.
#[async_trait]
pub trait BodyLoader: Send + Sync {
    async fn load_body(&self, message_id: i64) -> Result<(), ()>;
}

#[derive(Clone)]
pub struct Handlers {
    pub(crate) store: Store,
    loader: Arc<dyn BodyLoader>,
    pub(crate) replies: Arc<dyn ReplyActions>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoParams {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchParams {
    #[serde(default)]
    query: String,
    account_id: Option<i64>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadParams {
    id: i64,
    max_chars: Option<usize>,
}

#[derive(Serialize)]
struct AccountDto {
    id: i64,
    email: String,
    status: &'static str,
    protocol: &'static str,
    unread_count: u32,
}

#[derive(Serialize)]
struct SummaryDto {
    id: i64,
    account_id: i64,
    received_at: String,
    from: String,
    subject: String,
    snippet: String,
    unread: bool,
    has_attachments: bool,
}

#[derive(Serialize)]
struct AttachmentDto {
    filename: String,
    content_type: String,
    size_bytes: usize,
}

#[derive(Serialize)]
struct MessageDto {
    untrusted_content: bool,
    marker: String,
    id: i64,
    account_id: i64,
    received_at: String,
    from: String,
    to: Vec<String>,
    cc: Vec<String>,
    subject: String,
    body_status: &'static str,
    body_text: Option<String>,
    body_truncated: bool,
    attachments: Vec<AttachmentDto>,
}

#[derive(Serialize)]
struct RuleDto {
    name: String,
    enabled: bool,
    definition: Value,
}

/// Wraps text written by a sender in markers it cannot forge, because the nonce
/// is chosen after the mail arrived.
pub(crate) struct Fence(pub(crate) String);

impl Fence {
    pub(crate) fn new() -> Result<Self, IpcError> {
        Ok(Self(random_hex::<8>().map_err(|_| IpcError::internal())?))
    }

    pub(crate) fn wrap(&self, text: &str) -> String {
        let nonce = &self.0;
        format!("<mail-{nonce}>{text}</mail-{nonce}>")
    }

    pub(crate) fn address(&self, address: &EmailAddress) -> String {
        self.wrap(&display_address(&address.name, &address.address))
    }
}

fn display_address(name: &str, address: &str) -> String {
    if name.trim().is_empty() {
        address.to_owned()
    } else {
        format!("{} <{address}>", name.trim())
    }
}

fn timestamp(ms: i64) -> String {
    DateTime::from_timestamp_millis(ms)
        .map(|at| at.to_rfc3339_opts(SecondsFormat::Secs, true))
        .unwrap_or_default()
}

/// Text of an HTML body, for mail that has no plain part.
fn text_from_html(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 2);
    let mut tag = None::<String>;
    for ch in html.chars() {
        match (&mut tag, ch) {
            (None, '<') => tag = Some(String::new()),
            (None, _) => out.push(ch),
            (Some(name), '>') => {
                let name = name.trim_start_matches('/');
                let name = name.split([' ', '/', '\n', '\t']).next().unwrap_or("");
                let block = matches!(
                    name.to_ascii_lowercase().as_str(),
                    "br" | "p" | "div" | "tr" | "li" | "h1" | "h2" | "h3" | "table"
                );
                out.push(if block { '\n' } else { ' ' });
                tag = None;
            }
            (Some(name), _) => name.push(ch),
        }
    }
    let out = out
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    out.lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn params<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, IpcError> {
    let value = match value {
        Value::Null => Value::Object(serde_json::Map::new()),
        other => other,
    };
    serde_json::from_value(value).map_err(|_| IpcError::invalid_params())
}

fn to_value<T: Serialize>(value: T) -> Result<Value, IpcError> {
    serde_json::to_value(value).map_err(|_| IpcError::internal())
}

impl Handlers {
    pub fn new(store: Store, loader: Arc<dyn BodyLoader>, replies: Arc<dyn ReplyActions>) -> Self {
        Self {
            store,
            loader,
            replies,
        }
    }

    pub(crate) fn require(&self, needed: McpAccessLevel) -> Result<(), IpcError> {
        let level = self
            .store
            .load_mcp_config()
            .map_err(|_| IpcError::internal())?
            .level;
        if level == McpAccessLevel::Off {
            return Err(IpcError::disabled());
        }
        if level < needed {
            return Err(IpcError::permission_denied());
        }
        Ok(())
    }

    pub(crate) async fn call(&self, method: &str, raw: Value) -> Result<Value, IpcError> {
        let needed = match method {
            "list_accounts" | "search_messages" | "read_message" | "list_rules" => {
                McpAccessLevel::Read
            }
            "create_reply_draft" => McpAccessLevel::ReadAndDraft,
            "send_reply" => McpAccessLevel::ReadDraftAndSend,
            _ => return Err(IpcError::unknown_method()),
        };
        self.require(needed)?;
        // These check the level again right before they act. Checking afterwards
        // would only hide from the client what already happened.
        match method {
            "create_reply_draft" => return self.create_reply_draft(params(raw)?).await,
            "send_reply" => return self.send_reply(params(raw)?).await,
            _ => {}
        }
        let result = match method {
            "list_accounts" => {
                params::<NoParams>(raw)?;
                self.list_accounts()
            }
            "search_messages" => self.search_messages(params(raw)?),
            "read_message" => self.read_message(params(raw)?).await,
            _ => {
                params::<NoParams>(raw)?;
                self.list_rules()
            }
        }?;
        // The level may have been lowered while a body was downloading.
        self.require(needed)?;
        Ok(result)
    }

    fn list_accounts(&self) -> Result<Value, IpcError> {
        let accounts: Vec<AccountDto> = self
            .store
            .list_accounts()
            .map_err(|_| IpcError::internal())?
            .into_iter()
            .map(|a| AccountDto {
                id: a.id,
                email: a.email,
                status: a.status.as_str(),
                protocol: a.protocol.as_str(),
                unread_count: a.unread_count,
            })
            .collect();
        Ok(serde_json::json!({ "accounts": to_value(accounts)? }))
    }

    fn search_messages(&self, request: SearchParams) -> Result<Value, IpcError> {
        let limit = request.limit.unwrap_or(DEFAULT_SEARCH_LIMIT);
        if !(1..=MAX_SEARCH_LIMIT).contains(&limit)
            || request.query.chars().count() > MAX_QUERY_CHARS
        {
            return Err(IpcError::invalid_params());
        }
        let fence = Fence::new()?;
        let messages: Vec<SummaryDto> = self
            .store
            .search_messages_fts(&SearchQuery {
                text: request.query,
                account_id: request.account_id,
                limit,
                ..SearchQuery::default()
            })
            .map_err(|_| IpcError::internal())?
            .into_iter()
            .map(|m| SummaryDto {
                id: m.id,
                account_id: m.account_id,
                received_at: timestamp(m.received_at),
                from: fence.wrap(&display_address(&m.sender_name, &m.sender_email)),
                subject: fence.wrap(&m.subject),
                snippet: fence.wrap(&m.snippet),
                unread: !m.is_read,
                has_attachments: m.has_attachments,
            })
            .collect();
        Ok(serde_json::json!({
            "untrusted_content": true,
            "marker": format!("mail-{}", fence.0),
            "messages": to_value(messages)?,
        }))
    }

    pub(crate) fn detail(&self, id: i64) -> Result<MessageDetail, IpcError> {
        self.store
            .get_message_detail(id)
            .map_err(|_| IpcError::internal())?
            .ok_or_else(IpcError::not_found)
    }

    async fn read_message(&self, request: ReadParams) -> Result<Value, IpcError> {
        let max_chars = request.max_chars.unwrap_or(DEFAULT_BODY_CHARS);
        if !(1..=MAX_BODY_CHARS).contains(&max_chars) {
            return Err(IpcError::invalid_params());
        }
        let mut detail = self.detail(request.id)?;
        // A failed download still returns the headers.
        if !detail.summary.has_cached_body && self.loader.load_body(request.id).await.is_ok() {
            detail = self.detail(request.id)?;
        }
        let body = detail
            .body_text
            .filter(|text| !text.trim().is_empty())
            .or_else(|| detail.body_html_sanitized.as_deref().map(text_from_html));
        let fence = Fence::new()?;
        let truncated = body
            .as_ref()
            .is_some_and(|text| text.chars().nth(max_chars).is_some());
        let body_text = body.map(|text| {
            let cut: String = text.chars().take(max_chars).collect();
            fence.wrap(&cut)
        });
        let summary = detail.summary;
        let list = |addresses: &[EmailAddress]| {
            addresses
                .iter()
                .take(MAX_LISTED_ADDRESSES)
                .map(|a| fence.address(a))
                .collect()
        };
        to_value(MessageDto {
            untrusted_content: true,
            marker: format!("mail-{}", fence.0),
            id: summary.id,
            account_id: summary.account_id,
            received_at: timestamp(summary.received_at),
            from: fence.wrap(&display_address(
                &summary.sender_name,
                &summary.sender_email,
            )),
            to: list(&detail.to),
            cc: list(&detail.cc),
            subject: fence.wrap(&summary.subject),
            body_status: if body_text.is_some() {
                "ok"
            } else {
                "unavailable"
            },
            body_text,
            body_truncated: truncated,
            attachments: detail
                .attachments
                .into_iter()
                .take(MAX_LISTED_ADDRESSES)
                .map(|a| AttachmentDto {
                    filename: fence.wrap(&a.filename),
                    content_type: fence.wrap(&a.content_type),
                    size_bytes: a.size_bytes,
                })
                .collect(),
        })
    }

    fn list_rules(&self) -> Result<Value, IpcError> {
        let rules: Vec<RuleDto> = self
            .store
            .list_rules()
            .map_err(|_| IpcError::internal())?
            .into_iter()
            .map(|rule| RuleDto {
                name: rule.name,
                enabled: rule.enabled,
                definition: serde_json::from_str(&rule.definition_json).unwrap_or(Value::Null),
            })
            .collect();
        Ok(serde_json::json!({ "rules": to_value(rules)? }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_only_mail_becomes_readable_text() {
        let html = "<div>Hello <b>you</b></div><p>a &amp;lt; b</p><br/>bye&nbsp;now";
        assert_eq!(text_from_html(html), "Hello you\na &lt; b\nbye now");
    }
}
