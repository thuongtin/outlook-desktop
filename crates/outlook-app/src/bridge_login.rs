use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use outlook_auth::{AuthError, TokenBundle, extract_jwt_emails};
use outlook_core::secret::sanitize_error_message;
use outlook_core::{
    AccountEvent, AccountStateSnapshot, AccountStatus, ProtocolKind, SecretString, apply_transition,
};
use outlook_scheduler::scheduler::now_epoch_ms;
use outlook_store::Store;
use tokio::sync::{mpsc, oneshot, watch};

use crate::bridge::UiNotification;

struct ActiveLoginEntry {
    generation: u64,
    phase_cancel_tx: Option<oneshot::Sender<()>>,
    finalize_cancel_tx: watch::Sender<bool>,
}

/// Tracks active interactive login sessions by generation so cancellation, sign-out,
/// account deletion, or a newer login attempt prevents an older session from committing tokens.
#[derive(Clone, Default)]
pub struct ActiveLoginRegistry {
    next_gen: Arc<AtomicU64>,
    entries: Arc<Mutex<HashMap<i64, ActiveLoginEntry>>>,
}

impl ActiveLoginRegistry {
    pub fn start(&self, account_id: i64) -> (u64, oneshot::Receiver<()>, watch::Receiver<bool>) {
        let generation = self.next_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let (phase_tx, phase_rx) = oneshot::channel();
        let (fin_tx, fin_rx) = watch::channel(false);

        let mut map = self.entries.lock().expect("login_registry poisoned");
        if let Some(prev) = map.insert(
            account_id,
            ActiveLoginEntry {
                generation,
                phase_cancel_tx: Some(phase_tx),
                finalize_cancel_tx: fin_tx,
            },
        ) {
            let _ = prev.finalize_cancel_tx.send(true);
            if let Some(tx) = prev.phase_cancel_tx {
                let _ = tx.send(());
            }
        }
        (generation, phase_rx, fin_rx)
    }

    pub fn cancel(&self, account_id: i64) -> bool {
        let removed = self
            .entries
            .lock()
            .expect("login_registry poisoned")
            .remove(&account_id);
        if let Some(entry) = removed {
            let _ = entry.finalize_cancel_tx.send(true);
            if let Some(tx) = entry.phase_cancel_tx {
                let _ = tx.send(());
            }
            true
        } else {
            false
        }
    }

    pub fn is_active(&self, account_id: i64, generation: u64) -> bool {
        self.entries
            .lock()
            .expect("login_registry poisoned")
            .get(&account_id)
            .is_some_and(|e| e.generation == generation)
    }

    pub fn is_superseded(&self, account_id: i64, generation: u64) -> bool {
        self.entries
            .lock()
            .expect("login_registry poisoned")
            .get(&account_id)
            .is_some_and(|e| e.generation > generation)
    }

    pub fn finish_if_active<F, R>(&self, account_id: i64, generation: u64, f: F) -> Option<R>
    where
        F: FnOnce() -> R,
    {
        let mut map = self.entries.lock().expect("login_registry poisoned");
        let matches = map
            .get(&account_id)
            .is_some_and(|e| e.generation == generation);
        if !matches {
            return None;
        }
        let res = f();
        map.remove(&account_id);
        Some(res)
    }

    pub fn clear_if_matching(&self, account_id: i64, generation: u64) {
        let mut map = self.entries.lock().expect("login_registry poisoned");
        if map
            .get(&account_id)
            .is_some_and(|e| e.generation == generation)
        {
            map.remove(&account_id);
        }
    }
}

pub struct LoginFinalizeCtx<'a> {
    pub store: &'a Store,
    pub backends: &'a outlook_scheduler::SyncBackends,
    pub tx: &'a mpsc::UnboundedSender<UiNotification>,
    pub registry: &'a ActiveLoginRegistry,
    pub generation: u64,
    pub cancel_rx: &'a mut watch::Receiver<bool>,
    pub account_id: i64,
    pub email: &'a str,
    pub current_logging_in: &'a AccountStateSnapshot,
    pub requested_protocol: ProtocolKind,
    /// Client id to store with the tokens; `None` keeps the account's own.
    pub persist_client_id: Option<&'a str>,
}

