use std::sync::{Arc, Mutex};
use std::time::Duration;

use outlook_auth::{
    DeviceCodeChallenge, LoopbackLoginSession, TokenManager, poll_device_code_until_complete,
    start_device_code,
};
use outlook_core::import::{ImportParseOptions, parse_import_text};
use outlook_core::{
    Account, AccountEvent, AccountStateSnapshot, AppSettings, Folder, MessageDetail,
    MessageSummary, NewMessageNotice, OutgoingState, ParsedImportAccount, ProtocolKind, ReplyMode,
    SearchQuery, SecretString, THUNDERBIRD_CLIENT_ID, apply_transition,
};
use outlook_scheduler::scheduler::now_epoch_ms;
use outlook_scheduler::{MailScheduler, SchedulerEvent};
use outlook_store::{
    ContactRole, ContactSuggestion, ImportSummary, PaletteRecent, RecentSearch, Store,
};
use tokio::sync::{broadcast, mpsc};

use crate::bridge_login::{ActiveLoginRegistry, LoginFinalizeCtx, finish_interactive_login};
use crate::bridge_send::{ReplyController, SendAction};
use crate::notifications::{NativeNotifications, NotificationPolicy};

#[path = "bridge_notify.rs"]
mod notify;
pub use mcp::{McpStatus, sidecar_path};
pub use notify::{TelegramStatus, seed_demo_telegram};
#[path = "bridge_mcp.rs"]
mod mcp;
#[path = "bridge_rules.rs"]
mod rules;
pub use rules::{RuleRow, RulesSnapshot, TestRow, seed_demo_rules};

/// Which OAuth client an interactive sign-in uses.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LoginClient {
    /// The client id stored with the account.
    #[default]
    Stored,
    /// The app's own default client, saved with the new tokens.
    Default,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LoginOptions {
    pub client: LoginClient,
    pub protocol: Option<ProtocolKind>,
}

/// The client id to sign in with, and the one to store if sign-in succeeds.
pub fn login_client_id(stored: &str, client: LoginClient) -> (String, Option<&'static str>) {
    match client {
        LoginClient::Default => (
            THUNDERBIRD_CLIENT_ID.to_owned(),
            Some(THUNDERBIRD_CLIENT_ID),
        ),
        LoginClient::Stored if stored.is_empty() => (THUNDERBIRD_CLIENT_ID.to_owned(), None),
        LoginClient::Stored => (stored.to_owned(), None),
    }
}

#[derive(Debug, Clone)]
pub enum UiNotification {
    AccountsChanged,
    HistoryLoaded {
        account: i64,
        folder: i64,
        result: Result<usize, String>,
    },
    Progress {
        active: usize,
        limit: usize,
        in_flight: usize,
    },
    ToastSuccess(String),
    ToastError(String),
    BrowserLoginStarted {
        account_id: i64,
        email: String,
        authorize_url: String,
    },
    DeviceCodeStarted {
        account_id: i64,
        email: String,
        challenge: DeviceCodeChallenge,
    },
    LoginFinished {
        account_id: i64,
        ok: bool,
        message: String,
    },
    MessageDetailLoaded(Box<MessageDetail>),
    MessageBodyFailed(i64),
    RuleBodyFailed {
        message_id: i64,
        request: u64,
    },
    ReplyPrepared {
        message_id: i64,
        result: Result<i64, String>,
    },
    ReplyFinished {
        outgoing_id: i64,
        result: Result<OutgoingState, String>,
    },
    ServerSearchCompleted {
        generation: u64,
        query: String,
        results: Vec<MessageSummary>,
        targeted_accounts: usize,
        failed_accounts: usize,
        first_error: Option<String>,
    },
}

