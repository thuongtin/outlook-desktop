//! Backend side of Telegram alerts: settings, the test message and the workers.
//!
//! A child module of `bridge`, so it can reach the handle's private fields.

use std::sync::Arc;

use outlook_core::SecretString;
use outlook_notify::{NotifyWorker, TelegramClient, TelegramOutcome, TelegramPolicy, is_bot_token};
use outlook_scheduler::RuleWorker;
use outlook_scheduler::scheduler::now_epoch_ms;
use outlook_store::{NotificationCounts, Store};
use tokio::sync::watch;

use super::{BackendHandle, UiNotification};

const TEST_MESSAGE: &str = "Test alert from Outlook Desktop. Rule alerts will arrive in this chat.";

/// What the settings card shows. The token itself never leaves the store.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TelegramStatus {
    pub has_token: bool,
    pub token_rejected: bool,
    pub chat_id: String,
    pub enabled: bool,
    pub include_excerpt: bool,
    pub counts: NotificationCounts,
}

impl TelegramStatus {
    pub fn configured(&self) -> bool {
        self.has_token && !self.chat_id.is_empty()
    }
}

/// A numeric chat ID (groups are negative) or a public `@channel` name.
fn is_chat_id(value: &str) -> bool {
    if let Some(name) = value.strip_prefix('@') {
        return name.len() >= 4 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    }
    let digits = value.strip_prefix('-').unwrap_or(value);
    !digits.is_empty() && digits.len() <= 20 && digits.chars().all(|c| c.is_ascii_digit())
}

fn read_status(store: &Store) -> TelegramStatus {
    let config = store.load_telegram_config().unwrap_or_default();
    TelegramStatus {
        has_token: store.has_telegram_token().unwrap_or(false),
        token_rejected: store.telegram_token_rejected().unwrap_or(false),
        chat_id: config.chat_id,
        enabled: config.enabled,
        include_excerpt: config.include_excerpt,
        counts: store.notification_counts().unwrap_or_default(),
    }
}

/// Saves what the user typed. An empty token keeps the stored one.
fn save_credentials(store: &Store, token: &str, chat_id: &str) -> Result<(), String> {
    let (token, chat_id) = (token.trim(), chat_id.trim());
    if !token.is_empty() && !is_bot_token(token) {
        return Err("That does not look like a bot token from @BotFather".into());
    }
    if !chat_id.is_empty() && !is_chat_id(chat_id) {
        return Err("Chat ID must be a number (groups start with -) or @channelname".into());
    }
    let failed = |_| "Could not save Telegram settings".to_owned();
    let mut config = store.load_telegram_config().map_err(failed)?;
    config.chat_id = chat_id.to_owned();
    store.save_telegram_config(&config).map_err(failed)?;
    if !token.is_empty() {
        store
            .set_telegram_token(&SecretString::new(token))
            .map_err(failed)?;
    }
    Ok(())
}

/// Sends the test message and records what Telegram said about the settings.
async fn run_test(store: &Store, client: &TelegramClient) -> Result<String, String> {
    let failed = |_| "Could not read Telegram settings".to_owned();
    let config = store.load_telegram_config().map_err(failed)?;
    let token = store.telegram_token().map_err(failed)?;
    let (Some(token), false) = (token, config.chat_id.is_empty()) else {
        return Err("Save a bot token and a chat ID first".into());
    };
    let wait_ms = store.telegram_paused_until().map_err(failed)? - now_epoch_ms();
    if wait_ms > 0 {
        return Err(format!(
            "Telegram asked to slow down. Try again in {} seconds",
            (wait_ms + 999) / 1_000
        ));
    }
    let outcome = client
        .send_message(&token, &config.chat_id, TEST_MESSAGE)
        .await;
    apply_test_outcome(store, &token, &config.chat_id, outcome)
}

