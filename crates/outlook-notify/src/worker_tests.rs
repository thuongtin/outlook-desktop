use std::sync::atomic::{AtomicI64, Ordering};

use outlook_store::{InMemoryKeyProvider, NotifyEntry, TelegramConfig, VaultCrypto};
use serde_json::json;
use wiremock::matchers::{body_partial_json, method};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;

const TOKEN: &str = "123456789:AAsampleTOKENvalue_for_tests-only";
const START: i64 = 1_000_000_000;

struct Fixture {
    store: Store,
    server: MockServer,
    worker: NotifyWorker,
    now: Arc<AtomicI64>,
}

impl Fixture {
    async fn new() -> Self {
        let provider = InMemoryKeyProvider::from_bytes([5u8; 32]);
        let store = Store::open_in_memory(VaultCrypto::from_provider(&provider).unwrap()).unwrap();
        store.set_telegram_token(&SecretString::new(TOKEN)).unwrap();
        store
            .save_telegram_config(&TelegramConfig {
                chat_id: "42".into(),
                enabled: true,
                include_excerpt: true,
            })
            .unwrap();
        let server = MockServer::start().await;
        let now = Arc::new(AtomicI64::new(START));
        let clock = now.clone();
        let worker = NotifyWorker::new(
            store.clone(),
            TelegramClient::for_test(server.uri(), Duration::from_millis(500)),
            Arc::new(move || clock.load(Ordering::SeqCst)),
        );
        Self {
            store,
            server,
            worker,
            now,
        }
    }

    fn queue(&self, key: &str) {
        // The outbox is normally filled by a rule match.
        let rule = self.store.create_rule("r", key, None, START).unwrap();
        self.store.set_rule_enabled(rule, true, START).unwrap();
        let reference = outlook_store::RuleRef {
            id: rule,
            enabled_at: START,
            definition_json: key.to_owned(),
        };
        let now = self.now.load(Ordering::SeqCst);
        assert!(
            self.store
                .finish_rule_check(
                    0,
                    Some(("a@example.com", key, &[reference])),
                    |_| format!("payload {key}"),
                    now,
                )
                .unwrap()
        );
    }

    async fn reply(&self, status: u16, body: serde_json::Value) {
        self.server.reset().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(status).set_body_json(body))
            .mount(&self.server)
            .await;
    }

    fn only(&self) -> NotifyEntry {
        self.store.list_notifications(10).unwrap().remove(0)
    }

    fn advance(&self, ms: i64) {
        self.now.fetch_add(ms, Ordering::SeqCst);
    }

    async fn requests(&self) -> usize {
        self.server.received_requests().await.unwrap().len()
    }
}

fn ok() -> serde_json::Value {
    json!({"ok": true, "result": {"message_id": 11}})
}

#[tokio::test]
async fn sends_each_notification_once() {
    let fx = Fixture::new().await;
    fx.queue("k1");
    fx.reply(200, ok()).await;
    assert_eq!(fx.worker.send_next().await.unwrap(), Step::Attempted);
    assert_eq!(fx.worker.send_next().await.unwrap(), Step::Idle);
    assert_eq!(fx.only().state, "sent");
    assert_eq!(fx.requests().await, 1);
}

#[tokio::test]
async fn rate_limit_waits_and_does_not_count_as_an_attempt() {
    let fx = Fixture::new().await;
    fx.queue("k1");
    fx.reply(
        429,
        json!({"ok": false, "error_code": 429, "parameters": {"retry_after": 30}}),
    )
    .await;
    fx.worker.send_next().await.unwrap();
    assert_eq!(fx.only().state, "pending");
    assert_eq!(fx.only().attempts, 0);
    fx.reply(200, ok()).await;
    fx.advance(30_999);
    assert_eq!(fx.worker.send_next().await.unwrap(), Step::Idle);
    fx.advance(1);
    assert_eq!(fx.worker.send_next().await.unwrap(), Step::Attempted);
    assert_eq!(fx.only().state, "sent");
}

#[tokio::test]
async fn rate_limit_past_a_day_gives_up() {
    let fx = Fixture::new().await;
    fx.queue("k1");
    fx.advance(RATE_LIMIT_MAX_AGE_MS);
    fx.reply(429, json!({"ok": false, "error_code": 429})).await;
    fx.worker.send_next().await.unwrap();
    assert_eq!(fx.only().state, "failed");
}

#[tokio::test]
async fn server_error_backs_off_then_fails() {
    let fx = Fixture::new().await;
    fx.queue("k1");
    fx.reply(500, json!({"ok": false, "error_code": 500})).await;
    for delay in RETRY_DELAYS_MS {
        assert_eq!(fx.worker.send_next().await.unwrap(), Step::Attempted);
        fx.advance(delay - 1);
        assert_eq!(fx.worker.send_next().await.unwrap(), Step::Idle);
        fx.advance(1);
    }
    fx.worker.send_next().await.unwrap();
    assert_eq!(fx.only().state, "failed");
    assert_eq!(fx.requests().await, RETRY_DELAYS_MS.len() + 1);
}

#[tokio::test]
async fn unknown_outcome_is_only_resent_on_request() {
    let fx = Fixture::new().await;
    fx.queue("k1");
    fx.server.reset().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(3)))
        .mount(&fx.server)
        .await;
    fx.worker.send_next().await.unwrap();
    assert_eq!(fx.only().state, "unknown");
    fx.advance(RATE_LIMIT_MAX_AGE_MS);
    fx.reply(200, ok()).await;
    assert_eq!(fx.worker.send_next().await.unwrap(), Step::Idle);
    let id = fx.only().id;
    assert!(fx.store.resend_notification(id, START).unwrap());
    fx.worker.send_next().await.unwrap();
    assert_eq!(fx.only().state, "sent");
    assert!(!fx.store.resend_notification(id, START).unwrap());
}

