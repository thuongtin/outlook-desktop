//! Checks newly stored mail against the notification rules and fills the outbox.
//!
//! Only the process holding the instance lock may run this.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use outlook_core::rules::{CompiledRule, RuleDefinition, RuleInput, Truth, compile, message_key};
use outlook_store::{QueuedCheck, RuleCandidate, RuleFolder, RuleRef, Store, StoreError};
use tokio::sync::{broadcast, watch};
use tracing::warn;

use crate::scheduler::{MailScheduler, SchedulerEvent};

const BATCH: usize = 20;
const MINUTE_MS: i64 = 60_000;
/// Older mail is never reported, however long it waited in the queue.
const MAX_MAIL_AGE_MS: i64 = 72 * 60 * MINUTE_MS;
const KEEP_NOTIFICATIONS_MS: i64 = 90 * 24 * 60 * MINUTE_MS;
const RETRY_MINUTES: [i64; 5] = [1, 5, 15, 60, 180];

/// The matched mail, as handed to the notification formatter.
pub struct MatchedMail<'a> {
    pub rule_names: &'a [String],
    pub account: &'a str,
    pub sender_name: &'a str,
    pub sender_email: &'a str,
    pub subject: &'a str,
    /// The mail sits in Junk rather than the Inbox.
    pub in_junk: bool,
    pub received_at: i64,
    pub snippet: &'a str,
    /// Present when the full message is available.
    pub body: Option<&'a str>,
}

