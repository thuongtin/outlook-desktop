use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use outlook_core::{AccountStatus, NewMessageNotice, ProtocolKind, pagination::resume_history};
use outlook_mail::{MailError, MessageCursor, MessagePage, RemoteFolder};
use outlook_store::messages::FolderPageOptions;

use super::{AccountSyncEngine, SyncCallError};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FolderRequest {
    Refresh,
    Restart,
    Older,
}

#[derive(Default)]
pub(crate) struct FolderPage {
    pub inserted: usize,
    pub notices: Vec<NewMessageNotice>,
    pub replay: bool,
}

type Scope = (i64, i64);

struct Position {
    protocol: ProtocolKind,
    head: HashSet<String>,
    next: Option<MessageCursor>,
    used: HashSet<MessageCursor>,
}

#[derive(Default)]
pub(crate) struct History(Mutex<HashMap<Scope, Position>>);

impl History {
    pub(crate) fn record_head(
        &self,
        account: i64,
        folder: i64,
        protocol: ProtocolKind,
        page: MessagePage,
    ) {
        let mut positions = self.0.lock().unwrap();
        let head: HashSet<_> = page.messages.into_iter().map(|m| m.remote_id).collect();
        // Rust tracks consumed cursors and compares remote IDs. Rattle
        // checks the decision given those facts, not the server snapshot.
        if let Some(old) = positions.get_mut(&(account, folder))
            && resume_history(
                !old.used.is_empty(),
                old.protocol == protocol,
                !old.head.is_disjoint(&head),
            )
        {
            old.head = head;
            return;
        }
        positions.insert(
            (account, folder),
            Position {
                protocol,
                head,
                next: page.next,
                used: HashSet::new(),
            },
        );
    }
}

impl AccountSyncEngine {
    pub fn history_complete(&self, account: i64, folder: i64) -> bool {
        self.history
            .0
            .lock()
            .unwrap()
            .get(&(account, folder))
            .is_some_and(|p| p.next.is_none())
    }

    /// A failed operation leaves the continuation untouched, including
    /// after a forced token refresh. Check backoff after acquiring a permit.
    pub(crate) async fn folder_page(
        &self,
        account_id: i64,
        folder_id: i64,
        top: usize,
        now_ms: i64,
        request: FolderRequest,
    ) -> Result<FolderPage, String> {
        let account = self
            .store
            .get_account(account_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Account not found".to_owned())?;
        if account.status == AccountStatus::RateLimited
            && let Some(deadline) = account.next_retry_at.filter(|until| *until > now_ms)
        {
            return Err(format!(
                "Rate limited. Retry in {} seconds.",
                (deadline - now_ms + 999) / 1000
            ));
        }
        let folder = self
            .store
            .list_folders(account_id)
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|f| f.id == folder_id && f.remote_id != "__search__")
            .ok_or_else(|| "Remote folder not found".to_owned())?;
        let remote_folder = RemoteFolder {
            remote_id: folder.remote_id,
            display_name: folder.display_name,
            well_known_role: folder.well_known_role,
            unread_count: folder.unread_count,
            total_count: folder.total_count,
            imap_uidvalidity: folder.imap_uidvalidity,
            imap_last_uid: folder.imap_last_uid,
        };
        let key = (account_id, folder_id);
        let cursor = if request == FolderRequest::Older {
            let positions = self.history.0.lock().unwrap();
            match positions.get(&key) {
                Some(p) if p.next.is_none() => return Ok(FolderPage::default()),
                Some(p) => p.next.clone(),
                None => None, // Newly opened app with a persistent SQLite cache.
            }
        } else {
            None
        };
        let (page, token) = self
            .call_with_token_retry(account_id, now_ms, |token| {
                let backend = self.backends.for_protocol(token.protocol);
                let email = &account.email;
                let folder = &remote_folder;
                let cursor = cursor.as_ref();
                async move {
                    backend
                        .fetch_message_page(&token.access_token, email, folder, top, cursor)
                        .await
                }
            })
            .await
            .map_err(|err| {
                if matches!(err, SyncCallError::Mail(MailError::RateLimited { .. })) {
                    self.record_sync_error(&account, err, now_ms).2
                } else {
                    err.to_string()
                }
            })?;

        if let (Some(current), Some(next)) = (&cursor, &page.next) {
            let positions = self.history.0.lock().unwrap();
            if current == next
                || positions
                    .get(&key)
                    .is_some_and(|p| p.next.as_ref() == Some(current) && p.used.contains(next))
            {
                return Err("Repeated continuation. Restart folder history.".into());
            }
        }

        let role = remote_folder.well_known_role.as_deref();
        let monitored = matches!(role, Some("inbox" | "junk"));
        let mut notices = Vec::new();
        let inserted = if request != FolderRequest::Refresh || monitored {
            let rows: Vec<_> = page
                .messages
                .iter()
                .map(|m| Self::metadata(account_id, folder_id, m, now_ms))
                .collect();
            // A new UID may carry an old MIME Date, and Graph delivery can
            // lag receivedDateTime. Use the same insert boundary as a poll.
            let options = FolderPageOptions {
                refresh_metadata: request == FolderRequest::Refresh,
                detect_arrivals: cursor.is_none() && monitored && account.last_success_at.is_some(),
            };
            let (count, arrivals) = self
                .store
                .store_folder_page(&rows, options)
                .map_err(|e| e.to_string())?;
            if role == Some("inbox") {
                for index in arrivals {
                    let m = &page.messages[index];
                    if !self
                        .store
                        .has_earlier_message_copy(account_id, &m.remote_id, &m.internet_message_id)
                        .unwrap_or(true)
                    {
                        notices.push(Self::notice(m, &rows[index]).1);
                    }
                }
            }
            count
        } else {
            let mut count = 0;
            for m in &page.messages {
                if self
                    .store_remote_meta(account_id, folder_id, m, now_ms, false)?
                    .is_some()
                {
                    count += 1;
                }
            }
            count
        };

        let mut replay = inserted == 0 && !page.messages.is_empty() && page.next.is_some();
        if let Some(cursor) = cursor {
            // A concurrent refresh may have replaced the head or another
            // caller may have committed this same page. Never rewind it.
            let mut positions = self.history.0.lock().unwrap();
            if let Some(p) = positions.get_mut(&key)
                && p.next.as_ref() == Some(&cursor)
            {
                p.used.insert(cursor);
                p.next = page.next;
            } else {
                replay = false;
            }
        } else {
            if request == FolderRequest::Restart {
                self.history.0.lock().unwrap().remove(&key);
            }
            self.history
                .record_head(account_id, folder_id, token.protocol, page);
        }
        Ok(FolderPage {
            inserted,
            notices,
            replay,
        })
    }
}