/// The settings may have changed while the request was in flight, so only what was
/// actually tested is updated.
fn apply_test_outcome(
    store: &Store,
    token: &SecretString,
    chat_id: &str,
    outcome: TelegramOutcome,
) -> Result<String, String> {
    let current = store.is_current_telegram_token(token).unwrap_or(false);
    match outcome {
        TelegramOutcome::Sent { .. } => {
            if current {
                let _ = store.clear_telegram_token_rejected();
            }
            Ok("Test message sent. Check the chat.".into())
        }
        TelegramOutcome::InvalidToken => {
            if current {
                let _ = store.set_telegram_token_rejected();
            }
            Err("Telegram refused the bot token".into())
        }
        TelegramOutcome::Migrated { chat_id: moved } => {
            let mut config = store.load_telegram_config().unwrap_or_default();
            if config.chat_id == chat_id {
                config.chat_id = moved.to_string();
                let _ = store.save_telegram_config(&config);
            }
            Err("The group has a new chat ID, now saved. Send the test again.".into())
        }
        TelegramOutcome::RateLimited { retry_after_s } => {
            if current {
                // Shared with the sender, so queued alerts wait too.
                let wait_ms = i64::try_from(retry_after_s)
                    .unwrap_or(i64::MAX)
                    .saturating_add(1)
                    .saturating_mul(1_000);
                let until = now_epoch_ms().saturating_add(wait_ms);
                let _ = store.set_telegram_paused_until(until);
            }
            Err(format!(
                "Telegram asks to wait {retry_after_s} seconds before trying again"
            ))
        }
        TelegramOutcome::Rejected { code } => Err(format!(
            "Telegram rejected the message ({code}). Check the chat ID and that the bot can post there."
        )),
        TelegramOutcome::RetryLater { code } => {
            Err(format!("Could not reach Telegram ({code}). Try again."))
        }
        TelegramOutcome::Unknown { code } => Err(format!(
            "No clear answer from Telegram ({code}). Check the chat before trying again."
        )),
    }
}

impl BackendHandle {
    /// Starts rule checking and sending. Call only in the instance that holds the lock,
    /// and never with demo data.
    pub fn start_notification_workers(&mut self, shutdown_rx: watch::Receiver<bool>) {
        let client = TelegramClient::new();
        let _guard = self.rt.enter();
        let clock: Arc<dyn Fn() -> i64 + Send + Sync> = Arc::new(now_epoch_ms);
        let rules = RuleWorker::new(
            self.store.clone(),
            Arc::new(self.scheduler.clone()),
            Arc::new(TelegramPolicy::new(self.store.clone())),
            clock.clone(),
        );
        let _rules = rules.spawn(self.scheduler.subscribe(), shutdown_rx.clone());
        let _sender =
            NotifyWorker::new(self.store.clone(), client.clone(), clock).spawn(shutdown_rx);
        self.telegram = Some(client);
    }

    pub fn telegram_status(&self) -> TelegramStatus {
        read_status(&self.store)
    }

    pub fn save_telegram_credentials(&self, token: &str, chat_id: &str) -> Result<(), String> {
        save_credentials(&self.store, token, chat_id)
    }

    pub fn set_telegram_enabled(&self, enabled: bool) -> Result<(), String> {
        let failed = |_| "Could not save Telegram settings".to_owned();
        let mut config = self.store.load_telegram_config().map_err(failed)?;
        if enabled && !read_status(&self.store).configured() {
            return Err("Save a bot token and a chat ID first".into());
        }
        config.enabled = enabled;
        self.store.save_telegram_config(&config).map_err(failed)
    }

    pub fn set_telegram_excerpt(&self, include: bool) -> Result<(), String> {
        let failed = |_| "Could not save Telegram settings".to_owned();
        let mut config = self.store.load_telegram_config().map_err(failed)?;
        config.include_excerpt = include;
        self.store.save_telegram_config(&config).map_err(failed)
    }

    /// Forgets the token and switches alerts off.
    pub fn remove_telegram_token(&self) -> Result<(), String> {
        let _ = self.set_telegram_enabled(false);
        self.store
            .remove_telegram_token()
            .map_err(|_| "Could not remove the token".to_owned())
    }

    /// Only ever called from the user's click. The result arrives as a toast.
    pub fn send_telegram_test(&self) -> Result<(), String> {
        let Some(client) = self.telegram.clone() else {
            return Err(
                "Sending is off here: demo data, or another copy of the app is running".into(),
            );
        };
        let store = self.store.clone();
        let ui_tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let _ = ui_tx.send(match run_test(&store, &client).await {
                Ok(message) => UiNotification::ToastSuccess(message),
                Err(message) => UiNotification::ToastError(message),
            });
        });
        Ok(())
    }
}