/// Where notifications go and what they say.
pub trait NotificationPolicy: Send + Sync {
    /// False while there is nowhere to send: the queue is then left untouched.
    fn ready(&self) -> bool;
    /// Whether the payload quotes the body, so it is worth downloading for a match.
    fn wants_excerpt(&self) -> bool;
    fn payload(&self, mail: &MatchedMail<'_>) -> String;
}

#[async_trait]
pub trait BodyLoader: Send + Sync {
    /// Downloads and stores the full message unless it is already cached.
    async fn load_body(&self, message_id: i64) -> Result<(), String>;
}

#[async_trait]
impl BodyLoader for MailScheduler {
    async fn load_body(&self, message_id: i64) -> Result<(), String> {
        self.load_message_body(message_id, false).await.map(|_| ())
    }
}

struct ActiveRule {
    reference: RuleRef,
    compiled: CompiledRule,
}

#[derive(Clone)]
pub struct RuleWorker {
    store: Store,
    loader: Arc<dyn BodyLoader>,
    policy: Arc<dyn NotificationPolicy>,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
}

impl RuleWorker {
    pub fn new(
        store: Store,
        loader: Arc<dyn BodyLoader>,
        policy: Arc<dyn NotificationPolicy>,
        clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Self {
        Self {
            store,
            loader,
            policy,
            clock,
        }
    }

    /// Enabled rules that compile. A broken rule does not run; the rules screen shows why.
    fn active_rules(&self) -> Result<Vec<ActiveRule>, StoreError> {
        Ok(self
            .store
            .list_rules()?
            .into_iter()
            .filter(|rule| rule.enabled)
            .filter_map(|rule| {
                let definition = RuleDefinition::from_json(&rule.definition_json).ok()?;
                Some(ActiveRule {
                    compiled: compile(&definition).ok()?,
                    reference: RuleRef {
                        id: rule.id,
                        enabled_at: rule.enabled_at?,
                        definition_json: rule.definition_json,
                    },
                })
            })
            .collect())
    }

    /// Works through everything that is due. Returns the number of notifications added.
    pub async fn run_due(&self) -> Result<usize, StoreError> {
        let mut added = 0;
        while self.policy.ready() {
            let batch = self.store.due_rule_checks((self.clock)(), BATCH)?;
            if batch.is_empty() {
                break;
            }
            let rules = self.active_rules()?;
            for check in &batch {
                added += usize::from(self.check(*check, &rules).await?);
            }
        }
        Ok(added)
    }

    async fn check(&self, check: QueuedCheck, rules: &[ActiveRule]) -> Result<bool, StoreError> {
        let id = check.message_id;
        let now = (self.clock)();
        let Some(mut mail) = self.store.rule_candidate(id)? else {
            return self.discard(id, now);
        };
        let eligible: Vec<&ActiveRule> = rules
            .iter()
            .filter(|rule| {
                mail.received_at >= rule.reference.enabled_at.max(mail.account_created_at)
            })
            .collect();
        if mail.folder == RuleFolder::Other
            || now - mail.received_at > MAX_MAIL_AGE_MS
            || eligible.is_empty()
        {
            return self.discard(id, now);
        }

        let mut results = evaluate(&eligible, &mail);
        let matched = results.contains(&Truth::True);
        let undecided = results.contains(&Truth::Unknown);
        let quote = matched && mail.body_text.is_none() && self.policy.wants_excerpt();
        if undecided || quote {
            match self.loader.load_body(id).await {
                Ok(()) => {
                    let Some(loaded) = self.store.rule_candidate(id)? else {
                        return self.discard(id, now);
                    };
                    mail = loaded;
                    // A message without any text is still fully loaded.
                    mail.body_text.get_or_insert_default();
                    results = evaluate(&eligible, &mail);
                }
                // A match that does not depend on the body is reported without it.
                Err(_) if matched => {}
                Err(_) => {
                    let next = RETRY_MINUTES
                        .get(check.attempts as usize)
                        .map(|minutes| (self.clock)() + minutes * MINUTE_MS);
                    self.store.defer_rule_check(
                        id,
                        check.attempts.saturating_add(1),
                        next,
                        "body_load_failed",
                    )?;
                    return Ok(false);
                }
            }
        }

        let refs: Vec<RuleRef> = eligible
            .iter()
            .zip(&results)
            .filter(|(_, truth)| **truth == Truth::True)
            .map(|(rule, _)| rule.reference.clone())
            .collect();
        let account_key = mail.account_email.trim().to_lowercase();
        let key = message_key(
            &mail.internet_message_id,
            &mail.sender_email,
            &mail.subject,
            mail.received_at,
        );
        self.store.finish_rule_check(
            id,
            (!refs.is_empty()).then_some((&account_key, &key, &refs)),
            |names| {
                self.policy.payload(&MatchedMail {
                    rule_names: names,
                    account: &mail.account_email,
                    sender_name: &mail.sender_name,
                    sender_email: &mail.sender_email,
                    subject: &mail.subject,
                    in_junk: mail.folder == RuleFolder::Junk,
                    received_at: mail.received_at,
                    snippet: &mail.snippet,
                    body: mail.body_text.as_deref(),
                })
            },
            (self.clock)(),
        )
    }

    fn discard(&self, message_id: i64, now: i64) -> Result<bool, StoreError> {
        self.store
            .finish_rule_check(message_id, None, |_| String::new(), now)
    }

    /// Runs after each sync and every 15 seconds until shutdown.
    pub fn spawn(
        self,
        mut events: broadcast::Receiver<SchedulerEvent>,
        mut shutdown_rx: watch::Receiver<bool>,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut last_purge_ms = 0i64;
            loop {
                if *shutdown_rx.borrow() {
                    break;
                }
                if let Err(e) = self.run_due().await {
                    warn!(error = %e, "rule check pass failed");
                }
                let now = (self.clock)();
                if now - last_purge_ms >= 60 * MINUTE_MS {
                    last_purge_ms = now;
                    if let Err(e) = self.store.purge_notifications(now - KEEP_NOTIFICATIONS_MS) {
                        warn!(error = %e, "notification purge failed");
                    }
                }
                let tick = tokio::time::sleep(Duration::from_secs(15));
                tokio::pin!(tick);
                loop {
                    tokio::select! {
                        changed = shutdown_rx.changed() => {
                            if changed.is_err() || *shutdown_rx.borrow() {
                                return;
                            }
                        }
                        event = events.recv() => match event {
                            // Progress is frequent and says nothing about new mail.
                            Ok(SchedulerEvent::Progress { .. }) => {}
                            Err(broadcast::error::RecvError::Closed) => {
                                (&mut tick).await;
                                break;
                            }
                            _ => break,
                        },
                        _ = &mut tick => break,
                    }
                }
            }
        })
    }
}

fn evaluate(rules: &[&ActiveRule], mail: &RuleCandidate) -> Vec<Truth> {
    let input = RuleInput {
        subject: &mail.subject,
        from: &mail.sender_email,
        recipients: &mail.recipients,
        account: &mail.account_email,
        body: mail.body_text.as_deref(),
    };
    rules.iter().map(|r| r.compiled.eval(&input)).collect()
}

#[cfg(test)]
#[path = "rule_worker_tests.rs"]
mod tests;
