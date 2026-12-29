use crate::imap::parse_imap_remote_id;
use crate::reply_headers::bracketed;
use outlook_core::pagination::{accept_link, page_size, retry_delay};
use std::time::Duration;

use async_trait::async_trait;
use chrono::DateTime;
use outlook_auth::OUTLOOK_USER_AGENT;
use outlook_core::secret::sanitize_error_message;
use outlook_core::{EmailAddress, SecretString};
use serde::Deserialize;

use crate::backend::{
    MailBackend, MailError, MessageCursor, MessagePage, RemoteFolder, RemoteMessageMeta,
};

pub const DEFAULT_GRAPH_BASE: &str = "https://graph.microsoft.com/v1.0";
const MESSAGE_FIELDS: &str = "id,parentFolderId,internetMessageId,subject,from,receivedDateTime,isRead,bodyPreview,hasAttachments,toRecipients,ccRecipients";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone)]
pub struct GraphBackend {
    client: reqwest::Client,
    base_url: String,
}

impl GraphBackend {
    pub fn new(base_url: impl Into<String>) -> Result<Self, MailError> {
        let client = reqwest::Client::builder()
            .user_agent(OUTLOOK_USER_AGENT)
            .timeout(REQUEST_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| MailError::Network(e.to_string()))?;
        Ok(Self {
            client,
            base_url: base_url.into().trim_end_matches('/').to_owned(),
        })
    }

    pub fn production() -> Result<Self, MailError> {
        Self::new(DEFAULT_GRAPH_BASE)
    }

    fn check_link(&self, link: &str, current: Option<&str>) -> Result<(), MailError> {
        let clean = url::Url::parse(link).is_ok_and(|url| {
            url.username().is_empty() && url.password().is_none() && url.fragment().is_none()
        });
        // Rattle checks the boolean policy. URL parsing, origin comparison
        // and the history of earlier (non-adjacent) links are Rust's job.
        if !accept_link(
            same_origin(&url::Url::parse(&self.base_url).ok(), link),
            clean,
            current == Some(link),
        ) {
            return Err(MailError::Network(
                "Invalid or repeated Graph continuation".into(),
            ));
        }
        Ok(())
    }

    async fn get_with_retry(
        &self,
        url: &str,
        access_token: &SecretString,
        accept: &str,
        extra_headers: &[(&str, &str)],
        max_attempts: usize,
    ) -> Result<reqwest::Response, MailError> {
        let attempts = max_attempts.clamp(1, 3);
        for attempt in 1..=attempts {
            let mut req = self
                .client
                .get(url)
                .header("Authorization", format!("Bearer {}", access_token.expose()))
                .header("Accept", accept);
            for &(k, v) in extra_headers {
                req = req.header(k, v);
            }
            let resp = req.send().await.map_err(|e| {
                MailError::Network(sanitize_error_message(&e.without_url().to_string(), 200))
            })?;
            let status = resp.status().as_u16();
            if status == 401 {
                let err = parse_graph_error(resp).await;
                return Err(MailError::Unauthorized(err.to_string()));
            }
            let retry_ms = parse_retry_after_ms(resp.headers().get("retry-after"));
            if let Some(wait) = retry_delay(
                status,
                attempt,
                attempts,
                retry_ms.is_some(),
                retry_ms.unwrap_or(0) as u64,
            ) {
                tokio::time::sleep(Duration::from_millis(wait)).await;
                continue;
            }
            if status == 429 {
                let err = parse_graph_error(resp).await;
                return Err(MailError::RateLimited {
                    retry_after_ms: retry_ms,
                    message: err.to_string(),
                });
            }
            if !(200..300).contains(&status) {
                return Err(parse_graph_error(resp).await);
            }
            return Ok(resp);
        }
        Err(MailError::Network("retry budget exhausted".into()))
    }
}

