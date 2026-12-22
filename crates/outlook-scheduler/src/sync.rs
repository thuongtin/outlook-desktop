use std::sync::Arc;

use outlook_auth::{AuthError, TokenManager, ValidAccessToken};
use outlook_core::{
    AccountEvent, AccountStateSnapshot, AccountStatus, CheckSummary, MessageDetail, MessageSummary,
    NewMessageNotice, ProtocolKind, apply_transition, detect_otp, redact_secrets_in_text,
};
use outlook_mail::{
    GraphBackend, ImapBackend, MAX_RAW_MIME_BYTES, MailBackend, MailError, RemoteFolder,
    RemoteMessageMeta, parse_raw_mime,
};
use outlook_store::{NewStoredMessage, Store, UpdateMessageBodyInput, UpsertFolderInput};
use rand::Rng;

pub(crate) type StoredNotice = (Option<String>, NewMessageNotice);

#[derive(Clone)]
pub struct SyncBackends {
    pub graph: Arc<dyn MailBackend>,
    pub imap: Arc<dyn MailBackend>,
}

impl SyncBackends {
    pub fn production() -> Result<Self, MailError> {
        Ok(Self {
            graph: Arc::new(GraphBackend::production()?),
            imap: Arc::new(ImapBackend::production()?),
        })
    }

    pub fn for_protocol(&self, protocol: ProtocolKind) -> &Arc<dyn MailBackend> {
        match protocol {
            ProtocolKind::Imap => &self.imap,
            ProtocolKind::Graph | ProtocolKind::Auto => &self.graph,
        }
    }
}

pub struct AccountSyncEngine {
    store: Store,
    tokens: TokenManager,
    backends: SyncBackends,
}