#[derive(Clone)]
pub struct BackendHandle {
    rt: Arc<tokio::runtime::Runtime>,
    store: Store,
    tokens: TokenManager,
    scheduler: MailScheduler,
    native_notifications: NativeNotifications,
    replies: ReplyController,
    ui_tx: mpsc::UnboundedSender<UiNotification>,
    ui_rx: Arc<Mutex<Option<mpsc::UnboundedReceiver<UiNotification>>>>,
    login_registry: ActiveLoginRegistry,
    in_flight_body: Arc<Mutex<Option<tokio::task::AbortHandle>>>,
    /// Present only in the instance that runs rules and sends alerts.
    telegram: Option<outlook_notify::TelegramClient>,
    mcp: mcp::McpState,
}

impl BackendHandle {
    pub fn new(
        rt: Arc<tokio::runtime::Runtime>,
        store: Store,
        tokens: TokenManager,
        scheduler: MailScheduler,
        native_notifications: NativeNotifications,
        replies: ReplyController,
    ) -> Self {
        let _ = store.recover_interrupted_logins(now_epoch_ms());
        let (ui_tx, ui_rx) = mpsc::unbounded_channel();
        let mut sched_rx = scheduler.subscribe();
        let tx_clone = ui_tx.clone();
        let notification_store = store.clone();
        rt.spawn(async move {
            let mut policy = NotificationPolicy::default();
            let mut notify = |notices: &[NewMessageNotice]| {
                if !notices.is_empty() && let Ok(settings) = notification_store.load_settings() {
                    native_notifications.check(notices, &settings, &mut policy);
                }
            };
            // Coalesce per-account check notifications so large batches (10,000+ accounts)
            // never trigger quadratic full-table reloads on the UI thread.
            let mut flush_tick = tokio::time::interval(Duration::from_millis(400));
            flush_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut dirty_accounts = false;
            let mut pending_progress: Option<(usize, usize, usize)> = None;

            loop {
                tokio::select! {
                    _ = flush_tick.tick() => {
                        if let Some((active, limit, in_flight)) = pending_progress.take() {
                            let _ = tx_clone.send(UiNotification::Progress {
                                active,
                                limit,
                                in_flight,
                            });
                        }
                        if dirty_accounts {
                            dirty_accounts = false;
                            let _ = tx_clone.send(UiNotification::AccountsChanged);
                        }
                    }
                    evt = sched_rx.recv() => {
                        match evt {
                            Ok(SchedulerEvent::Progress {
                                active,
                                limit,
                                in_flight_accounts,
                            }) => {
                                if active == 0 && in_flight_accounts == 0 {
                                    pending_progress = None;
                                    let _ = tx_clone.send(UiNotification::Progress {
                                        active,
                                        limit,
                                        in_flight: in_flight_accounts,
                                    });
                                } else {
                                    pending_progress = Some((active, limit, in_flight_accounts));
                                }
                            }
                            Ok(SchedulerEvent::AccountChecked(summary)) => {
                                notify(&summary.new_message_notices);
                                dirty_accounts = true;
                            }
                            Ok(SchedulerEvent::FolderSynced(notices)) => {
                                notify(&notices);
                                dirty_accounts = true;
                            }
                            Ok(SchedulerEvent::BatchAccountChecked) => {
                                dirty_accounts = true;
                            }
                            Ok(SchedulerEvent::BatchFinished {
                                ok,
                                failed,
                                new_messages,
                                new_otps,
                                notices,
                            }) => {
                                notify(&notices);
                                dirty_accounts = false;
                                if let Some((active, limit, in_flight)) = pending_progress.take() {
                                    let _ = tx_clone.send(UiNotification::Progress {
                                        active,
                                        limit,
                                        in_flight,
                                    });
                                }
                                let _ = tx_clone.send(UiNotification::AccountsChanged);
                                let otp_note = if new_otps.is_empty() {
                                    String::new()
                                } else {
                                    format!(" | OTP: {}", new_otps.join(", "))
                                };
                                let _ = tx_clone.send(UiNotification::ToastSuccess(format!(
                                    "Check finished: {ok} OK, {failed} failed, {new_messages} new{otp_note}"
                                )));
                            }
                            Ok(SchedulerEvent::KeepaliveFinished { .. }) => {
                                dirty_accounts = false;
                                let _ = tx_clone.send(UiNotification::AccountsChanged);
                            }
                            Err(broadcast::error::RecvError::Lagged(_)) => {
                                dirty_accounts = true;
                            }
                            Err(broadcast::error::RecvError::Closed) => break,
                        }
                    }
                }
            }
        });

        Self {
            rt,
            store,
            tokens,
            scheduler,
            native_notifications,
            replies,
            ui_tx,
            ui_rx: Arc::new(Mutex::new(Some(ui_rx))),
            login_registry: ActiveLoginRegistry::default(),
            in_flight_body: Arc::new(Mutex::new(None)),
            telegram: None,
            mcp: Default::default(),
        }
    }