#[async_trait]
impl MailBackend for GraphBackend {
    async fn list_folders(
        &self,
        access_token: &SecretString,
        _email: &str,
    ) -> Result<Vec<RemoteFolder>, MailError> {
        const MAX_FOLDER_PAGES: usize = 20;
        const MAX_TOTAL_FOLDERS: usize = 500;
        const MAX_DEPTH: usize = 6;
        let base_origin = url::Url::parse(&self.base_url).ok();
        let mut raw_folders: Vec<(GraphFolder, String)> = Vec::new();
        let mut seen_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut queue: std::collections::VecDeque<(String, String, usize)> =
            std::collections::VecDeque::new();
        queue.push_back((
            format!(
                "{}/me/mailFolders?$select=id,displayName,unreadItemCount,totalItemCount,childFolderCount&$top=50",
                self.base_url
            ),
            String::new(),
            0,
        ));

        while let Some((initial_url, prefix, depth)) = queue.pop_front() {
            if raw_folders.len() >= MAX_TOTAL_FOLDERS {
                break;
            }
            let mut next_url = Some(initial_url);
            let mut pages = 0usize;
            while let Some(url) = next_url.take() {
                if pages >= MAX_FOLDER_PAGES || raw_folders.len() >= MAX_TOTAL_FOLDERS {
                    break;
                }
                pages += 1;
                let resp = self
                    .get_with_retry(&url, access_token, "application/json", &[], 3)
                    .await?;
                let payload: GraphListResponse<GraphFolder> = resp
                    .json()
                    .await
                    .map_err(|e| MailError::Network(e.to_string()))?;
                for folder in payload.value {
                    if !seen_ids.insert(folder.id.clone()) {
                        continue;
                    }
                    let full_name = if prefix.is_empty() {
                        folder.display_name.clone()
                    } else {
                        format!("{prefix}/{}", folder.display_name)
                    };
                    if folder.child_folder_count.unwrap_or(0) > 0 && depth + 1 < MAX_DEPTH {
                        let id_seg = url::form_urlencoded::byte_serialize(folder.id.as_bytes())
                            .collect::<String>();
                        queue.push_back((
                            format!(
                                "{}/me/mailFolders/{id_seg}/childFolders?$select=id,displayName,unreadItemCount,totalItemCount,childFolderCount&$top=50",
                                self.base_url
                            ),
                            full_name.clone(),
                            depth + 1,
                        ));
                    }
                    raw_folders.push((folder, full_name));
                    if raw_folders.len() >= MAX_TOTAL_FOLDERS {
                        break;
                    }
                }
                if let Some(candidate) = payload.next_link
                    && same_origin(&base_origin, &candidate)
                {
                    next_url = Some(candidate);
                }
            }
        }

        // Resolve Graph's locale-independent well-known Inbox folder ID so localized
        // display names (e.g. "Hộp thư đến", "Posteingang") are accurately identified.
        let well_known_inbox_url = format!(
            "{}/me/mailFolders/inbox?$select=id,displayName,unreadItemCount,totalItemCount,childFolderCount",
            self.base_url
        );
        let well_known_inbox: Option<GraphFolder> = match self
            .get_with_retry(
                &well_known_inbox_url,
                access_token,
                "application/json",
                &[],
                2,
            )
            .await
        {
            Ok(r) => r.json().await.ok(),
            Err(_) => None,
        };
        let well_known_inbox_id = well_known_inbox.as_ref().map(|f| f.id.clone());

        let mut folders: Vec<RemoteFolder> = raw_folders
            .into_iter()
            .map(|(f, full_name)| {
                let role = if well_known_inbox_id.as_deref() == Some(f.id.as_str()) {
                    Some("inbox".into())
                } else {
                    infer_folder_role(&full_name)
                };
                RemoteFolder {
                    remote_id: f.id,
                    display_name: full_name,
                    well_known_role: role,
                    unread_count: f.unread_item_count.unwrap_or(0),
                    total_count: f.total_item_count.unwrap_or(0),
                    imap_uidvalidity: None,
                    imap_last_uid: None,
                }
            })
            .collect();

        if !folders
            .iter()
            .any(|f| f.well_known_role.as_deref() == Some("inbox"))
        {
            if let Some(inbox) = well_known_inbox {
                folders.insert(
                    0,
                    RemoteFolder {
                        remote_id: inbox.id,
                        display_name: inbox.display_name,
                        well_known_role: Some("inbox".into()),
                        unread_count: inbox.unread_item_count.unwrap_or(0),
                        total_count: inbox.total_item_count.unwrap_or(0),
                        imap_uidvalidity: None,
                        imap_last_uid: None,
                    },
                );
            } else {
                folders.insert(
                    0,
                    RemoteFolder {
                        remote_id: "inbox".into(),
                        display_name: "Inbox".into(),
                        well_known_role: Some("inbox".into()),
                        unread_count: 0,
                        total_count: 0,
                        imap_uidvalidity: None,
                        imap_last_uid: None,
                    },
                );
            }
        }
        Ok(folders)
    }