pub async fn finish_interactive_login(
    ctx: &mut LoginFinalizeCtx<'_>,
    result: Result<TokenBundle, AuthError>,
) {
    let store = ctx.store;
    let backends = ctx.backends;
    let tx = ctx.tx;
    let registry = ctx.registry;
    let generation = ctx.generation;
    let account_id = ctx.account_id;
    let email = ctx.email;
    let current_logging_in = ctx.current_logging_in;
    let requested_protocol = ctx.requested_protocol;
    let persist_client_id = ctx.persist_client_id;
    let now = now_epoch_ms();

    if !registry.is_active(account_id, generation) {
        if !registry.is_superseded(account_id, generation) {
            restore_cancelled_if_still_logging_in(store, tx, account_id, current_logging_in, now);
        }
        return;
    }

    match result {
        Ok(bundle) => {
            let Some(refresh) = bundle.refresh_token else {
                let committed = registry.finish_if_active(account_id, generation, || {
                    let t = apply_transition(
                        current_logging_in,
                        AccountEvent::InteractiveLoginFailed {
                            target: AccountStatus::Error,
                            code: "missing_refresh_token".into(),
                            message: "Microsoft did not return a refresh token (offline_access)"
                                .into(),
                        },
                        now,
                        0,
                    );
                    let _ = store.update_account_state(account_id, &t.next, now);
                });
                if committed.is_some() {
                    let _ = tx.send(UiNotification::AccountsChanged);
                    let _ = tx.send(UiNotification::LoginFinished {
                        account_id,
                        ok: false,
                        message: "Missing refresh token".into(),
                    });
                }
                return;
            };
            // The sign-in asked Microsoft for one protocol's scopes, so verify and store that one.
            // The granted `scope` string can also list the other resource's permissions.
            let proto = match requested_protocol {
                ProtocolKind::Imap => ProtocolKind::Imap,
                ProtocolKind::Graph | ProtocolKind::Auto => ProtocolKind::Graph,
            };

            // Verify authenticated mailbox identity while observing cancellation so a user
            // cancelling or signing out during identity verification aborts before commit.
            let expected = email.trim().to_ascii_lowercase();
            let verify_res = tokio::select! {
                _ = wait_for_cancel(ctx.cancel_rx) => {
                    registry.clear_if_matching(account_id, generation);
                    if !registry.is_superseded(account_id, generation) {
                        restore_cancelled_if_still_logging_in(store, tx, account_id, current_logging_in, now);
                    }
                    return;
                }
                res = verify_login_identity(backends, proto, &bundle.access_token, &expected) => res,
            };

            if let Err((code, msg)) = verify_res {
                // Scope names only: never log tokens, codes or passwords.
                tracing::warn!(
                    account_id,
                    requested = requested_protocol.as_str(),
                    detected = bundle.detected_protocol.map_or("unknown", ProtocolKind::as_str),
                    scopes = %sanitize_error_message(&bundle.scope, 600),
                    %code,
                    "sign-in identity verification failed"
                );
                let committed = registry.finish_if_active(account_id, generation, || {
                    let t = apply_transition(
                        current_logging_in,
                        AccountEvent::InteractiveLoginFailed {
                            target: AccountStatus::Error,
                            code,
                            message: msg.clone(),
                        },
                        now,
                        0,
                    );
                    let _ = store.update_account_state(account_id, &t.next, now);
                });
                if committed.is_some() {
                    let _ = tx.send(UiNotification::AccountsChanged);
                    let _ = tx.send(UiNotification::LoginFinished {
                        account_id,
                        ok: false,
                        message: msg,
                    });
                } else if !registry.is_superseded(account_id, generation) {
                    restore_cancelled_if_still_logging_in(
                        store,
                        tx,
                        account_id,
                        current_logging_in,
                        now,
                    );
                }
                return;
            }

            let commit_now = now_epoch_ms();
            let expires_at = commit_now + bundle.expires_in_secs.max(60) * 1000;
            let saved = registry.finish_if_active(account_id, generation, || {
                // Active session generation authorizes persistence even if a concurrent
                // background health check modified auth_state; only abort if deleted.
                let account_exists = store.get_account(account_id).ok().flatten().is_some();
                if !account_exists {
                    return false;
                }
                store
                    .save_rotated_tokens(&outlook_store::RotateTokensInput {
                        account_id,
                        email,
                        refresh_token: &refresh,
                        access_token: &bundle.access_token,
                        access_expires_at: expires_at,
                        scope: &bundle.scope,
                        detected_protocol: Some(proto),
                        client_id: persist_client_id,
                        now_ms: commit_now,
                    })
                    .is_ok()
            });

            if saved == Some(true) {
                let _ = tx.send(UiNotification::AccountsChanged);
                let _ = tx.send(UiNotification::LoginFinished {
                    account_id,
                    ok: true,
                    message: format!("Signed in {email} ({})", proto.label()),
                });
            } else if !registry.is_superseded(account_id, generation) {
                restore_cancelled_if_still_logging_in(
                    store,
                    tx,
                    account_id,
                    current_logging_in,
                    commit_now,
                );
            }
        }
        Err(AuthError::Cancelled) => {
            registry.clear_if_matching(account_id, generation);
            if !registry.is_superseded(account_id, generation) {
                restore_cancelled_if_still_logging_in(
                    store,
                    tx,
                    account_id,
                    current_logging_in,
                    now,
                );
            }
        }
        Err(err) => {
            let committed = registry.finish_if_active(account_id, generation, || {
                let t = apply_transition(
                    current_logging_in,
                    AccountEvent::InteractiveLoginFailed {
                        target: err.account_status(),
                        code: err.code(),
                        message: err.to_string(),
                    },
                    now,
                    0,
                );
                let _ = store.update_account_state(account_id, &t.next, now);
            });
            if committed.is_some() {
                let _ = tx.send(UiNotification::AccountsChanged);
                let _ = tx.send(UiNotification::LoginFinished {
                    account_id,
                    ok: false,
                    message: err.to_string(),
                });
            } else if !registry.is_superseded(account_id, generation) {
                restore_cancelled_if_still_logging_in(
                    store,
                    tx,
                    account_id,
                    current_logging_in,
                    now,
                );
            }
        }
    }
}

