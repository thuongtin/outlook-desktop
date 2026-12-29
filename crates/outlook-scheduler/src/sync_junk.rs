//! The Junk part of an account check. It runs after the Inbox is stored, with the same
//! token and concurrency permit.

use outlook_auth::ValidAccessToken;
use outlook_core::{
    Account, AccountEvent, AccountStateSnapshot, AccountStatus, ProtocolKind, apply_transition,
};
use outlook_mail::{MailError, RemoteFolder};
use outlook_store::UpsertFolderInput;
use tracing::warn;

use crate::sync::AccountSyncEngine;

pub(crate) enum JunkError {
    Mail(MailError),
    Store,
}

impl From<MailError> for JunkError {
    fn from(err: MailError) -> Self {
        Self::Mail(err)
    }
}

impl AccountSyncEngine {
    /// Stores the newest Junk mail. Nothing here counts as new mail or yields a notice or
    /// code; queuing for the notification rules happens in the database.
    pub(crate) async fn sync_junk(
        &self,
        account: &Account,
        token: &ValidAccessToken,
        folders: &[RemoteFolder],
        top: usize,
        now_ms: i64,
    ) -> Result<(), JunkError> {
        let backend = self.backends().for_protocol(token.protocol).clone();
        let Some(junk) = backend
            .find_junk_folder(&token.access_token, &account.email, folders)
            .await?
        else {
            return Ok(());
        };
        let page = backend
            .fetch_message_page(&token.access_token, &account.email, &junk, top, None)
            .await?;
        let folder_id = self
            .store()
            .upsert_folder(
                &UpsertFolderInput {
                    account_id: account.id,
                    remote_id: junk.remote_id,
                    display_name: junk.display_name,
                    well_known_role: Some("junk".into()),
                    unread_count: junk.unread_count,
                    total_count: junk.total_count,
                    imap_uidvalidity: junk.imap_uidvalidity,
                    imap_last_uid: junk.imap_last_uid,
                },
                now_ms,
            )
            .map_err(|_| JunkError::Store)?;
        // Graph names exactly one Junk folder; earlier versions also guessed by name.
        // IMAP keeps its guesses because every listing assigns them again.
        if token.protocol == ProtocolKind::Graph {
            self.store()
                .clear_other_junk_roles(account.id, folder_id)
                .map_err(|_| JunkError::Store)?;
        }
        for m in &page.messages {
            self.store_remote_meta(account.id, folder_id, m, now_ms, false)
                .map_err(|_| JunkError::Store)?;
        }
        self.history
            .record_head(account.id, folder_id, token.protocol, page);
        Ok(())
    }

    /// Leaves a trace on the account without failing it; the next successful check clears it.
    /// A 429 still holds the account back until `Retry-After`. Returns the resulting status.
    /// Server text is left out on purpose.
    pub(crate) fn record_junk_error(
        &self,
        account_id: i64,
        failure: JunkError,
        now_ms: i64,
    ) -> AccountStatus {
        let (code, retry_after_ms) = match failure {
            JunkError::Mail(err) => (
                format!("junk_{}", err.code()),
                match err {
                    MailError::RateLimited { retry_after_ms, .. } => Some(retry_after_ms),
                    _ => None,
                },
            ),
            JunkError::Store => ("junk_store_error".to_owned(), None),
        };
        warn!(account_id, code = %code, "junk folder check failed");
        let message = "Could not check the Junk folder".to_owned();
        let ok = AccountStateSnapshot {
            status: AccountStatus::Ok,
            previous_status: AccountStatus::Ok,
            has_refresh_token: true,
            consecutive_errors: 0,
            next_retry_at: None,
            last_error_code: Some(code.clone()),
            last_error_message: Some(message.clone()),
        };
        let next = match retry_after_ms {
            Some(retry_after_ms) => {
                apply_transition(
                    &ok,
                    AccountEvent::RateLimited {
                        retry_after_ms,
                        code,
                        message,
                    },
                    now_ms,
                    0,
                )
                .next
            }
            None => ok,
        };
        if self
            .store()
            .update_account_state(account_id, &next, now_ms)
            .is_err()
        {
            warn!(account_id, "could not record the junk folder failure");
        }
        next.status
    }
}

#[cfg(test)]
#[path = "sync_junk_tests.rs"]
mod tests;
