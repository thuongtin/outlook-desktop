use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use outlook_core::{
    Account, AccountStateSnapshot, CheckSummary, NewMessageNotice, is_auto_poll_eligible,
};
use outlook_store::Store;
use tokio::sync::{broadcast, watch};

use crate::limiter::ConcurrencyLimiter;
use crate::sync::AccountSyncEngine;
use crate::sync::history::FolderRequest;

const KEEPALIVE_STALE_MS: i64 = 24 * 60 * 60 * 1000;
// Enough for 500 cached rows at the default sync_top, with a hard stop
// even when a server keeps returning duplicates behind fresh cursors.
const MAX_REPLAY_PAGES: usize = 32;

#[derive(Debug, Clone)]
pub enum SchedulerEvent {
    Progress {
        active: usize,
        limit: usize,
        in_flight_accounts: usize,
    },
    AccountChecked(CheckSummary),
    FolderSynced(Vec<NewMessageNotice>),
    BatchAccountChecked,
    BatchFinished {
        ok: usize,
        failed: usize,
        new_messages: usize,
        new_otps: Vec<String>,
        notices: Vec<NewMessageNotice>,
    },
    KeepaliveFinished {
        refreshed: usize,
        failed: usize,
    },
}

#[derive(Debug, Clone, Default)]
pub struct ServerSearchOutcome {
    pub hits: Vec<outlook_core::MessageSummary>,
    pub targeted_accounts: usize,
    pub failed_accounts: usize,
    pub first_error: Option<String>,
}

pub type ClockFn = Arc<dyn Fn() -> i64 + Send + Sync>;

#[derive(Clone)]
pub struct MailScheduler {
    store: Store,
    engine: Arc<AccountSyncEngine>,
    limiter: Arc<ConcurrencyLimiter>,
    in_flight: Arc<Mutex<HashSet<i64>>>,
    keepalive_running: Arc<AtomicBool>,
    events: broadcast::Sender<SchedulerEvent>,
    clock: ClockFn,
}

impl MailScheduler {
    pub fn new(store: Store, engine: Arc<AccountSyncEngine>, initial_max_threads: usize) -> Self {
        Self::with_clock(store, engine, initial_max_threads, Arc::new(now_epoch_ms))
    }