    /// Display names are localized and a user folder may be called "Junk Email", so only
    /// Graph's well-known `junkemail` folder says which one it is.
    async fn find_junk_folder(
        &self,
        access_token: &SecretString,
        _email: &str,
        folders: &[RemoteFolder],
    ) -> Result<Option<RemoteFolder>, MailError> {
        let url = format!(
            "{}/me/mailFolders/junkemail?$select=id,displayName,unreadItemCount,totalItemCount",
            self.base_url
        );
        let resp = match self
            .get_with_retry(&url, access_token, "application/json", &[], 2)
            .await
        {
            Ok(resp) => resp,
            Err(MailError::Http { status: 404, .. }) => return Ok(None),
            Err(err) => return Err(err),
        };
        let found: GraphFolder = resp
            .json()
            .await
            .map_err(|e| MailError::Network(e.to_string()))?;
        // Keep the nested-path name and counts from the folder list when it has this folder.
        let listed = folders.iter().find(|f| f.remote_id == found.id).cloned();
        let folder = listed.unwrap_or(RemoteFolder {
            remote_id: found.id,
            display_name: found.display_name,
            well_known_role: None,
            unread_count: found.unread_item_count.unwrap_or(0),
            total_count: found.total_item_count.unwrap_or(0),
            imap_uidvalidity: None,
            imap_last_uid: None,
        });
        Ok(Some(RemoteFolder {
            well_known_role: Some("junk".into()),
            ..folder
        }))
    }

    async fn fetch_messages(
        &self,
        access_token: &SecretString,
        _email: &str,
        folder: &RemoteFolder,
        top: usize,
    ) -> Result<Vec<RemoteMessageMeta>, MailError> {
        Ok(self
            .fetch_message_page(access_token, _email, folder, top, None)
            .await?
            .messages)
    }

    async fn fetch_message_page(
        &self,
        access_token: &SecretString,
        _email: &str,
        folder: &RemoteFolder,
        top: usize,
        cursor: Option<&MessageCursor>,
    ) -> Result<MessagePage, MailError> {
        let url = match cursor {
            Some(MessageCursor::Graph(link)) => {
                self.check_link(link, None)?;
                link.clone()
            }
            Some(_) => return Err(MailError::Network("Expected a Graph continuation".into())),
            None => {
                let capped = page_size(top);
                let folder_seg = url::form_urlencoded::byte_serialize(folder.remote_id.as_bytes())
                    .collect::<String>();
                let mut url = url::Url::parse(&format!(
                    "{}/me/mailFolders/{folder_seg}/messages",
                    self.base_url
                ))
                .map_err(|e| MailError::Network(e.to_string()))?;
                url.query_pairs_mut()
                    .append_pair("$select", MESSAGE_FIELDS)
                    .append_pair("$orderby", "receivedDateTime desc")
                    .append_pair("$top", &capped.to_string());

                url.to_string()
            }
        };
        let resp = self
            .get_with_retry(&url, access_token, "application/json", &[], 3)
            .await?;
        let payload: GraphListResponse<GraphMessage> = resp
            .json()
            .await
            .map_err(|e| MailError::Network(e.without_url().to_string()))?;
        if let Some(link) = &payload.next_link {
            self.check_link(link, Some(&url))?;
        }
        let mut seen = std::collections::HashSet::new();
        let mut messages = Vec::new();
        for item in payload.value {
            let meta = graph_to_remote_meta(item)
                .ok_or_else(|| MailError::Network("Invalid Graph message ID".into()))?;
            if seen.insert(meta.remote_id.clone()) {
                messages.push(meta);
            }
        }
        Ok(MessagePage {
            messages,
            next: payload.next_link.map(MessageCursor::Graph),
        })
    }

