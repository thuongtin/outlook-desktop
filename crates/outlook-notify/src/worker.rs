//! Sends the outbox to Telegram, one message at a time.
//!
//! Only the process holding the instance lock may run this.

use std::sync::Arc;
use std::time::Duration;

use outlook_core::SecretString;
use outlook_store::{ClaimedNotification, Store, StoreError};
use tokio::sync::watch;
use tracing::warn;

use crate::format::without_excerpt;
use crate::telegram::{TelegramClient, TelegramOutcome};

const MINUTE_MS: i64 = 60_000;
/// Telegram limits a chat to about 20 messages a minute in groups.
const SEND_GAP: Duration = Duration::from_secs(3);
const IDLE_WAIT: Duration = Duration::from_secs(5);
/// A rate-limited notification this old is no longer news.
const RATE_LIMIT_MAX_AGE_MS: i64 = 24 * 60 * MINUTE_MS;
const RETRY_DELAYS_MS: [i64; 5] = [
    10_000,
    MINUTE_MS,
    5 * MINUTE_MS,
    15 * MINUTE_MS,
    60 * MINUTE_MS,
];

/// What one pass of the worker did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Nothing to send, or Telegram is not set up or not accepting.
    Idle,
    /// A request was made.
    Attempted,
}

#[derive(Clone)]
pub struct NotifyWorker {
    store: Store,
    client: TelegramClient,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
}

impl NotifyWorker {
    pub fn new(
        store: Store,
        client: TelegramClient,
        clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Self {
        Self {
            store,
            client,
            clock,
        }
    }

    /// Marks what a closed app left half sent. Call once, before the first send.
    pub fn recover(&self) -> Result<usize, StoreError> {
        self.store.recover_sending_notifications((self.clock)())
    }

    /// Sends at most one due notification.
    pub async fn send_next(&self) -> Result<Step, StoreError> {
        if (self.clock)() < self.store.telegram_paused_until()? || !self.store.telegram_ready()? {
            return Ok(Step::Idle);
        }
        let Some(token) = self.store.telegram_token()? else {
            return Ok(Step::Idle);
        };
        let config = self.store.load_telegram_config()?;
        let Some(entry) = self.store.claim_notification((self.clock)())? else {
            return Ok(Step::Idle);
        };
        // The switch also covers messages queued while it was on.
        let text = if config.include_excerpt {
            entry.payload_text.as_str()
        } else {
            without_excerpt(&entry.payload_text)
        };
        let outcome = self.deliver(&token, config.chat_id.trim(), text).await?;
        self.record(&token, &entry, outcome)?;
        Ok(Step::Attempted)
    }

    /// Sends, following one move of the group to a new chat id.
    async fn deliver(
        &self,
        token: &SecretString,
        chat_id: &str,
        text: &str,
    ) -> Result<TelegramOutcome, StoreError> {
        let old_chat_id = chat_id;
        let first = self.client.send_message(token, old_chat_id, text).await;
        let TelegramOutcome::Migrated { chat_id } = first else {
            return Ok(first);
        };
        let chat_id = chat_id.to_string();
        let mut config = self.store.load_telegram_config()?;
        // The user may have saved another destination while this was in flight.
        if config.chat_id.trim() == old_chat_id {
            config.chat_id.clone_from(&chat_id);
            self.store.save_telegram_config(&config)?;
        }
        Ok(
            match self.client.send_message(token, &chat_id, text).await {
                TelegramOutcome::Migrated { .. } => TelegramOutcome::Rejected {
                    code: "chat_moved_twice".into(),
                },
                other => other,
            },
        )
    }

    fn record(
        &self,
        token: &SecretString,
        entry: &ClaimedNotification,
        outcome: TelegramOutcome,
    ) -> Result<(), StoreError> {
        let now = (self.clock)();
        let id = entry.id;
        match outcome {
            TelegramOutcome::Sent { message_id } => {
                self.store.notification_sent(id, message_id, now)
            }
            TelegramOutcome::RateLimited { retry_after_s } => {
                let wait_ms = i64::try_from(retry_after_s)
                    .unwrap_or(i64::MAX)
                    .saturating_add(1)
                    .saturating_mul(1_000);
                let until = now.saturating_add(wait_ms);
                // Stored, so a restart does not send into the cooldown.
                self.store.set_telegram_paused_until(until)?;
                if until - entry.created_at > RATE_LIMIT_MAX_AGE_MS {
                    self.store.notification_failed(id, "rate_limited", now)
                } else {
                    self.store
                        .notification_retry(id, entry.attempts, until, "rate_limited", now)
                }
            }
            TelegramOutcome::RetryLater { code } => {
                match RETRY_DELAYS_MS.get(entry.attempts as usize) {
                    Some(delay) => self.store.notification_retry(
                        id,
                        entry.attempts.saturating_add(1),
                        now + delay,
                        &code,
                        now,
                    ),
                    None => self.store.notification_failed(id, &code, now),
                }
            }
            TelegramOutcome::Rejected { code } => self.store.notification_failed(id, &code, now),
            // `deliver` already resolved a move.
            TelegramOutcome::Migrated { .. } => {
                self.store.notification_failed(id, "chat_moved", now)
            }
            TelegramOutcome::InvalidToken => {
                if self.store.is_current_telegram_token(token)? {
                    self.store.set_telegram_token_rejected()?;
                }
                self.store
                    .notification_retry(id, entry.attempts, 0, "invalid_token", now)
            }
            TelegramOutcome::Unknown { code } => self.store.notification_unknown(id, &code, now),
        }
    }

    /// Runs until shutdown. A send in progress is finished before stopping.
    pub fn spawn(self, mut shutdown_rx: watch::Receiver<bool>) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            if let Err(e) = self.recover() {
                warn!(error = %e, "notification recovery failed");
            }
            while !*shutdown_rx.borrow() {
                let wait = match self.send_next().await {
                    Ok(Step::Attempted) => SEND_GAP,
                    Ok(Step::Idle) => IDLE_WAIT,
                    Err(e) => {
                        warn!(error = %e, "notification send pass failed");
                        IDLE_WAIT
                    }
                };
                tokio::select! {
                    changed = shutdown_rx.changed() => if changed.is_err() { break },
                    _ = tokio::time::sleep(wait) => {}
                }
            }
        })
    }
}

#[cfg(test)]
#[path = "worker_tests.rs"]
mod tests;