    pub fn with_clock(
        store: Store,
        engine: Arc<AccountSyncEngine>,
        initial_max_threads: usize,
        clock: ClockFn,
    ) -> Self {
        let (events, _) = broadcast::channel(512);
        Self {
            store,
            engine,
            limiter: ConcurrencyLimiter::new(initial_max_threads),
            in_flight: Arc::new(Mutex::new(HashSet::new())),
            keepalive_running: Arc::new(AtomicBool::new(false)),
            events,
            clock,
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<SchedulerEvent> {
        self.events.subscribe()
    }

    pub fn limiter(&self) -> &Arc<ConcurrencyLimiter> {
        &self.limiter
    }

    pub fn engine(&self) -> &Arc<AccountSyncEngine> {
        &self.engine
    }

    pub fn set_max_concurrent_threads(&self, limit: usize) -> usize {
        let applied = self.limiter.set_limit(limit);
        self.emit_progress();
        applied
    }

    pub fn active_threads(&self) -> usize {
        self.limiter.active()
    }

    pub fn max_threads(&self) -> usize {
        self.limiter.limit()
    }

    /// Checks a single account immediately (deduplicated if already in flight).
    pub async fn check_account(
        &self,
        account_id: i64,
        _requested_at_ms: i64,
    ) -> Option<CheckSummary> {
        if !self.try_claim_account(account_id) {
            return None;
        }
        let top = self.store.load_settings().map(|s| s.sync_top).unwrap_or(25);
        let permit = self.limiter.acquire().await;
        self.emit_progress();

        // Refresh timestamp AFTER acquiring the concurrency permit so token expiry and
        // backoff/Retry-After deadlines reflect actual execution time rather than queue wait.
        let exec_now_ms = (self.clock)();
        let summary = self.engine.sync_account(account_id, top, exec_now_ms).await;

        drop(permit);
        self.release_account(account_id);
        let _ = self
            .events
            .send(SchedulerEvent::AccountChecked(summary.clone()));
        self.emit_progress();
        Some(summary)
    }

    /// Checks all eligible accounts bounded by `max_concurrent_threads`.
    /// When `manual == true`, retries `RateLimited` and `Error` accounts immediately too,
    /// while still skipping accounts with no refresh token (`NotLoggedIn`, `LoggingIn`).
    pub async fn check_all_accounts(&self, manual: bool, now_ms: i64) -> Vec<CheckSummary> {
        let Ok(accounts) = self.store.list_accounts() else {
            return Vec::new();
        };
        let selected: Vec<i64> = accounts
            .into_iter()
            .filter(|a| {
                if manual {
                    a.enabled && a.has_refresh_token
                } else {
                    is_auto_poll_eligible(&snapshot_of(a), a.enabled, now_ms)
                }
            })
            .map(|account| account.id)
            .collect();
        self.check_accounts(selected).await
    }

    pub async fn check_accounts(&self, selected: Vec<i64>) -> Vec<CheckSummary> {
        let top = self.store.load_settings().map(|s| s.sync_top).unwrap_or(25);
        let mut handles = Vec::with_capacity(selected.len());
        let mut unique = HashSet::new();
        for account_id in selected.into_iter().filter(|id| unique.insert(*id)) {
            let sched = self.clone();
            handles.push(tokio::spawn(async move {
                if !sched.try_claim_account(account_id) {
                    return None;
                }
                let permit = sched.limiter.acquire().await;
                sched.emit_progress();
                // Obtain a fresh timestamp once this account actually starts executing.
                let exec_now_ms = (sched.clock)();
                let summary = sched
                    .engine
                    .sync_account(account_id, top, exec_now_ms)
                    .await;
                drop(permit);
                sched.release_account(account_id);
                let _ = sched.events.send(SchedulerEvent::BatchAccountChecked);
                sched.emit_progress();
                Some(summary)
            }));
        }

        let mut results = Vec::new();
        for h in handles {
            if let Ok(Some(summary)) = h.await {
                results.push(summary);
            }
        }

        let ok = results.iter().filter(|r| r.ok).count();
        let failed = results.len() - ok;
        let new_messages: usize = results.iter().map(|r| r.new_messages).sum();
        let mut new_otps = Vec::new();
        for r in &results {
            for otp in &r.new_otp_codes {
                if !new_otps.contains(otp) {
                    new_otps.push(otp.clone());
                }
            }
        }
        let _ = self.events.send(SchedulerEvent::BatchFinished {
            ok,
            failed,
            new_messages,
            new_otps,
            notices: results
                .iter()
                .flat_map(|r| r.new_message_notices.iter().cloned())
                .collect(),
        });
        results
    }

    /// Runs bounded server search across one or all eligible accounts, preserving failure counts.
    pub async fn search_server(
        &self,
        query: &str,
        account_id: Option<i64>,
        top: usize,
        _requested_at_ms: i64,
    ) -> ServerSearchOutcome {
        let Ok(accounts) = self.store.list_accounts() else {
            return ServerSearchOutcome {
                hits: Vec::new(),
                targeted_accounts: 0,
                failed_accounts: 1,
                first_error: Some("Failed to read accounts from local store".into()),
            };
        };
        let targets: Vec<i64> = accounts
            .into_iter()
            .filter(|a| {
                a.has_refresh_token && a.enabled && account_id.is_none_or(|wanted| a.id == wanted)
            })
            .map(|a| a.id)
            .collect();
        let targeted_accounts = targets.len();

        let mut handles = Vec::with_capacity(targeted_accounts);
        for aid in targets {
            let sched = self.clone();
            let q = query.to_owned();
            handles.push(tokio::spawn(async move {
                let _permit = sched.limiter.acquire().await;
                sched.emit_progress();
                let exec_now_ms = (sched.clock)();
                let res = sched
                    .engine
                    .search_account_server(aid, &q, top, exec_now_ms)
                    .await;
                sched.emit_progress();
                res
            }));
        }

        let mut merged = Vec::new();
        let mut failed_accounts = 0usize;
        let mut first_error = None;
        for h in handles {
            match h.await {
                Ok(Ok(mut items)) => merged.append(&mut items),
                Ok(Err(err)) => {
                    failed_accounts += 1;
                    if first_error.is_none() {
                        first_error = Some(err);
                    }
                }
                Err(join_err) => {
                    failed_accounts += 1;
                    if first_error.is_none() {
                        first_error = Some(join_err.to_string());
                    }
                }
            }
        }
        merged.sort_by_key(|a| std::cmp::Reverse(a.received_at));
        merged.dedup_by_key(|m| m.id);
        ServerSearchOutcome {
            hits: merged,
            targeted_accounts,
            failed_accounts,
            first_error,
        }
    }

    /// Downloads and caches a single message body under the shared concurrency limiter.
    pub async fn load_message_body(
        &self,
        message_id: i64,
        allow_remote_images: bool,
    ) -> Result<outlook_core::MessageDetail, String> {
        let permit = self.limiter.acquire().await;
        self.emit_progress();
        let exec_now_ms = (self.clock)();
        let res = self
            .engine
            .load_message_body(message_id, allow_remote_images, exec_now_ms)
            .await;
        drop(permit);
        self.emit_progress();
        res
    }

    pub async fn load_older(
        &self,
        account_id: i64,
        folder_id: i64,
        restart: bool,
    ) -> Result<usize, String> {
        let request = if restart {
            FolderRequest::Restart
        } else {
            FolderRequest::Older
        };
        self.fetch_folder(account_id, folder_id, request).await
    }

    /// Refresh only the selected folder's head.
    pub async fn sync_folder(&self, account_id: i64, folder_id: i64) -> Result<usize, String> {
        self.fetch_folder(account_id, folder_id, FolderRequest::Refresh)
            .await
    }

    async fn fetch_folder(
        &self,
        account_id: i64,
        folder_id: i64,
        request: FolderRequest,
    ) -> Result<usize, String> {
        let top = self.store.load_settings().map(|s| s.sync_top).unwrap_or(25);
        for _ in 0..MAX_REPLAY_PAGES {
            let permit = self.limiter.acquire().await;
            self.emit_progress();
            let result = self
                .engine
                .folder_page(account_id, folder_id, top, (self.clock)(), request)
                .await;
            drop(permit);
            self.emit_progress();
            let page = result.inspect_err(|_| {
                let _ = self.events.send(SchedulerEvent::FolderSynced(Vec::new()));
            })?;
            if request != FolderRequest::Older || !page.replay {
                let _ = self.events.send(SchedulerEvent::FolderSynced(page.notices));
                return Ok(page.inserted);
            }
        }
        Ok(0)
    }

    /// Daily keep-alive refresh for OK accounts whose last refresh is older than 24h,
    /// running concurrently under the shared concurrency limiter.
    pub async fn run_keepalive(&self, now_ms: i64) -> usize {
        let Ok(accounts) = self.store.list_accounts() else {
            return 0;
        };
        let stale_before = now_ms - KEEPALIVE_STALE_MS;
        let targets: Vec<i64> = accounts
            .into_iter()
            .filter(|a| {
                a.enabled
                    && a.has_refresh_token
                    && a.status == outlook_core::AccountStatus::Ok
                    && a.last_refresh_at.is_none_or(|ts| ts < stale_before)
            })
            .map(|a| a.id)
            .collect();

        let mut handles = Vec::with_capacity(targets.len());
        for aid in targets {
            let sched = self.clone();
            handles.push(tokio::spawn(async move {
                let _permit = sched.limiter.acquire().await;
                sched.emit_progress();
                let exec_now_ms = (sched.clock)();
                let ok = sched
                    .engine
                    .tokens()
                    .get_valid_access_token(aid, exec_now_ms, true)
                    .await
                    .is_ok();
                sched.emit_progress();
                ok
            }));
        }
        let mut refreshed = 0usize;
        let mut failed = 0usize;
        for h in handles {
            match h.await {
                Ok(true) => refreshed += 1,
                _ => failed += 1,
            }
        }
        if refreshed > 0 || failed > 0 {
            let _ = self
                .events
                .send(SchedulerEvent::KeepaliveFinished { refreshed, failed });
        }
        refreshed
    }

    /// Spawns the periodic background loop reading settings dynamically on every wake-up.
    /// Keep-alive batches run in an independent task so they never block periodic checks.
    pub fn spawn_periodic_loop(
        &self,
        mut shutdown_rx: watch::Receiver<bool>,
    ) -> tokio::task::JoinHandle<()> {
        let sched = self.clone();
        tokio::spawn(async move {
            let mut last_check_ms = now_epoch_ms();
            let mut last_keepalive_ms = 0i64;
            loop {
                tokio::select! {
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    _ = tokio::time::sleep(Duration::from_secs(15)) => {}
                }
                if *shutdown_rx.borrow() {
                    break;
                }
                let settings = sched.store.load_settings().unwrap_or_default();
                sched.set_max_concurrent_threads(settings.max_concurrent_threads);
                let now = now_epoch_ms();

                if settings.check_interval_minutes > 0 {
                    let interval_ms = i64::from(settings.check_interval_minutes) * 60_000;
                    if now - last_check_ms >= interval_ms {
                        last_check_ms = now;
                        let _ = sched.check_all_accounts(false, now).await;
                    }
                }
                if settings.daily_keepalive_enabled
                    && now - last_keepalive_ms >= 3_600_000
                    && sched
                        .keepalive_running
                        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                        .is_ok()
                {
                    last_keepalive_ms = now;
                    let ka_sched = sched.clone();
                    tokio::spawn(async move {
                        let _ = ka_sched.run_keepalive(now).await;
                        ka_sched.keepalive_running.store(false, Ordering::SeqCst);
                    });
                }
            }
        })
    }

    fn try_claim_account(&self, account_id: i64) -> bool {
        self.in_flight
            .lock()
            .expect("in_flight mutex poisoned")
            .insert(account_id)
    }

    fn release_account(&self, account_id: i64) {
        self.in_flight
            .lock()
            .expect("in_flight mutex poisoned")
            .remove(&account_id);
    }

    fn emit_progress(&self) {
        let in_flight_accounts = self
            .in_flight
            .lock()
            .expect("in_flight mutex poisoned")
            .len();
        let _ = self.events.send(SchedulerEvent::Progress {
            active: self.limiter.active(),
            limit: self.limiter.limit(),
            in_flight_accounts,
        });
    }
}

pub fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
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

#[cfg(test)]
#[path = "scheduler_tests.rs"]
mod tests;