    async fn fetch_raw_mime(
        &self,
        access_token: &SecretString,
        _email: &str,
        _folder_remote_id: &str,
        message_remote_id: &str,
        max_bytes: usize,
    ) -> Result<Vec<u8>, MailError> {
        let id_seg =
            url::form_urlencoded::byte_serialize(message_remote_id.as_bytes()).collect::<String>();
        let url = format!("{}/me/messages/{id_seg}/$value", self.base_url);
        let mut resp = self
            .get_with_retry(&url, access_token, "message/rfc822, */*;q=0.8", &[], 2)
            .await?;
        if let Some(len) = resp.content_length()
            && len as usize > max_bytes
        {
            return Err(MailError::TooLarge(max_bytes));
        }
        let mut out = Vec::new();
        while let Some(bytes) = resp
            .chunk()
            .await
            .map_err(|e| MailError::Network(e.to_string()))?
        {
            if out.len().saturating_add(bytes.len()) > max_bytes {
                return Err(MailError::TooLarge(max_bytes));
            }
            out.extend_from_slice(&bytes);
        }
        Ok(out)
    }

    /// Mail synced over IMAP keeps its IMAP id after the account signs in with
    /// Graph; Graph only finds it by Message-ID.
    async fn resolve_remote_id(
        &self,
        access_token: &SecretString,
        stored_id: &str,
        internet_message_id: &str,
    ) -> Result<Option<String>, MailError> {
        if parse_imap_remote_id(stored_id).is_none() {
            return Ok(None);
        }
        let Some(internet_id) = bracketed(internet_message_id) else {
            return Ok(None);
        };
        let mut url = url::Url::parse(&format!("{}/me/messages", self.base_url))
            .map_err(|e| MailError::Network(e.to_string()))?;
        let filter = format!("internetMessageId eq '{}'", internet_id.replace('\'', "''"));
        url.query_pairs_mut()
            .append_pair("$filter", &filter)
            .append_pair("$select", "id");
        let resp = self
            .get_with_retry(url.as_str(), access_token, "application/json", &[], 2)
            .await?;
        let value: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| MailError::Network(e.to_string()))?;
        Ok(value["value"][0]["id"].as_str().map(str::to_owned))
    }

    async fn search_server(
        &self,
        access_token: &SecretString,
        _email: &str,
        query: &str,
        top: usize,
    ) -> Result<Vec<RemoteMessageMeta>, MailError> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        let escaped = trimmed.replace('"', " ");
        let capped = top.clamp(1, 50);
        let mut url = url::Url::parse(&format!("{}/me/messages", self.base_url))
            .map_err(|e| MailError::Network(e.to_string()))?;
        url.query_pairs_mut()
            .append_pair("$select", MESSAGE_FIELDS)
            .append_pair("$search", &format!("\"{escaped}\""))
            .append_pair("$top", &capped.to_string());

        let resp = self
            .get_with_retry(
                url.as_str(),
                access_token,
                "application/json",
                &[("ConsistencyLevel", "eventual")],
                2,
            )
            .await?;
        let payload: GraphListResponse<GraphMessage> = resp
            .json()
            .await
            .map_err(|e| MailError::Network(e.to_string()))?;
        Ok(payload
            .value
            .into_iter()
            .filter_map(graph_to_remote_meta)
            .collect())
    }

    async fn whoami_emails(&self, access_token: &SecretString) -> Result<Vec<String>, MailError> {
        let url = format!("{}/me?$select=mail,userPrincipalName", self.base_url);
        let resp = self
            .get_with_retry(&url, access_token, "application/json", &[], 2)
            .await?;
        let me: GraphMe = resp
            .json()
            .await
            .map_err(|e| MailError::Network(e.to_string()))?;
        let mut addrs = Vec::new();
        for candidate in [me.mail, me.user_principal_name].into_iter().flatten() {
            let trimmed = candidate.trim().to_ascii_lowercase();
            if trimmed.contains('@') && !addrs.contains(&trimmed) {
                addrs.push(trimmed);
            }
        }
        Ok(addrs)
    }
}

fn infer_folder_role(name: &str) -> Option<String> {
    match name.trim().to_ascii_lowercase().as_str() {
        "inbox" => Some("inbox".into()),
        "sent items" | "sent" => Some("sent".into()),
        "drafts" => Some("drafts".into()),
        "archive" => Some("archive".into()),
        "deleted items" | "trash" => Some("deleted".into()),
        _ => None,
    }
}

fn clean_text(raw: Option<String>, max: usize) -> String {
    raw.unwrap_or_default()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(max)
        .collect()
}