impl AccountSyncEngine {
    pub fn new(store: Store, tokens: TokenManager, backends: SyncBackends) -> Self {
        Self {
            store,
            tokens,
            backends,
        }
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn tokens(&self) -> &TokenManager {
        &self.tokens
    }

    pub fn backends(&self) -> &SyncBackends {
        &self.backends
    }

    async fn call_with_token_retry<T, F, Fut>(
        &self,
        account_id: i64,
        now_ms: i64,
        f: F,
    ) -> Result<(T, ValidAccessToken), SyncCallError>
    where
        F: Fn(ValidAccessToken) -> Fut,
        Fut: std::future::Future<Output = Result<T, MailError>>,
    {
        let tok = self
            .tokens
            .get_valid_access_token(account_id, now_ms, false)
            .await
            .map_err(SyncCallError::Auth)?;
        match f(tok.clone()).await {
            Ok(val) => Ok((val, tok)),
            Err(MailError::Unauthorized(_)) => {
                // Force one refresh on 401/IMAP auth failure and retry once.
                let fresh = self
                    .tokens
                    .get_valid_access_token(account_id, now_ms, true)
                    .await
                    .map_err(SyncCallError::Auth)?;
                let val = f(fresh.clone()).await.map_err(SyncCallError::Mail)?;
                Ok((val, fresh))
            }
            Err(err) => Err(SyncCallError::Mail(err)),
        }
    }

    /// Checks one account: syncs folders + newest Inbox messages, runs OTP detection,
    /// and updates login/health state in SQLite.
    pub async fn sync_account(&self, account_id: i64, top: usize, now_ms: i64) -> CheckSummary {
        let Some(account) = self.store.get_account(account_id).ok().flatten() else {
            return CheckSummary {
                account_id,
                email: String::new(),
                ok: false,
                fetched: 0,
                new_messages: 0,
                new_otp_codes: vec![],
                new_message_notices: vec![],
                status: AccountStatus::Error,
                error_code: Some("account_not_found".into()),
                error_message: Some("Account not found".into()),
            };
        };

        let email = account.email.clone();
        let backends = self.backends.clone();
        let email_for_call = email.clone();

        let res = self
            .call_with_token_retry(account_id, now_ms, move |tok| {
                let b = backends.for_protocol(tok.protocol).clone();
                let proto = tok.protocol;
                let em = email_for_call.clone();
                async move {
                    let folders = b.list_folders(&tok.access_token, &em).await?;
                    let inbox = select_inbox_folder(&folders, proto);
                    let messages = b
                        .fetch_messages(&tok.access_token, &em, &inbox, top)
                        .await?;
                    Ok((folders, inbox, messages))
                }
            })
            .await;

        match res {
            Ok(((folders, inbox, messages), tok)) => {
                let mut inbox_folder_id = None;
                for f in &folders {
                    let fid = match self.store.upsert_folder(
                        &UpsertFolderInput {
                            account_id,
                            remote_id: f.remote_id.clone(),
                            display_name: f.display_name.clone(),
                            well_known_role: f.well_known_role.clone(),
                            unread_count: f.unread_count,
                            total_count: f.total_count,
                            imap_uidvalidity: f.imap_uidvalidity,
                            imap_last_uid: f.imap_last_uid,
                        },
                        now_ms,
                    ) {
                        Ok(id) => id,
                        Err(e) => {
                            return CheckSummary {
                                account_id,
                                email,
                                ok: false,
                                fetched: messages.len(),
                                new_messages: 0,
                                new_otp_codes: vec![],
                                new_message_notices: vec![],
                                status: AccountStatus::Error,
                                error_code: Some("store_error".into()),
                                error_message: Some(e.to_string()),
                            };
                        }
                    };
                    if f.remote_id == inbox.remote_id {
                        inbox_folder_id = Some(fid);
                    }
                }
                let folder_id = match inbox_folder_id {
                    Some(fid) => fid,
                    None => match self.store.upsert_folder(
                        &UpsertFolderInput {
                            account_id,
                            remote_id: inbox.remote_id.clone(),
                            display_name: inbox.display_name.clone(),
                            well_known_role: Some("inbox".into()),
                            unread_count: inbox.unread_count,
                            total_count: inbox.total_count,
                            imap_uidvalidity: inbox.imap_uidvalidity,
                            imap_last_uid: inbox.imap_last_uid,
                        },
                        now_ms,
                    ) {
                        Ok(fid) => fid,
                        Err(e) => {
                            return CheckSummary {
                                account_id,
                                email,
                                ok: false,
                                fetched: messages.len(),
                                new_messages: 0,
                                new_otp_codes: vec![],
                                new_message_notices: vec![],
                                status: AccountStatus::Error,
                                error_code: Some("store_error".into()),
                                error_message: Some(e.to_string()),
                            };
                        }
                    },
                };

                let mut new_messages = 0usize;
                let mut new_otps = Vec::new();
                let mut notices = Vec::new();
                for m in &messages {
                    match self.store_remote_meta(account_id, folder_id, m, now_ms, false) {
                        Ok(Some((code, notice))) => {
                            new_messages += 1;
                            if let Some(code) = code
                                && !new_otps.contains(&code)
                            {
                                new_otps.push(code);
                            }
                            if !self
                                .store
                                .has_earlier_message_copy(
                                    account_id,
                                    &m.remote_id,
                                    &m.internet_message_id,
                                )
                                .unwrap_or(true)
                            {
                                notices.push(notice);
                            }
                        }
                        Ok(None) => {}
                        Err(err_msg) => {
                            return CheckSummary {
                                account_id,
                                email,
                                ok: false,
                                fetched: messages.len(),
                                new_messages,
                                new_otp_codes: new_otps,
                                new_message_notices: notices,
                                status: AccountStatus::Error,
                                error_code: Some("store_error".into()),
                                error_message: Some(err_msg),
                            };
                        }
                    }
                }
                if let Err(e) = self.store.mark_account_checked(account_id, now_ms, true) {
                    return CheckSummary {
                        account_id,
                        email,
                        ok: false,
                        fetched: messages.len(),
                        new_messages,
                        new_otp_codes: new_otps,
                        new_message_notices: notices,
                        status: AccountStatus::Error,
                        error_code: Some("store_error".into()),
                        error_message: Some(e.to_string()),
                    };
                }
                // Junk only feeds its folder list and the rules, so it cannot fail the check.
                let status = match self.sync_junk(&account, &tok, &folders, top, now_ms).await {
                    Ok(()) => AccountStatus::Ok,
                    Err(failure) => self.record_junk_error(account_id, failure, now_ms),
                };
                CheckSummary {
                    account_id,
                    email,
                    ok: true,
                    fetched: messages.len(),
                    new_messages,
                    new_otp_codes: new_otps,
                    new_message_notices: notices,
                    status,
                    error_code: None,
                    error_message: None,
                }
            }
            Err(err) => {
                let (status, code, msg) = self.record_sync_error(&account, err, now_ms);
                CheckSummary {
                    account_id,
                    email,
                    ok: false,
                    fetched: 0,
                    new_messages: 0,
                    new_otp_codes: vec![],
                    new_message_notices: vec![],
                    status,
                    error_code: Some(code),
                    error_message: Some(msg),
                }
            }
        }
    }

    /// Synchronizes a specific remote folder (for example Junk or Archive) into SQLite.
    pub async fn sync_folder(
        &self,
        account_id: i64,
        folder_id: i64,
        top: usize,
        now_ms: i64,
    ) -> Result<usize, String> {
        let account = self
            .store
            .get_account(account_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Account not found".to_owned())?;
        let folder = self
            .store
            .list_folders(account_id)
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|f| f.id == folder_id)
            .ok_or_else(|| "Folder not found".to_owned())?;

        let remote_folder = RemoteFolder {
            remote_id: folder.remote_id.clone(),
            display_name: folder.display_name.clone(),
            well_known_role: folder.well_known_role.clone(),
            unread_count: folder.unread_count,
            total_count: folder.total_count,
            imap_uidvalidity: folder.imap_uidvalidity,
            imap_last_uid: folder.imap_last_uid,
        };
        let email = account.email.clone();
        let backends = self.backends.clone();
        let (messages, _tok) = self
            .call_with_token_retry(account_id, now_ms, move |tok| {
                let b = backends.for_protocol(tok.protocol).clone();
                let em = email.clone();
                let rf = remote_folder.clone();
                async move { b.fetch_messages(&tok.access_token, &em, &rf, top).await }
            })
            .await
            .map_err(|e| e.to_string())?;

        let mut new_messages = 0usize;
        for m in &messages {
            if self
                .store_remote_meta(account_id, folder_id, m, now_ms, false)?
                .is_some()
            {
                new_messages += 1;
            }
        }
        Ok(new_messages)
    }

    /// Downloads a stored message's MIME, first translating an id saved by another protocol.
    pub async fn fetch_message_mime(
        &self,
        detail: &MessageDetail,
        now_ms: i64,
    ) -> Result<Vec<u8>, String> {
        let account_id = detail.summary.account_id;
        let email = detail.summary.account_email.clone();
        let remote_id = detail.summary.remote_id.clone();
        let folder_remote = self
            .store
            .list_folders(account_id)
            .ok()
            .and_then(|fs| {
                fs.into_iter()
                    .find(|f| f.id == detail.summary.folder_id)
                    .map(|f| f.remote_id)
            })
            .unwrap_or_else(|| "INBOX".into());

        let internet_id = detail.summary.internet_message_id.clone();
        let backends = self.backends.clone();
        let (raw, _tok) = self
            .call_with_token_retry(account_id, now_ms, move |tok| {
                let b = backends.for_protocol(tok.protocol).clone();
                let em = email.clone();
                let fr = folder_remote.clone();
                let stored = remote_id.clone();
                let internet_id = internet_id.clone();
                async move {
                    let mid = b
                        .resolve_remote_id(&tok.access_token, &stored, &internet_id)
                        .await?
                        .unwrap_or(stored);
                    b.fetch_raw_mime(&tok.access_token, &em, &fr, &mid, MAX_RAW_MIME_BYTES)
                        .await
                }
            })
            .await
            .map_err(|e| e.to_string())?;
        Ok(raw)
    }

    /// Lazily fetches and caches a message's full MIME body, sanitized HTML, and attachments.
    pub async fn load_message_body(
        &self,
        message_id: i64,
        allow_remote_images: bool,
        now_ms: i64,
    ) -> Result<MessageDetail, String> {
        let detail = self
            .store
            .get_message_detail(message_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Message not found".to_owned())?;

        if detail.summary.has_cached_body && !allow_remote_images {
            return Ok(detail);
        }

        let raw = self.fetch_message_mime(&detail, now_ms).await?;

        let parsed = parse_raw_mime(&raw, allow_remote_images);
        self.store
            .update_message_body(&UpdateMessageBodyInput {
                message_id,
                to_recipients: parsed.to,
                cc_recipients: parsed.cc,
                body_text: parsed.body_text,
                body_html_sanitized: parsed.body_html_sanitized,
                raw_headers: Some(parsed.raw_headers),
                attachments: parsed.attachments,
                has_blocked_remote_images: parsed.has_blocked_remote_images,
                raw_mime_sha256: parsed.sha256_hex,
                size_bytes: raw.len(),
                otp_code: parsed.otp_code,
            })
            .map_err(|e| e.to_string())?;

        self.store
            .get_message_detail(message_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Message disappeared after update".to_owned())
    }

    /// Runs a server-side search for one account and merges results into SQLite + FTS5.
    pub async fn search_account_server(
        &self,
        account_id: i64,
        query: &str,
        top: usize,
        now_ms: i64,
    ) -> Result<Vec<MessageSummary>, String> {
        let account = self
            .store
            .get_account(account_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Account not found".to_owned())?;
        let email = account.email.clone();
        let q = query.to_owned();
        let backends = self.backends.clone();

        let (remote_hits, _tok) = self
            .call_with_token_retry(account_id, now_ms, move |tok| {
                let b = backends.for_protocol(tok.protocol).clone();
                let em = email.clone();
                let qs = q.clone();
                async move { b.search_server(&tok.access_token, &em, &qs, top).await }
            })
            .await
            .map_err(|e| e.to_string())?;

        let mut fallback_search_folder_id: Option<i64> = None;
        let mut remote_ids = Vec::with_capacity(remote_hits.len());
        for m in &remote_hits {
            let (target_folder_id, preserve_existing) =
                if let Some(parent_rid) = m.parent_folder_remote_id.as_deref() {
                    if let Some(existing) = self
                        .store
                        .get_folder_by_remote_id(account_id, parent_rid)
                        .map_err(|e| e.to_string())?
                    {
                        (existing.id, false)
                    } else {
                        let fid = self
                            .store
                            .upsert_folder(
                                &UpsertFolderInput {
                                    account_id,
                                    remote_id: parent_rid.to_owned(),
                                    display_name: "Other Folder".into(),
                                    well_known_role: None,
                                    unread_count: 0,
                                    total_count: 0,
                                    imap_uidvalidity: None,
                                    imap_last_uid: None,
                                },
                                now_ms,
                            )
                            .map_err(|e| e.to_string())?;
                        (fid, false)
                    }
                } else {
                    let fid = match fallback_search_folder_id {
                        Some(id) => id,
                        None => {
                            let id = self
                                .store
                                .upsert_folder(
                                    &UpsertFolderInput {
                                        account_id,
                                        remote_id: "__search__".into(),
                                        display_name: "Search".into(),
                                        well_known_role: None,
                                        unread_count: 0,
                                        total_count: 0,
                                        imap_uidvalidity: None,
                                        imap_last_uid: None,
                                    },
                                    now_ms,
                                )
                                .map_err(|e| e.to_string())?;
                            fallback_search_folder_id = Some(id);
                            id
                        }
                    };
                    (fid, true)
                };
            self.store_remote_meta(account_id, target_folder_id, m, now_ms, preserve_existing)?;
            remote_ids.push(m.remote_id.clone());
        }

        // Return stored summaries for the exact server-matched IDs so hits matching
        // text outside the downloaded snippet/preview are never dropped by local FTS.
        self.store
            .get_messages_by_remote_ids(account_id, &remote_ids)
            .map_err(|e| e.to_string())
    }

    /// Returns `Ok(Some(notice))` when a newly inserted message was stored,
    /// `Ok(None)` if already seen, or `Err` on storage failure.
    pub(crate) fn store_remote_meta(
        &self,
        account_id: i64,
        folder_id: i64,
        m: &RemoteMessageMeta,
        now_ms: i64,
        preserve_existing_folder: bool,
    ) -> Result<Option<StoredNotice>, String> {
        let otp = detect_otp(&m.subject, &m.snippet);
        let inserted = self
            .store
            .upsert_message_with_options(
                &NewStoredMessage {
                    account_id,
                    folder_id,
                    remote_id: m.remote_id.clone(),
                    internet_message_id: m.internet_message_id.clone(),
                    received_at: if m.received_at > 0 {
                        m.received_at
                    } else {
                        now_ms
                    },
                    first_seen_at: now_ms,
                    subject: m.subject.clone(),
                    sender_name: m.sender_name.clone(),
                    sender_email: m.sender_email.clone(),
                    to_recipients: m.to_recipients.clone(),
                    cc_recipients: m.cc_recipients.clone(),
                    snippet: m.snippet.clone(),
                    otp_code: otp.code.clone(),
                    priority: otp.priority.as_str().to_owned(),
                    is_read: m.is_read,
                    has_attachments: m.has_attachments,
                    size_bytes: m.size_bytes,
                },
                preserve_existing_folder,
            )
            .map_err(|e| e.to_string())?;
        Ok(inserted.then(|| {
            let safe_otp = otp.code.clone().filter(|_| {
                redact_secrets_in_text(&m.subject) == m.subject
                    && redact_secrets_in_text(&m.snippet) == m.snippet
            });
            (
                otp.code,
                NewMessageNotice {
                    account_id,
                    message_key: if m.internet_message_id.trim().is_empty() {
                        format!("remote:{}", m.remote_id)
                    } else {
                        format!("internet:{}", m.internet_message_id.trim())
                    },
                    sender_email: m.sender_email.clone(),
                    // Do not promote a credential fragment to an OS-visible code.
                    otp_code: safe_otp,
                    high_priority: otp.priority == outlook_core::OtpPriority::High,
                },
            )
        }))
    }

    fn record_sync_error(
        &self,
        account: &outlook_core::Account,
        err: SyncCallError,
        now_ms: i64,
    ) -> (AccountStatus, String, String) {
        let _ = self.store.mark_account_checked(account.id, now_ms, false);
        match err {
            SyncCallError::Auth(auth_err) => {
                // TokenManager already persisted auth status transitions.
                (
                    auth_err.account_status(),
                    auth_err.code(),
                    auth_err.to_string(),
                )
            }
            SyncCallError::Mail(mail_err) => {
                let current = AccountStateSnapshot {
                    status: account.status,
                    previous_status: account.status,
                    has_refresh_token: account.has_refresh_token,
                    consecutive_errors: account.consecutive_errors,
                    next_retry_at: account.next_retry_at,
                    last_error_code: account.last_error_code.clone(),
                    last_error_message: account.last_error_message.clone(),
                };
                let code = mail_err.code();
                let msg = mail_err.to_string();
                let event = match mail_err {
                    MailError::RateLimited {
                        retry_after_ms,
                        message,
                    } => AccountEvent::RateLimited {
                        retry_after_ms,
                        code: code.clone(),
                        message,
                    },
                    MailError::Unauthorized(message) => AccountEvent::TokenExpired {
                        code: code.clone(),
                        message,
                    },
                    _ => AccountEvent::TransientError {
                        code: code.clone(),
                        message: msg.clone(),
                    },
                };
                let jitter = rand::rng().random_range(-200..=200);
                let transition = apply_transition(&current, event, now_ms, jitter);
                if self
                    .store
                    .get_account(account.id)
                    .ok()
                    .flatten()
                    .is_some_and(|a| a.has_refresh_token)
                {
                    let _ = self
                        .store
                        .update_account_state(account.id, &transition.next, now_ms);
                }
                (transition.next.status, code, msg)
            }
        }
    }
}

#[derive(Debug)]
enum SyncCallError {
    Auth(AuthError),
    Mail(MailError),
}

impl std::fmt::Display for SyncCallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Auth(e) => write!(f, "{e}"),
            Self::Mail(e) => write!(f, "{e}"),
        }
    }
}

fn select_inbox_folder(folders: &[RemoteFolder], protocol: ProtocolKind) -> RemoteFolder {
    if let Some(found) = folders
        .iter()
        .find(|f| f.well_known_role.as_deref() == Some("inbox"))
    {
        return found.clone();
    }
    let remote_id = match protocol {
        ProtocolKind::Imap => "INBOX",
        ProtocolKind::Graph | ProtocolKind::Auto => "inbox",
    };
    RemoteFolder {
        remote_id: remote_id.into(),
        display_name: "Inbox".into(),
        well_known_role: Some("inbox".into()),
        unread_count: 0,
        total_count: 0,
        imap_uidvalidity: None,
        imap_last_uid: None,
    }
}