#[tokio::test]
async fn interrupted_send_becomes_unknown() {
    let fx = Fixture::new().await;
    fx.queue("k1");
    assert!(fx.store.claim_notification(START).unwrap().is_some());
    assert_eq!(fx.only().state, "sending");
    assert_eq!(fx.worker.recover().unwrap(), 1);
    assert_eq!(fx.only().state, "unknown");
    fx.reply(200, ok()).await;
    assert_eq!(fx.worker.send_next().await.unwrap(), Step::Idle);
    assert_eq!(fx.requests().await, 0);
}

#[tokio::test]
async fn moved_group_saves_the_new_id_and_retries_once() {
    let fx = Fixture::new().await;
    fx.queue("k1");
    Mock::given(method("POST"))
        .and(body_partial_json(json!({"chat_id": "42"})))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "ok": false, "error_code": 400,
            "parameters": {"migrate_to_chat_id": -1009}
        })))
        .mount(&fx.server)
        .await;
    Mock::given(method("POST"))
        .and(body_partial_json(json!({"chat_id": "-1009"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(ok()))
        .mount(&fx.server)
        .await;
    fx.worker.send_next().await.unwrap();
    assert_eq!(fx.only().state, "sent");
    assert_eq!(fx.store.load_telegram_config().unwrap().chat_id, "-1009");
    assert_eq!(fx.requests().await, 2);
}

#[tokio::test]
async fn moved_group_keeps_a_destination_saved_meanwhile() {
    let fx = Fixture::new().await;
    fx.queue("k1");
    let store = fx.store.clone();
    Mock::given(method("POST"))
        .and(body_partial_json(json!({"chat_id": "42"})))
        .respond_with(move |_: &wiremock::Request| {
            let mut config = store.load_telegram_config().unwrap();
            config.chat_id = "43".into();
            store.save_telegram_config(&config).unwrap();
            ResponseTemplate::new(400).set_body_json(json!({
                "ok": false, "error_code": 400,
                "parameters": {"migrate_to_chat_id": -1009}
            }))
        })
        .mount(&fx.server)
        .await;
    Mock::given(method("POST"))
        .and(body_partial_json(json!({"chat_id": "-1009"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(ok()))
        .mount(&fx.server)
        .await;
    fx.worker.send_next().await.unwrap();
    assert_eq!(fx.only().state, "sent");
    assert_eq!(fx.store.load_telegram_config().unwrap().chat_id, "43");
}

#[tokio::test]
async fn bad_token_stops_the_channel_until_a_new_one_is_saved() {
    let fx = Fixture::new().await;
    fx.queue("k1");
    fx.queue("k2");
    fx.reply(401, json!({"ok": false, "error_code": 401})).await;
    fx.worker.send_next().await.unwrap();
    assert_eq!(fx.worker.send_next().await.unwrap(), Step::Idle);
    assert!(fx.store.telegram_token_rejected().unwrap());
    assert_eq!(fx.store.notification_counts().unwrap().pending, 2);
    assert_eq!(fx.requests().await, 1);
    fx.store
        .set_telegram_token(&SecretString::new(TOKEN))
        .unwrap();
    fx.reply(200, ok()).await;
    assert_eq!(fx.worker.send_next().await.unwrap(), Step::Attempted);
}

#[tokio::test]
async fn refusal_is_failed_and_switched_off_channel_sends_nothing() {
    let fx = Fixture::new().await;
    fx.queue("k1");
    fx.reply(
        403,
        json!({"ok": false, "error_code": 403, "description": "Forbidden: bot was kicked"}),
    )
    .await;
    fx.worker.send_next().await.unwrap();
    assert_eq!(fx.only().state, "failed");
    assert!(fx.only().error_code.unwrap().contains("bot was kicked"));

    let mut config = fx.store.load_telegram_config().unwrap();
    config.enabled = false;
    fx.store.save_telegram_config(&config).unwrap();
    fx.queue("k2");
    assert_eq!(fx.worker.send_next().await.unwrap(), Step::Idle);
    assert_eq!(fx.requests().await, 1);
}

#[tokio::test]
async fn switching_the_excerpt_off_covers_queued_messages() {
    let fx = Fixture::new().await;
    fx.queue("k1\n\nquoted mail");
    let mut config = fx.store.load_telegram_config().unwrap();
    config.include_excerpt = false;
    fx.store.save_telegram_config(&config).unwrap();
    fx.reply(200, ok()).await;
    fx.worker.send_next().await.unwrap();
    let sent = &fx.server.received_requests().await.unwrap()[0];
    let body: serde_json::Value = serde_json::from_slice(&sent.body).unwrap();
    assert_eq!(body["text"], "payload k1");
}

#[tokio::test]
async fn rate_limit_survives_a_restart_and_covers_other_messages() {
    let fx = Fixture::new().await;
    fx.queue("k1");
    fx.queue("k2");
    fx.reply(
        429,
        json!({"ok": false, "error_code": 429, "parameters": {"retry_after": 30}}),
    )
    .await;
    fx.worker.send_next().await.unwrap();
    let clock = fx.now.clone();
    let restarted = NotifyWorker::new(
        fx.store.clone(),
        TelegramClient::for_test(fx.server.uri(), Duration::from_millis(500)),
        Arc::new(move || clock.load(Ordering::SeqCst)),
    );
    fx.reply(200, ok()).await;
    fx.advance(30_999);
    assert_eq!(restarted.send_next().await.unwrap(), Step::Idle);
    fx.advance(1);
    assert_eq!(restarted.send_next().await.unwrap(), Step::Attempted);
}