fn restore_cancelled_if_still_logging_in(
    store: &Store,
    tx: &mpsc::UnboundedSender<UiNotification>,
    account_id: i64,
    current_logging_in: &AccountStateSnapshot,
    now_ms: i64,
) {
    if store
        .get_account(account_id)
        .ok()
        .flatten()
        .is_some_and(|a| a.status == AccountStatus::LoggingIn)
    {
        let t = apply_transition(
            current_logging_in,
            AccountEvent::InteractiveLoginCancelled,
            now_ms,
            0,
        );
        let _ = store.update_account_state(account_id, &t.next, now_ms);
    }
    let _ = tx.send(UiNotification::AccountsChanged);
    let _ = tx.send(UiNotification::LoginFinished {
        account_id,
        ok: false,
        message: "Sign-in cancelled".into(),
    });
}

async fn wait_for_cancel(rx: &mut watch::Receiver<bool>) {
    if *rx.borrow() {
        return;
    }
    while rx.changed().await.is_ok() {
        if *rx.borrow() {
            return;
        }
    }
    std::future::pending::<()>().await;
}

async fn verify_login_identity(
    backends: &outlook_scheduler::SyncBackends,
    proto: ProtocolKind,
    access_token: &SecretString,
    expected: &str,
) -> Result<(), (String, String)> {
    let jwt_emails = extract_jwt_emails(access_token.expose());

    match proto {
        ProtocolKind::Graph | ProtocolKind::Auto => {
            let mut candidates = Vec::new();
            let whoami_res = backends
                .for_protocol(proto)
                .whoami_emails(access_token)
                .await;
            let graph_error = match whoami_res {
                Ok(found) => {
                    candidates.extend(found);
                    None
                }
                Err(err) => Some(err),
            };
            for e in &jwt_emails {
                if !candidates.contains(e) {
                    candidates.push(e.clone());
                }
            }
            let matches_expected = candidates.iter().any(|c| c == expected);
            // A matching claim alone does not prove Graph can open the mailbox.
            if matches_expected && graph_error.is_none() {
                return Ok(());
            }
            if !matches_expected && let Some(actual) = candidates.first() {
                return Err((
                    "identity_mismatch".into(),
                    format!(
                        "Signed in as {actual}, expected {expected}. Please retry in a private browser window."
                    ),
                ));
            }
            let detail = graph_error.map(|e| format!(" ({e})")).unwrap_or_default();
            Err((
                "identity_verification_failed".into(),
                format!("Could not verify signed-in mailbox identity for {expected}{detail}."),
            ))
        }
        ProtocolKind::Imap => {
            if !jwt_emails.is_empty() {
                if jwt_emails.iter().any(|c| c == expected) {
                    return Ok(());
                }
                return Err((
                    "identity_mismatch".into(),
                    format!(
                        "Signed in as {}, expected {expected}. Please retry in a private browser window.",
                        jwt_emails[0]
                    ),
                ));
            }
            match backends.imap.list_folders(access_token, expected).await {
                Ok(_) => Ok(()),
                // A rejection alone does not tell us which mailbox the token belongs to.
                Err(outlook_mail::MailError::Unauthorized(reason)) => Err((
                    "imap_access_rejected".into(),
                    format!(
                        "IMAP refused the sign-in for {expected}. Check that IMAP is on (Outlook.com: Settings > Mail > Forwarding and IMAP) and that you signed in to this account. Server: {}",
                        sanitize_error_message(&reason, 120)
                    ),
                )),
                Err(err) => Err((
                    "identity_verification_failed".into(),
                    format!("Could not verify IMAP mailbox identity for {expected}: {err}"),
                )),
            }
        }
    }
}