fn map_recipients(list: Option<Vec<GraphRecipient>>) -> Vec<EmailAddress> {
    list.unwrap_or_default()
        .into_iter()
        .filter_map(|r| {
            let ea = r.email_address?;
            let address = clean_text(ea.address, 320).to_ascii_lowercase();
            if address.is_empty() {
                return None;
            }
            Some(EmailAddress {
                name: clean_text(ea.name, 240),
                address,
            })
        })
        .collect()
}

fn graph_to_remote_meta(g: GraphMessage) -> Option<RemoteMessageMeta> {
    if g.id.trim().is_empty() || g.id.len() > 2048 {
        return None;
    }
    let received_at = g
        .received_date_time
        .as_deref()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.timestamp_millis())
        .unwrap_or(0);
    let sender = g.from.and_then(|f| f.email_address);
    let sender_name = clean_text(sender.as_ref().and_then(|s| s.name.clone()), 240);
    let sender_email = clean_text(sender.and_then(|s| s.address), 320).to_ascii_lowercase();
    Some(RemoteMessageMeta {
        remote_id: g.id,
        parent_folder_remote_id: g
            .parent_folder_id
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.chars().take(1024).collect()),
        internet_message_id: clean_text(g.internet_message_id, 1000),
        received_at,
        subject: clean_text(g.subject, 1000),
        sender_name,
        sender_email,
        to_recipients: map_recipients(g.to_recipients),
        cc_recipients: map_recipients(g.cc_recipients),
        snippet: clean_text(g.body_preview, 500),
        is_read: g.is_read.unwrap_or(false),
        has_attachments: g.has_attachments.unwrap_or(false),
        size_bytes: 0,
    })
}

async fn parse_graph_error(resp: reqwest::Response) -> MailError {
    let status = resp.status().as_u16();
    let fallback = resp
        .status()
        .canonical_reason()
        .unwrap_or("request failed")
        .to_owned();
    let body = resp.text().await.unwrap_or_default();
    if let Ok(parsed) = serde_json::from_str::<GraphErrorEnvelope>(&body)
        && let Some(err) = parsed.error
    {
        return MailError::Http {
            status,
            code: err.code.unwrap_or_else(|| format!("http_{status}")),
            message: sanitize_error_message(err.message.as_deref().unwrap_or(&fallback), 240),
        };
    }
    MailError::Http {
        status,
        code: format!("http_{status}"),
        message: sanitize_error_message(
            if body.trim().is_empty() {
                &fallback
            } else {
                &body
            },
            240,
        ),
    }
}

fn parse_retry_after_ms(header: Option<&reqwest::header::HeaderValue>) -> Option<i64> {
    let raw = header?.to_str().ok()?.trim();
    if let Ok(secs) = raw.parse::<i64>()
        && secs >= 0
    {
        return Some(secs.saturating_mul(1000));
    }
    None
}

fn same_origin(base: &Option<url::Url>, candidate: &str) -> bool {
    let (Some(b), Ok(c)) = (base, url::Url::parse(candidate)) else {
        return false;
    };
    b.scheme() == c.scheme()
        && b.host_str() == c.host_str()
        && b.port_or_known_default() == c.port_or_known_default()
}