    pub fn take_receiver(&self) -> Option<mpsc::UnboundedReceiver<UiNotification>> {
        self.ui_rx.lock().expect("ui_rx mutex poisoned").take()
    }

    pub fn vault_label(&self) -> &'static str {
        self.store.vault_label()
    }

    pub fn list_accounts(&self) -> Vec<Account> {
        self.store.list_accounts().unwrap_or_default()
    }

    pub fn list_folders(&self, account_id: i64) -> Vec<Folder> {
        self.store.list_folders(account_id).unwrap_or_default()
    }

    pub fn mailbox_page(
        &self,
        (account, folder, otp): crate::mailbox_window::Scope,
        before: Option<(i64, i64)>,
        limit: usize,
    ) -> Result<(Vec<MessageSummary>, bool), outlook_store::StoreError> {
        let mut rows = self.store.list_message_page(
            account,
            folder,
            otp,
            account.is_none(),
            before,
            limit + 1,
        )?;
        let (count, more) = if limit <= 100 {
            outlook_core::pagination::window(rows.len(), limit)
        } else {
            (rows.len().min(limit), rows.len() > limit)
        };
        rows.truncate(count);
        Ok((rows, more))
    }

    pub fn history_complete(&self, account: i64, folder: i64) -> bool {
        self.scheduler.engine().history_complete(account, folder)
    }

    pub fn trigger_load_older(&self, account: i64, folder: i64, restart: bool) {
        let sched = self.scheduler.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let result = sched.load_older(account, folder, restart).await;
            let _ = tx.send(UiNotification::HistoryLoaded {
                account,
                folder,
                result,
            });
        });
    }

    pub fn get_message_detail(&self, message_id: i64) -> Option<MessageDetail> {
        self.store.get_message_detail(message_id).ok().flatten()
    }

    pub fn search_local(
        &self,
        query: &SearchQuery,
        hits: Vec<MessageSummary>,
    ) -> Result<Vec<MessageSummary>, outlook_store::StoreError> {
        let mut rows = self.store.search_messages_fts(query)?;
        if hits.is_empty() {
            return Ok(rows);
        }
        let mut seen: std::collections::HashSet<_> = rows.iter().map(|m| m.id).collect();
        let ids: Vec<_> = hits
            .iter()
            .filter(|h| !seen.contains(&h.id))
            .map(|h| h.id)
            .collect();
        let allowed = self.store.filter_message_ids_matching_query(&ids, query)?;
        rows.extend(
            hits.into_iter()
                .filter(|m| allowed.contains(&m.id) && seen.insert(m.id)),
        );
        rows.sort_by_key(|m| std::cmp::Reverse((m.received_at, m.id)));
        Ok(rows)
    }

    pub fn suggest_contacts(
        &self,
        role: ContactRole,
        prefix: &str,
        limit: usize,
    ) -> Vec<ContactSuggestion> {
        self.store
            .suggest_contacts(role, prefix, limit)
            .unwrap_or_default()
    }

    pub fn suggest_folder_names(
        &self,
        account_id: Option<i64>,
        prefix: &str,
        limit: usize,
    ) -> Vec<String> {
        self.store
            .suggest_folder_names(account_id, prefix, limit)
            .unwrap_or_default()
    }

    pub fn record_recent_search(&self, query: &str) {
        let _ = self.store.record_recent_search(query, now_epoch_ms());
    }

    pub fn list_recent_searches(&self, prefix: &str, limit: usize) -> Vec<RecentSearch> {
        self.store
            .list_recent_searches(prefix, limit)
            .unwrap_or_default()
    }

    pub fn clear_recent_searches(&self) {
        let _ = self.store.clear_recent_searches();
    }

    pub fn record_palette_recent(&self, item_key: &str) {
        let _ = self.store.record_palette_recent(item_key, now_epoch_ms());
    }

    pub fn list_palette_recents(&self, limit: usize) -> Vec<PaletteRecent> {
        self.store.list_palette_recents(limit).unwrap_or_default()
    }

    pub fn load_settings(&self) -> AppSettings {
        self.store.load_settings().unwrap_or_default()
    }

    pub fn save_settings(&self, settings: &AppSettings) {
        let clamped = settings.clone().clamped();
        let _ = self.store.save_settings(&clamped);
        self.scheduler
            .set_max_concurrent_threads(clamped.max_concurrent_threads);
    }

    pub fn authorize_notifications(&self) {
        self.native_notifications.authorize();
    }

    pub fn authorize_reply_notifications(&self) {
        let tx = self.ui_tx.clone();
        self.native_notifications.authorize_replies(move |result| {
            if let Err(message) = result {
                let _ = tx.send(UiNotification::ToastError(message.into()));
            }
        });
    }

    pub fn send_test_notification(&self, sound: bool) {
        let tx = self.ui_tx.clone();
        self.native_notifications.send_test(sound, move |result| {
            let _ = tx.send(match result {
                Ok(()) => {
                    UiNotification::ToastSuccess("Test notification submitted to the OS".into())
                }
                Err(message) => UiNotification::ToastError(message.into()),
            });
        });
    }

    pub fn import_accounts(
        &self,
        accounts: &[ParsedImportAccount],
        replace_existing: bool,
    ) -> Result<ImportSummary, String> {
        self.store
            .import_accounts(accounts, replace_existing, now_epoch_ms())
            .map_err(|e| e.to_string())
    }

    pub fn add_single_account_for_login(&self, email: &str) -> Result<Account, String> {
        let parsed = parse_import_text(email, ImportParseOptions::default());
        if let Some(err) = parsed.errors.first() {
            return Err(err.reason.clone());
        }
        let Some(first) = parsed.accounts.first() else {
            return Err("Enter a valid Outlook/Hotmail email address".into());
        };
        let _ = self
            .store
            .import_accounts(&parsed.accounts, false, now_epoch_ms())
            .map_err(|e| e.to_string())?;
        self.store
            .get_account_by_email(&first.email)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Account could not be loaded".to_owned())
    }

    pub fn delete_accounts(&self, account_ids: &[i64]) {
        for &id in account_ids {
            self.cancel_login(id);
            let _ = self.store.delete_account(id);
        }
        let _ = self.ui_tx.send(UiNotification::AccountsChanged);
    }

    pub fn sign_out_account(&self, account_id: i64) {
        self.cancel_login(account_id);
        let _ = self.store.clear_account_tokens(account_id, now_epoch_ms());
        let _ = self.ui_tx.send(UiNotification::AccountsChanged);
    }

    pub fn sign_out_accounts(&self, account_ids: &[i64]) {
        let now = now_epoch_ms();
        for &id in account_ids {
            self.cancel_login(id);
            let _ = self.store.clear_account_tokens(id, now);
        }
        let _ = self.ui_tx.send(UiNotification::AccountsChanged);
    }

    pub fn trigger_check_accounts(&self, account_ids: Vec<i64>) {
        let sched = self.scheduler.clone();
        self.rt.spawn(async move {
            let _ = sched.check_accounts(account_ids).await;
        });
    }

    pub fn get_stored_password(&self, account_id: i64) -> Option<SecretString> {
        self.store.get_stored_password(account_id).ok().flatten()
    }

    pub fn export_accounts_csv(&self) -> Result<String, String> {
        self.store
            .export_accounts_csv_redacted()
            .map_err(|e| e.to_string())
    }

    pub fn export_diagnostics(&self) -> Result<String, String> {
        self.store
            .export_diagnostics_redacted()
            .map_err(|e| e.to_string())
    }

    pub fn trigger_check_all(&self) {
        let sched = self.scheduler.clone();
        self.rt.spawn(async move {
            let _ = sched.check_all_accounts(true, now_epoch_ms()).await;
        });
    }

    pub fn trigger_check_account(&self, account_id: i64) {
        let sched = self.scheduler.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            if let Some(summary) = sched.check_account(account_id, now_epoch_ms()).await {
                if summary.ok {
                    let _ = tx.send(UiNotification::ToastSuccess(format!(
                        "{}: {} fetched, {} new",
                        summary.email, summary.fetched, summary.new_messages
                    )));
                } else {
                    let _ = tx.send(UiNotification::ToastError(format!(
                        "{}: {}",
                        summary.email,
                        summary
                            .error_message
                            .unwrap_or_else(|| "Check failed".into())
                    )));
                }
            }
        });
    }

    pub fn trigger_sync_folder(&self, account_id: i64, folder_id: i64) {
        let sched = self.scheduler.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            match sched.sync_folder(account_id, folder_id).await {
                Ok(_) => {
                    let _ = tx.send(UiNotification::AccountsChanged);
                }
                Err(err) => {
                    let _ = tx.send(UiNotification::ToastError(format!(
                        "Failed to sync folder: {err}"
                    )));
                }
            }
        });
    }

    pub fn trigger_load_message_body(&self, message_id: i64, allow_remote_images: bool) {
        let handle = self.spawn_body_load(
            message_id,
            allow_remote_images,
            UiNotification::MessageBodyFailed(message_id),
        );
        let mut slot = self.in_flight_body.lock().expect("in_flight_body poisoned");
        if let Some(prev) = slot.replace(handle) {
            prev.abort();
        }
    }

    /// A rule test must not cancel the reader's download or report errors there.
    pub fn trigger_rule_body(&self, message_id: i64, request: u64) {
        self.spawn_body_load(
            message_id,
            false,
            UiNotification::RuleBodyFailed {
                message_id,
                request,
            },
        );
    }

    fn spawn_body_load(
        &self,
        message_id: i64,
        allow_remote_images: bool,
        failure: UiNotification,
    ) -> tokio::task::AbortHandle {
        let sched = self.scheduler.clone();
        let tx = self.ui_tx.clone();
        let handle = self.rt.spawn(async move {
            match sched
                .load_message_body(message_id, allow_remote_images)
                .await
            {
                Ok(detail) => {
                    let _ = tx.send(UiNotification::MessageDetailLoaded(Box::new(detail)));
                }
                Err(_) => {
                    let _ = tx.send(failure);
                }
            }
        });
        handle.abort_handle()
    }

    pub fn trigger_server_search(
        &self,
        generation: u64,
        raw_query: String,
        server_query: String,
        account_id: Option<i64>,
    ) {
        let sched = self.scheduler.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let outcome = sched
                .search_server(&server_query, account_id, 25, now_epoch_ms())
                .await;
            let _ = tx.send(UiNotification::ServerSearchCompleted {
                generation,
                query: raw_query,
                results: outcome.hits,
                targeted_accounts: outcome.targeted_accounts,
                failed_accounts: outcome.failed_accounts,
                first_error: outcome.first_error,
            });
        });
    }

    pub fn cancel_login(&self, account_id: i64) {
        if !self.login_registry.cancel(account_id)
            && self
                .store
                .cancel_persisted_login(account_id, now_epoch_ms())
                .unwrap_or(false)
        {
            let _ = self.ui_tx.send(UiNotification::AccountsChanged);
        }
    }

    pub fn replies(&self) -> &ReplyController {
        &self.replies
    }

    pub fn prepare_reply(&self, message_id: i64, mode: ReplyMode) {
        let replies = self.replies.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let result = replies.prepare(message_id, mode).await.map(|row| row.id);
            let _ = tx.send(UiNotification::ReplyPrepared { message_id, result });
        });
    }

    pub fn run_reply(&self, action: SendAction, outgoing_id: i64, revision: i64) {
        let replies = self.replies.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let result = replies.run(action, outgoing_id, revision).await;
            let _ = tx.send(UiNotification::ReplyFinished {
                outgoing_id,
                result,
            });
        });
    }

    pub fn start_browser_login(&self, account_id: i64) {
        self.start_browser_login_with(account_id, LoginOptions::default());
    }

    pub fn start_browser_login_with(&self, account_id: i64, options: LoginOptions) {
        let Some(acct) = self.store.get_account(account_id).ok().flatten() else {
            return;
        };
        let settings = self.load_settings();
        let protocol = options.protocol.unwrap_or(match acct.protocol {
            ProtocolKind::Auto => settings.default_interactive_protocol,
            other => other,
        });
        let (generation, phase_cancel_rx, mut finalize_cancel_rx) =
            self.login_registry.start(account_id);

        let before = snapshot_of(&acct);
        let logging_in = apply_transition(
            &before,
            AccountEvent::StartInteractiveLogin,
            now_epoch_ms(),
            0,
        );
        let _ = self
            .store
            .update_account_state(account_id, &logging_in.next, now_epoch_ms());
        let _ = self.ui_tx.send(UiNotification::AccountsChanged);

        let store = self.store.clone();
        let tokens = self.tokens.clone();
        let backends = self.scheduler.engine().backends().clone();
        let tx = self.ui_tx.clone();
        let registry = self.login_registry.clone();

        self.rt.spawn(async move {
            let (client_id, persist) = login_client_id(&acct.client_id, options.client);
            let session = match LoopbackLoginSession::start(
                tokens.endpoints(),
                &client_id,
                protocol,
                Some(&acct.email),
            )
            .await
            {
                Ok(s) => s,
                Err(e) => {
                    finish_interactive_login(
                        &mut LoginFinalizeCtx {
                            store: &store,
                            backends: &backends,
                            tx: &tx,
                            registry: &registry,
                            generation,
                            cancel_rx: &mut finalize_cancel_rx,
                            account_id,
                            email: &acct.email,
                            current_logging_in: &logging_in.next,
                            requested_protocol: protocol,
                            persist_client_id: persist,
                        },
                        Err(e),
                    )
                    .await;
                    return;
                }
            };

            let url = session.authorize_url.clone();
            open_url_in_browser(&url);
            let _ = tx.send(UiNotification::BrowserLoginStarted {
                account_id,
                email: acct.email.clone(),
                authorize_url: url,
            });

            let result = session
                .complete(
                    tokens.http_client(),
                    Duration::from_secs(300),
                    phase_cancel_rx,
                )
                .await;

            finish_interactive_login(
                &mut LoginFinalizeCtx {
                    store: &store,
                    backends: &backends,
                    tx: &tx,
                    registry: &registry,
                    generation,
                    cancel_rx: &mut finalize_cancel_rx,
                    account_id,
                    email: &acct.email,
                    current_logging_in: &logging_in.next,
                    requested_protocol: protocol,
                    persist_client_id: persist,
                },
                result,
            )
            .await;
        });
    }

    pub fn start_device_code_login(&self, account_id: i64) {
        let Some(acct) = self.store.get_account(account_id).ok().flatten() else {
            return;
        };
        let settings = self.load_settings();
        let protocol = match acct.protocol {
            ProtocolKind::Auto => settings.default_interactive_protocol,
            other => other,
        };
        let (generation, phase_cancel_rx, mut finalize_cancel_rx) =
            self.login_registry.start(account_id);

        let before = snapshot_of(&acct);
        let logging_in = apply_transition(
            &before,
            AccountEvent::StartInteractiveLogin,
            now_epoch_ms(),
            0,
        );
        let _ = self
            .store
            .update_account_state(account_id, &logging_in.next, now_epoch_ms());
        let _ = self.ui_tx.send(UiNotification::AccountsChanged);

        let store = self.store.clone();
        let tokens = self.tokens.clone();
        let backends = self.scheduler.engine().backends().clone();
        let tx = self.ui_tx.clone();
        let registry = self.login_registry.clone();

        self.rt.spawn(async move {
            let client_id = if acct.client_id.is_empty() {
                THUNDERBIRD_CLIENT_ID.to_owned()
            } else {
                acct.client_id.clone()
            };
            let challenge = match start_device_code(
                tokens.http_client(),
                tokens.endpoints(),
                &client_id,
                protocol,
            )
            .await
            {
                Ok(c) => c,
                Err(e) => {
                    finish_interactive_login(
                        &mut LoginFinalizeCtx {
                            store: &store,
                            backends: &backends,
                            tx: &tx,
                            registry: &registry,
                            generation,
                            cancel_rx: &mut finalize_cancel_rx,
                            account_id,
                            email: &acct.email,
                            current_logging_in: &logging_in.next,
                            requested_protocol: protocol,
                            persist_client_id: None,
                        },
                        Err(e),
                    )
                    .await;
                    return;
                }
            };

            let _ = tx.send(UiNotification::DeviceCodeStarted {
                account_id,
                email: acct.email.clone(),
                challenge: challenge.clone(),
            });

            let result = poll_device_code_until_complete(
                tokens.http_client(),
                tokens.endpoints(),
                &client_id,
                &challenge,
                phase_cancel_rx,
            )
            .await;

            finish_interactive_login(
                &mut LoginFinalizeCtx {
                    store: &store,
                    backends: &backends,
                    tx: &tx,
                    registry: &registry,
                    generation,
                    cancel_rx: &mut finalize_cancel_rx,
                    account_id,
                    email: &acct.email,
                    current_logging_in: &logging_in.next,
                    requested_protocol: protocol,
                    persist_client_id: None,
                },
                result,
            )
            .await;
        });
    }
}

fn snapshot_of(a: &Account) -> AccountStateSnapshot {
    AccountStateSnapshot {
        status: a.status,
        previous_status: a.status,
        has_refresh_token: a.has_refresh_token,
        consecutive_errors: a.consecutive_errors,
        next_retry_at: a.next_retry_at,
        last_error_code: a.last_error_code.clone(),
        last_error_message: a.last_error_message.clone(),
    }
}

pub fn open_url_in_browser(url: &str) {
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return;
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(url).spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", url])
            .spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
}

#[cfg(test)]
mod login_client_tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn an_unfamiliar_client_is_kept_unless_the_default_is_chosen() {
        let (used, saved) = login_client_id("custom", LoginClient::Stored);
        assert_eq!((used.as_str(), saved), ("custom", None));
        let (used, saved) = login_client_id("custom", LoginClient::Default);
        assert_eq!(used, THUNDERBIRD_CLIENT_ID);
        assert_eq!(saved, Some(THUNDERBIRD_CLIENT_ID));
        assert_eq!(login_client_id("", LoginClient::Stored).1, None);
    }
}