/// Fills the card with a given state for screenshots. Demo data only.
pub fn seed_demo_telegram(store: &Store, state: &str) {
    let now = now_epoch_ms();
    let token = SecretString::new("123456789:AAdemo-token-that-never-reaches-Telegram");
    let _ = store.set_telegram_token(&token);
    let mut config = store.load_telegram_config().unwrap_or_default();
    config.chat_id = "-1001234567890".into();
    config.enabled = true;
    let _ = store.save_telegram_config(&config);
    match state {
        "rejected" => {
            let _ = store.set_telegram_token_rejected();
        }
        "unknown" => seed_unknown_notification(store, now),
        _ => {}
    }
}

fn seed_unknown_notification(store: &Store, now: i64) {
    let definition =
        r#"{"version":1,"root":{"type":"cond","field":"subject","op":"contains","value":"sold"}}"#;
    let Ok(rule_id) = store.create_rule("Sale", definition, None, now) else {
        return;
    };
    let _ = store.set_rule_enabled(rule_id, true, now);
    let rule = outlook_store::RuleRef {
        id: rule_id,
        enabled_at: now,
        definition_json: definition.into(),
    };
    let _ = store.finish_rule_check(
        0,
        Some(("demo@example.com", "demo-unknown", &[rule])),
        |_| "Demo alert".into(),
        now,
    );
    if let Ok(Some(claimed)) = store.claim_notification(now) {
        let _ = store.notification_unknown(claimed.id, "timeout", now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use outlook_store::{InMemoryKeyProvider, VaultCrypto};

    fn store() -> Store {
        let provider = InMemoryKeyProvider::from_bytes([5u8; 32]);
        Store::open_in_memory(VaultCrypto::from_provider(&provider).unwrap()).unwrap()
    }

    #[test]
    fn credentials_are_validated_and_an_empty_token_keeps_the_stored_one() {
        let store = store();
        assert!(save_credentials(&store, "not a token", "1").is_err());
        assert!(save_credentials(&store, "", "my group").is_err());
        assert!(!store.has_telegram_token().unwrap());

        let token = "123456789:AAsampleTOKENvalue_for_tests-only";
        save_credentials(&store, token, " -100200 ").unwrap();
        save_credentials(&store, "", "@my_channel").unwrap();
        let status = read_status(&store);
        assert!(status.configured() && !status.enabled);
        assert_eq!(status.chat_id, "@my_channel");
    }

    #[test]
    fn a_late_test_answer_leaves_newer_settings_alone() {
        let store = store();
        let old = SecretString::new("123456789:AAsampleTOKENvalue_for_tests-only");
        store.set_telegram_token(&old).unwrap();
        save_credentials(&store, "", "42").unwrap();
        store.remove_telegram_token().unwrap();
        let sent = TelegramOutcome::Sent { message_id: 1 };
        assert!(apply_test_outcome(&store, &old, "42", sent).is_ok());
        assert!(!store.has_telegram_token().unwrap());

        save_credentials(&store, "987654321:BBsampleTOKENvalue_for_tests-only", "43").unwrap();
        let _ = apply_test_outcome(&store, &old, "42", TelegramOutcome::InvalidToken);
        assert!(!store.telegram_token_rejected().unwrap());
        let moved = TelegramOutcome::Migrated { chat_id: -1009 };
        let _ = apply_test_outcome(&store, &old, "42", moved);
        assert_eq!(store.load_telegram_config().unwrap().chat_id, "43");
        let moved = TelegramOutcome::Migrated { chat_id: -1009 };
        let _ = apply_test_outcome(&store, &old, "43", moved);
        assert_eq!(store.load_telegram_config().unwrap().chat_id, "-1009");
    }

    #[test]
    fn a_rate_limited_test_message_also_pauses_the_sender() {
        let store = store();
        let token = SecretString::new("123456789:AAsampleTOKENvalue_for_tests-only");
        store.set_telegram_token(&token).unwrap();
        let before = now_epoch_ms();
        let limited = TelegramOutcome::RateLimited { retry_after_s: 30 };
        assert!(apply_test_outcome(&store, &token, "42", limited).is_err());
        assert!(store.telegram_paused_until().unwrap() >= before + 30_000);
    }

    #[test]
    fn demo_states_reach_the_status() {
        for state in ["configured", "rejected", "unknown"] {
            let store = store();
            seed_demo_telegram(&store, state);
            let status = read_status(&store);
            assert!(status.configured() && status.enabled);
            assert_eq!(status.token_rejected, state == "rejected");
            assert_eq!(status.counts.unknown, usize::from(state == "unknown"));
        }
    }
}