#[derive(Deserialize)]
struct GraphListResponse<T> {
    value: Vec<T>,
    #[serde(rename = "@odata.nextLink")]
    next_link: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphFolder {
    id: String,
    display_name: String,
    unread_item_count: Option<u32>,
    total_item_count: Option<u32>,
    child_folder_count: Option<u32>,
}

#[derive(Deserialize)]
struct GraphEmailAddr {
    name: Option<String>,
    address: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphRecipient {
    email_address: Option<GraphEmailAddr>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphMessage {
    id: String,
    parent_folder_id: Option<String>,
    internet_message_id: Option<String>,
    subject: Option<String>,
    received_date_time: Option<String>,
    is_read: Option<bool>,
    body_preview: Option<String>,
    has_attachments: Option<bool>,
    from: Option<GraphRecipient>,
    to_recipients: Option<Vec<GraphRecipient>>,
    cc_recipients: Option<Vec<GraphRecipient>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphMe {
    mail: Option<String>,
    user_principal_name: Option<String>,
}

#[derive(Deserialize)]
struct GraphErrorEnvelope {
    error: Option<GraphErrorBody>,
}

#[derive(Deserialize)]
struct GraphErrorBody {
    code: Option<String>,
    message: Option<String>,
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    #[tokio::test]
    async fn graph_lists_folders_fetches_inbox_and_enforces_mime_limit() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/me/mailFolders"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "value": [
                    { "id": "inbox-id", "displayName": "Inbox", "unreadItemCount": 2, "totalItemCount": 10 }
                ]
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/me/mailFolders/inbox-id/messages"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "value": [{
                    "id": "m1",
                    "internetMessageId": "<m1@outlook.com>",
                    "subject": "Verification code",
                    "receivedDateTime": "2026-12-21T05:00:00Z",
                    "isRead": false,
                    "bodyPreview": "Your code is 854610",
                    "hasAttachments": false,
                    "from": { "emailAddress": { "name": "Microsoft", "address": "sec@microsoft.com" } }
                }]
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/me/messages/m1/$value"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![b'A'; 1024]))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/me/messages"))
            .and(header("ConsistencyLevel", "eventual"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "value": [{
                    "id": "m2",
                    "subject": "GitHub code",
                    "receivedDateTime": "2026-12-20T05:00:00Z",
                    "isRead": true,
                    "bodyPreview": "Code 492018"
                }]
            })))
            .mount(&server)
            .await;

        let backend = GraphBackend::new(server.uri()).unwrap();
        let tok = SecretString::new("access_tok");
        let folders = backend.list_folders(&tok, "a@outlook.com").await.unwrap();
        assert_eq!(folders.len(), 1);
        assert_eq!(folders[0].well_known_role.as_deref(), Some("inbox"));

        let msgs = backend
            .fetch_messages(&tok, "a@outlook.com", &folders[0], 25)
            .await
            .unwrap();
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].subject, "Verification code");

        let raw = backend
            .fetch_raw_mime(&tok, "a@outlook.com", "inbox-id", "m1", 2048)
            .await
            .unwrap();
        assert_eq!(raw.len(), 1024);

        let too_big = backend
            .fetch_raw_mime(&tok, "a@outlook.com", "inbox-id", "m1", 512)
            .await
            .unwrap_err();
        assert!(matches!(too_big, MailError::TooLarge(512)));

        let hits = backend
            .search_server(&tok, "a@outlook.com", "github", 10)
            .await
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].remote_id, "m2");
    }

    #[tokio::test]
    async fn graph_resolves_localized_inbox_via_well_known_alias() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/me/mailFolders"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "value": [
                    { "id": "archive-id", "displayName": "Archive", "unreadItemCount": 0, "totalItemCount": 5 },
                    { "id": "vi-inbox-id", "displayName": "Hộp thư đến", "unreadItemCount": 3, "totalItemCount": 12 }
                ]
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/me/mailFolders/inbox"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "vi-inbox-id",
                "displayName": "Hộp thư đến",
                "unreadItemCount": 3,
                "totalItemCount": 12
            })))
            .mount(&server)
            .await;

        let backend = GraphBackend::new(server.uri()).unwrap();
        let tok = SecretString::new("access_tok");
        let folders = backend.list_folders(&tok, "a@outlook.com").await.unwrap();
        let inbox = folders
            .iter()
            .find(|f| f.well_known_role.as_deref() == Some("inbox"))
            .expect("localized inbox must be tagged");
        assert_eq!(inbox.remote_id, "vi-inbox-id");
    }

    #[tokio::test]
    async fn graph_list_folders_follows_odata_next_link_pagination() {
        let server = MockServer::start().await;
        let next_url = format!("{}/me/mailFolders-page-2", server.uri());
        Mock::given(method("GET"))
            .and(path("/me/mailFolders"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "value": [
                    { "id": "f-inbox", "displayName": "Inbox", "unreadItemCount": 1, "totalItemCount": 10 }
                ],
                "@odata.nextLink": next_url
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/me/mailFolders-page-2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "value": [
                    { "id": "f-custom", "displayName": "Receipts", "unreadItemCount": 3, "totalItemCount": 25 }
                ]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/me/mailFolders/inbox"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "f-inbox", "displayName": "Inbox", "unreadItemCount": 1, "totalItemCount": 10
            })))
            .mount(&server)
            .await;

        let backend = GraphBackend::new(server.uri()).unwrap();
        let tok = SecretString::new("acc_paginated");
        let folders = backend
            .list_folders(&tok, "alice@outlook.com")
            .await
            .unwrap();
        assert_eq!(folders.len(), 2);
        assert!(
            folders
                .iter()
                .any(|f| f.remote_id == "f-custom" && f.display_name == "Receipts")
        );
    }

    #[tokio::test]
    async fn graph_list_folders_traverses_nested_child_folders() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/me/mailFolders"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "value": [
                    { "id": "f-inbox", "displayName": "Inbox", "unreadItemCount": 1, "totalItemCount": 10, "childFolderCount": 1 }
                ]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/me/mailFolders/f-inbox/childFolders"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "value": [
                    { "id": "f-sub", "displayName": "Receipts", "unreadItemCount": 2, "totalItemCount": 7, "childFolderCount": 0 }
                ]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/me/mailFolders/inbox"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "f-inbox", "displayName": "Inbox", "unreadItemCount": 1, "totalItemCount": 10, "childFolderCount": 1
            })))
            .mount(&server)
            .await;

        let backend = GraphBackend::new(server.uri()).unwrap();
        let tok = SecretString::new("acc_nested");
        let folders = backend
            .list_folders(&tok, "alice@outlook.com")
            .await
            .unwrap();
        assert_eq!(folders.len(), 2);
        assert!(
            folders
                .iter()
                .any(|f| f.remote_id == "f-sub" && f.display_name == "Inbox/Receipts")
        );
    }

    #[tokio::test]
    async fn a_message_synced_over_imap_is_looked_up_by_message_id() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/me/messages"))
            .and(wiremock::matchers::query_param(
                "$filter",
                "internetMessageId eq '<m1@example.com>'",
            ))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({ "value": [{ "id": "graph-1" }] })),
            )
            .expect(1)
            .mount(&server)
            .await;
        let backend = GraphBackend::new(server.uri()).unwrap();
        let tok = SecretString::new("access_tok");

        let found = backend
            .resolve_remote_id(&tok, "INBOX:7:42", "m1@example.com")
            .await
            .unwrap();
        assert_eq!(found.as_deref(), Some("graph-1"));
        let kept = backend
            .resolve_remote_id(&tok, "AAMkAGI2", "<m1@example.com>")
            .await
            .unwrap();
        assert_eq!(kept, None);
    }

    fn named(remote_id: &str, display_name: &str) -> RemoteFolder {
        RemoteFolder {
            remote_id: remote_id.into(),
            display_name: display_name.into(),
            well_known_role: None,
            unread_count: 0,
            total_count: 0,
            imap_uidvalidity: None,
            imap_last_uid: None,
        }
    }

    async fn junk_of(server: &MockServer, folders: &[RemoteFolder]) -> Option<String> {
        GraphBackend::new(server.uri())
            .unwrap()
            .find_junk_folder(&SecretString::from("t"), "a@outlook.com", folders)
            .await
            .unwrap()
            .map(|f| {
                assert_eq!(f.well_known_role.as_deref(), Some("junk"));
                f.remote_id
            })
    }

    #[tokio::test]
    async fn junk_folder_comes_from_the_well_known_lookup_not_the_name() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/me/mailFolders/junkemail"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "AAMk-junk", "displayName": "Courrier indesirable"
            })))
            .mount(&server)
            .await;
        // User folders with Junk-like names are not the Junk folder.
        let folders = [named("s", "Spam"), named("u", "Junk Email")];
        assert_eq!(junk_of(&server, &folders).await, Some("AAMk-junk".into()));
        // Listing never assigns the role by name.
        assert_eq!(infer_folder_role("Junk Email"), None);
    }

    #[tokio::test]
    async fn a_missing_junk_folder_is_none_and_throttling_is_an_error() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/me/mailFolders/junkemail"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        assert_eq!(junk_of(&server, &[]).await, None);

        server.reset().await;
        Mock::given(method("GET"))
            .and(path("/me/mailFolders/junkemail"))
            .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "1"))
            .mount(&server)
            .await;
        let err = GraphBackend::new(server.uri())
            .unwrap()
            .find_junk_folder(&SecretString::from("t"), "a@outlook.com", &[])
            .await
            .unwrap_err();
        assert!(matches!(err, MailError::RateLimited { .. }));
    }
}