#[cfg(test)]
#[path = "bridge_login_protocol_tests.rs"]
mod protocol_tests;

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use async_trait::async_trait;
    use outlook_core::import::{ImportParseOptions, parse_import_text};
    use outlook_mail::{MailBackend, MailError, RemoteFolder, RemoteMessageMeta};
    use outlook_store::{InMemoryKeyProvider, VaultCrypto};

    use super::*;

    pub(super) struct IdentityMockBackend {
        pub(super) whoami: Result<Vec<String>, String>,
        pub(super) imap_folders_ok: bool,
        pub(super) delay_ms: u64,
    }

    #[async_trait]
    impl MailBackend for IdentityMockBackend {
        async fn list_folders(
            &self,
            _access_token: &SecretString,
            _email: &str,
        ) -> Result<Vec<RemoteFolder>, MailError> {
            if self.delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(self.delay_ms)).await;
            }
            if self.imap_folders_ok {
                Ok(vec![])
            } else {
                Err(MailError::Unauthorized("NO AUTHENTICATE failed".into()))
            }
        }

        async fn fetch_messages(
            &self,
            _access_token: &SecretString,
            _email: &str,
            _folder: &RemoteFolder,
            _top: usize,
        ) -> Result<Vec<RemoteMessageMeta>, MailError> {
            Ok(vec![])
        }

        async fn fetch_raw_mime(
            &self,
            _access_token: &SecretString,
            _email: &str,
            _folder_remote_id: &str,
            _message_remote_id: &str,
            _max_bytes: usize,
        ) -> Result<Vec<u8>, MailError> {
            Ok(vec![])
        }

        async fn search_server(
            &self,
            _access_token: &SecretString,
            _email: &str,
            _query: &str,
            _top: usize,
        ) -> Result<Vec<RemoteMessageMeta>, MailError> {
            Ok(vec![])
        }

        async fn whoami_emails(
            &self,
            _access_token: &SecretString,
        ) -> Result<Vec<String>, MailError> {
            if self.delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(self.delay_ms)).await;
            }
            match &self.whoami {
                Ok(v) => Ok(v.clone()),
                Err(msg) => Err(MailError::Network(msg.clone())),
            }
        }
    }

    pub(super) fn make_logging_in_store(email: &str) -> (Store, i64, AccountStateSnapshot) {
        let crypto = VaultCrypto::from_provider(&InMemoryKeyProvider::from_bytes([7u8; 32]))
            .expect("crypto");
        let store = Store::open_in_memory(crypto).expect("store");
        let parsed = parse_import_text(email, ImportParseOptions::default());
        store
            .import_accounts(&parsed.accounts, false, 1_000)
            .unwrap();
        let id = store.get_account_by_email(email).unwrap().unwrap().id;
        let logging_in = AccountStateSnapshot {
            status: AccountStatus::LoggingIn,
            previous_status: AccountStatus::NotLoggedIn,
            has_refresh_token: false,
            consecutive_errors: 0,
            next_retry_at: None,
            last_error_code: None,
            last_error_message: None,
        };
        store.update_account_state(id, &logging_in, 1_500).unwrap();
        (store, id, logging_in)
    }

    #[tokio::test]
    async fn finish_interactive_login_rejects_mismatched_graph_identity() {
        let (store, id, logging_in) = make_logging_in_store("alice@outlook.com");
        let backends = outlook_scheduler::SyncBackends {
            graph: Arc::new(IdentityMockBackend {
                whoami: Ok(vec!["bob@outlook.com".into()]),
                imap_folders_ok: true,
                delay_ms: 0,
            }),
            imap: Arc::new(IdentityMockBackend {
                whoami: Ok(vec![]),
                imap_folders_ok: false,
                delay_ms: 0,
            }),
        };
        let registry = ActiveLoginRegistry::default();
        let (generation, _phase_rx, mut cancel_rx) = registry.start(id);
        let (tx, mut rx) = mpsc::unbounded_channel();
        let bundle = TokenBundle {
            access_token: SecretString::new("opaque_access_token"),
            refresh_token: Some(SecretString::new(
                "M.C501_BAY_bob_token_0123456789abcdefghijklmnop",
            )),
            expires_in_secs: 3600,
            scope: "Mail.ReadWrite User.Read".into(),
            detected_protocol: Some(ProtocolKind::Graph),
        };

        finish_interactive_login(
            &mut LoginFinalizeCtx {
                store: &store,
                backends: &backends,
                tx: &tx,
                registry: &registry,
                generation,
                cancel_rx: &mut cancel_rx,
                account_id: id,
                email: "alice@outlook.com",
                current_logging_in: &logging_in,
                requested_protocol: ProtocolKind::Graph,
                persist_client_id: None,
            },
            Ok(bundle),
        )
        .await;

        let acct = store.get_account(id).unwrap().unwrap();
        assert!(!acct.has_refresh_token);
        assert_eq!(acct.status, AccountStatus::Error);
        assert_eq!(acct.last_error_code.as_deref(), Some("identity_mismatch"));

        let mut saw_failure = false;
        while let Ok(note) = rx.try_recv() {
            if let UiNotification::LoginFinished { ok, .. } = note {
                saw_failure = !ok;
            }
        }
        assert!(saw_failure);
    }

    #[tokio::test]
    async fn finish_interactive_login_rejects_unverifiable_imap_xoauth2_login() {
        let (store, id, logging_in) = make_logging_in_store("alice@outlook.com");
        let backends = outlook_scheduler::SyncBackends {
            graph: Arc::new(IdentityMockBackend {
                whoami: Ok(vec![]),
                imap_folders_ok: false,
                delay_ms: 0,
            }),
            imap: Arc::new(IdentityMockBackend {
                whoami: Ok(vec![]),
                imap_folders_ok: false,
                delay_ms: 0,
            }),
        };
        let registry = ActiveLoginRegistry::default();
        let (generation, _phase_rx, mut cancel_rx) = registry.start(id);
        let (tx, _rx) = mpsc::unbounded_channel();
        let bundle = TokenBundle {
            access_token: SecretString::new("opaque_imap_token"),
            refresh_token: Some(SecretString::new(
                "M.C501_BAY_imap_bob_0123456789abcdefghijklmnop",
            )),
            expires_in_secs: 3600,
            scope: "https://outlook.office.com/IMAP.AccessAsUser.All".into(),
            detected_protocol: Some(ProtocolKind::Imap),
        };

        finish_interactive_login(
            &mut LoginFinalizeCtx {
                store: &store,
                backends: &backends,
                tx: &tx,
                registry: &registry,
                generation,
                cancel_rx: &mut cancel_rx,
                account_id: id,
                email: "alice@outlook.com",
                current_logging_in: &logging_in,
                requested_protocol: ProtocolKind::Imap,
                persist_client_id: None,
            },
            Ok(bundle),
        )
        .await;

        let acct = store.get_account(id).unwrap().unwrap();
        assert!(!acct.has_refresh_token);
        assert_eq!(
            acct.last_error_code.as_deref(),
            Some("imap_access_rejected")
        );
    }

    #[tokio::test]
    async fn finish_interactive_login_aborts_commit_when_cancelled_during_verification() {
        let (store, id, logging_in) = make_logging_in_store("alice@outlook.com");
        let backends = outlook_scheduler::SyncBackends {
            graph: Arc::new(IdentityMockBackend {
                whoami: Ok(vec!["alice@outlook.com".into()]),
                imap_folders_ok: true,
                delay_ms: 120,
            }),
            imap: Arc::new(IdentityMockBackend {
                whoami: Ok(vec![]),
                imap_folders_ok: true,
                delay_ms: 120,
            }),
        };
        let registry = ActiveLoginRegistry::default();
        let (generation, _phase_rx, mut cancel_rx) = registry.start(id);
        let (tx, _rx) = mpsc::unbounded_channel();
        let bundle = TokenBundle {
            access_token: SecretString::new("opaque_alice_token"),
            refresh_token: Some(SecretString::new(
                "M.C501_BAY_alice_cancelled_0123456789abcdefgh",
            )),
            expires_in_secs: 3600,
            scope: "Mail.ReadWrite User.Read".into(),
            detected_protocol: Some(ProtocolKind::Graph),
        };

        let store_task = store.clone();
        let registry_task = registry.clone();
        let handle = tokio::spawn(async move {
            finish_interactive_login(
                &mut LoginFinalizeCtx {
                    store: &store_task,
                    backends: &backends,
                    tx: &tx,
                    registry: &registry_task,
                    generation,
                    cancel_rx: &mut cancel_rx,
                    account_id: id,
                    email: "alice@outlook.com",
                    current_logging_in: &logging_in,
                    requested_protocol: ProtocolKind::Graph,
                    persist_client_id: None,
                },
                Ok(bundle),
            )
            .await;
        });

        tokio::time::sleep(Duration::from_millis(25)).await;
        assert!(registry.cancel(id));
        handle.await.unwrap();

        let acct = store.get_account(id).unwrap().unwrap();
        assert!(
            !acct.has_refresh_token,
            "cancelled login must not save tokens"
        );
        assert_eq!(acct.status, AccountStatus::NotLoggedIn);
    }

    #[tokio::test]
    async fn superseded_login_cleanup_does_not_reset_newer_session() {
        let (store, id, logging_in) = make_logging_in_store("alice@outlook.com");
        let backends = outlook_scheduler::SyncBackends {
            graph: Arc::new(IdentityMockBackend {
                whoami: Ok(vec!["alice@outlook.com".into()]),
                imap_folders_ok: true,
                delay_ms: 0,
            }),
            imap: Arc::new(IdentityMockBackend {
                whoami: Ok(vec![]),
                imap_folders_ok: true,
                delay_ms: 0,
            }),
        };
        let registry = ActiveLoginRegistry::default();
        let (gen1, _phase1, mut cancel1) = registry.start(id);
        let (gen2, _phase2, mut cancel2) = registry.start(id);
        let (tx, mut rx) = mpsc::unbounded_channel();

        finish_interactive_login(
            &mut LoginFinalizeCtx {
                store: &store,
                backends: &backends,
                tx: &tx,
                registry: &registry,
                generation: gen1,
                cancel_rx: &mut cancel1,
                account_id: id,
                email: "alice@outlook.com",
                current_logging_in: &logging_in,
                requested_protocol: ProtocolKind::Graph,
                persist_client_id: None,
            },
            Err(AuthError::Cancelled),
        )
        .await;

        assert_eq!(
            store.get_account(id).unwrap().unwrap().status,
            AccountStatus::LoggingIn
        );
        assert!(rx.try_recv().is_err());

        let bundle = TokenBundle {
            access_token: SecretString::new("opaque_alice_gen2"),
            refresh_token: Some(SecretString::new(
                "M.C501_BAY_alice_gen2_token_0123456789abcdefg",
            )),
            expires_in_secs: 3600,
            scope: "Mail.ReadWrite User.Read".into(),
            detected_protocol: Some(ProtocolKind::Graph),
        };
        finish_interactive_login(
            &mut LoginFinalizeCtx {
                store: &store,
                backends: &backends,
                tx: &tx,
                registry: &registry,
                generation: gen2,
                cancel_rx: &mut cancel2,
                account_id: id,
                email: "alice@outlook.com",
                current_logging_in: &logging_in,
                requested_protocol: ProtocolKind::Graph,
                persist_client_id: None,
            },
            Ok(bundle),
        )
        .await;

        let acct = store.get_account(id).unwrap().unwrap();
        assert_eq!(acct.status, AccountStatus::Ok);
        assert!(acct.has_refresh_token);
    }

    #[tokio::test]
    async fn finish_interactive_login_succeeds_if_background_check_updated_status() {
        let (store, id, logging_in) = make_logging_in_store("alice@outlook.com");
        let backends = outlook_scheduler::SyncBackends {
            graph: Arc::new(IdentityMockBackend {
                whoami: Ok(vec!["alice@outlook.com".into()]),
                imap_folders_ok: true,
                delay_ms: 0,
            }),
            imap: Arc::new(IdentityMockBackend {
                whoami: Ok(vec![]),
                imap_folders_ok: true,
                delay_ms: 0,
            }),
        };
        let registry = ActiveLoginRegistry::default();
        let (generation, _phase, mut cancel_rx) = registry.start(id);
        let (tx, _rx) = mpsc::unbounded_channel();

        // Simulate a concurrent background check updating auth_state to Error while login is active.
        store
            .update_account_state(
                id,
                &AccountStateSnapshot {
                    status: AccountStatus::Error,
                    previous_status: AccountStatus::LoggingIn,
                    has_refresh_token: false,
                    consecutive_errors: 1,
                    next_retry_at: None,
                    last_error_code: Some("network_error".into()),
                    last_error_message: Some("transient".into()),
                },
                2_000,
            )
            .unwrap();

        let bundle = TokenBundle {
            access_token: SecretString::new("opaque_alice_fresh"),
            refresh_token: Some(SecretString::new(
                "M.C501_BAY_alice_fresh_token_0123456789abcdef",
            )),
            expires_in_secs: 3600,
            scope: "Mail.ReadWrite User.Read".into(),
            detected_protocol: Some(ProtocolKind::Graph),
        };
        finish_interactive_login(
            &mut LoginFinalizeCtx {
                store: &store,
                backends: &backends,
                tx: &tx,
                registry: &registry,
                generation,
                cancel_rx: &mut cancel_rx,
                account_id: id,
                email: "alice@outlook.com",
                current_logging_in: &logging_in,
                requested_protocol: ProtocolKind::Graph,
                persist_client_id: None,
            },
            Ok(bundle),
        )
        .await;

        let acct = store.get_account(id).unwrap().unwrap();
        assert_eq!(acct.status, AccountStatus::Ok);
        assert!(acct.has_refresh_token);
    }

    const OTHER_CLIENT: &str = "11111111-2222-3333-4444-555555555555";

    /// Signs `alice` in as `whoami`, asking to persist `persist`; returns the account after.
    async fn sign_in_as(whoami: &str, persist: Option<&str>) -> outlook_core::Account {
        let (store, id, logging_in) = make_logging_in_store("alice@outlook.com");
        store
            .save_rotated_tokens(&outlook_store::RotateTokensInput {
                account_id: id,
                email: "alice@outlook.com",
                refresh_token: &SecretString::new("old-refresh"),
                access_token: &SecretString::new("old-access"),
                access_expires_at: 2_000,
                scope: "Mail.Read",
                detected_protocol: Some(ProtocolKind::Graph),
                client_id: Some(OTHER_CLIENT),
                now_ms: 1_600,
            })
            .unwrap();
        let backend = || {
            Arc::new(IdentityMockBackend {
                whoami: Ok(vec![whoami.into()]),
                imap_folders_ok: true,
                delay_ms: 0,
            })
        };
        let backends = outlook_scheduler::SyncBackends {
            graph: backend(),
            imap: backend(),
        };
        let registry = ActiveLoginRegistry::default();
        let (generation, _phase_rx, mut cancel_rx) = registry.start(id);
        let (tx, _rx) = mpsc::unbounded_channel();
        finish_interactive_login(
            &mut LoginFinalizeCtx {
                store: &store,
                backends: &backends,
                tx: &tx,
                registry: &registry,
                generation,
                cancel_rx: &mut cancel_rx,
                account_id: id,
                email: "alice@outlook.com",
                current_logging_in: &logging_in,
                requested_protocol: ProtocolKind::Graph,
                persist_client_id: persist,
            },
            Ok(TokenBundle {
                access_token: SecretString::new("new-access"),
                refresh_token: Some(SecretString::new("new-refresh")),
                expires_in_secs: 3600,
                scope: "Mail.ReadWrite Mail.Send".into(),
                detected_protocol: Some(ProtocolKind::Graph),
            }),
        )
        .await;
        store.get_account(id).unwrap().unwrap()
    }

    #[tokio::test]
    async fn signing_in_with_the_default_client_saves_client_and_token_together() {
        let default = outlook_core::THUNDERBIRD_CLIENT_ID;
        let account = sign_in_as("alice@outlook.com", Some(default)).await;
        assert_eq!(account.client_id, default);
        assert!(account.granted_scope.contains("Mail.Send"));
    }

    #[tokio::test]
    async fn keeping_the_current_client_leaves_it_unchanged() {
        let account = sign_in_as("alice@outlook.com", None).await;
        assert_eq!(account.client_id, OTHER_CLIENT);
        assert!(account.granted_scope.contains("Mail.Send"));
    }

    #[tokio::test]
    async fn signing_in_to_the_wrong_mailbox_changes_nothing() {
        let default = outlook_core::THUNDERBIRD_CLIENT_ID;
        let account = sign_in_as("mallory@example.com", Some(default)).await;
        assert_eq!(account.client_id, OTHER_CLIENT);
        assert_eq!(account.granted_scope, "Mail.Read");
    }
}
