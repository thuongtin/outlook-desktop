use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use outlook_core::{
    EmailAddress, McpAccessLevel, ParsedImportAccount, SecretString, parse_import_text,
};
use outlook_store::{
    InMemoryKeyProvider, McpConfig, NewStoredMessage, Store, TelegramConfig, UpsertFolderInput,
    VaultCrypto,
};
use serde_json::{Value, json};
use tokio::net::UnixStream;

use super::reply_tests::FakeReplies;
use super::*;
use crate::auth::{ENDPOINT_FILE, Endpoint};
use crate::handlers::BodyLoader;

pub(super) const SECRETS: [&str; 5] = [
    "M.C501_BAY_sample_refresh_token_do_not_leak_0123",
    "sample-password-do-not-leak",
    "9e5f94bc-e8a4-4e73-b8be-63364c29d753",
    "-100987654321",
    "123456789:AAsampleBOTtoken_do-not-leak",
];

pub(super) struct FailingLoader(pub(super) AtomicUsize);

#[async_trait]
impl BodyLoader for FailingLoader {
    async fn load_body(&self, _message_id: i64) -> Result<(), ()> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Err(())
    }
}

pub(super) fn set_level(store: &Store, level: McpAccessLevel) {
    store.save_mcp_config(&McpConfig { level }).unwrap();
}

pub(super) fn seeded_store() -> Store {
    let provider = InMemoryKeyProvider::from_bytes([9u8; 32]);
    let store = Store::open_in_memory(VaultCrypto::from_provider(&provider).unwrap()).unwrap();
    let line = format!(
        "me@example.com|{}|{}|{}",
        SECRETS[1], SECRETS[0], SECRETS[2]
    );
    let parsed = parse_import_text(&line, Default::default());
    let accounts: &[ParsedImportAccount] = &parsed.accounts;
    store.import_accounts(accounts, false, 1_000).unwrap();
    store
        .set_telegram_token(&SecretString::new(SECRETS[4]))
        .unwrap();
    store
        .save_telegram_config(&TelegramConfig {
            chat_id: SECRETS[3].into(),
            enabled: true,
            include_excerpt: true,
        })
        .unwrap();
    let account = store
        .get_account_by_email("me@example.com")
        .unwrap()
        .unwrap();
    let folder = store
        .upsert_folder(
            &UpsertFolderInput {
                account_id: account.id,
                remote_id: "inbox".into(),
                display_name: "Inbox".into(),
                well_known_role: Some("inbox".into()),
                unread_count: 1,
                total_count: 1,
                imap_uidvalidity: None,
                imap_last_uid: None,
            },
            1_000,
        )
        .unwrap();
    store
        .upsert_message(&NewStoredMessage {
            account_id: account.id,
            folder_id: folder,
            remote_id: "1".into(),
            internet_message_id: "<1@example.com>".into(),
            received_at: 1_700_000_000_000,
            first_seen_at: 1_700_000_000_000,
            subject: "Invoice".into(),
            sender_name: "Shop".into(),
            sender_email: "shop@example.com".into(),
            to_recipients: vec![EmailAddress {
                name: String::new(),
                address: "me@example.com".into(),
            }],
            cc_recipients: vec![],
            snippet: "Your invoice".into(),
            otp_code: None,
            priority: "normal".into(),
            is_read: false,
            has_attachments: false,
            size_bytes: 10,
        })
        .unwrap();
    store
}

pub(super) struct Fixture {
    pub(super) dir: tempfile::TempDir,
    pub(super) store: Store,
    pub(super) loader: Arc<FailingLoader>,
    pub(super) replies: Arc<FakeReplies>,
    pub(super) server: IpcServer,
}

pub(super) fn fixture() -> Fixture {
    // Unix socket paths are limited to about 100 bytes.
    let dir = tempfile::Builder::new()
        .prefix("om")
        .tempdir_in("/tmp")
        .unwrap();
    let store = seeded_store();
    set_level(&store, McpAccessLevel::Read);
    let loader = Arc::new(FailingLoader(AtomicUsize::new(0)));
    let replies = Arc::new(FakeReplies::new(store.clone()));
    let server = IpcServer::start(
        dir.path(),
        ServerSecret::generate().unwrap(),
        Handlers::new(store.clone(), loader.clone(), replies.clone()),
    )
    .unwrap();
    Fixture {
        dir,
        store,
        loader,
        replies,
        server,
    }
}

pub(super) fn endpoint(fixture: &Fixture) -> Endpoint {
    serde_json::from_slice(&std::fs::read(fixture.dir.path().join(ENDPOINT_FILE)).unwrap()).unwrap()
}

async fn send(address: &str, bytes: &[u8]) -> String {
    let mut stream = UnixStream::connect(address).await.unwrap();
    stream.write_all(bytes).await.unwrap();
    let mut out = String::new();
    stream.read_to_string(&mut out).await.unwrap();
    out
}

pub(super) async fn call(endpoint: &Endpoint, method: &str, params: Value) -> (Value, String) {
    let line = format!(
        "{}\n",
        json!({"v": 1, "token": endpoint.token, "id": "r1", "method": method, "params": params})
    );
    let raw = send(&endpoint.address, line.as_bytes()).await;
    (serde_json::from_str(&raw).unwrap(), raw)
}

pub(super) fn code(response: &Value) -> &str {
    response["error"]["code"].as_str().unwrap_or("")
}

#[tokio::test]
async fn reads_mail_and_never_returns_a_secret() {
    let fx = fixture();
    let endpoint = endpoint(&fx);
    let (accounts, a) = call(&endpoint, "list_accounts", json!({})).await;
    assert_eq!(accounts["result"]["accounts"][0]["email"], "me@example.com");
    let (found, b) = call(&endpoint, "search_messages", json!({"query": "invoice"})).await;
    assert_eq!(found["result"]["untrusted_content"], true);
    let marker = found["result"]["marker"].as_str().unwrap().to_owned();
    let subject = &found["result"]["messages"][0]["subject"];
    assert_eq!(*subject, format!("<{marker}>Invoice</{marker}>"));
    let id = found["result"]["messages"][0]["id"].clone();
    let (message, c) = call(&endpoint, "read_message", json!({"id": id})).await;
    assert_eq!(message["result"]["body_status"], "unavailable");
    assert_eq!(fx.loader.0.load(Ordering::SeqCst), 1);
    assert_ne!(message["result"]["marker"], marker.as_str());
    let (_, d) = call(&endpoint, "list_rules", json!(null)).await;
    let (_, e) = call(&endpoint, "read_message", json!({"id": 999})).await;
    let (_, f) = call(&endpoint, SECRETS[0], json!({})).await;
    let (_, g) = call(&endpoint, "search_messages", json!({SECRETS[1]: 1})).await;
    for raw in [a, b, c, d, e, f, g] {
        for secret in SECRETS.iter().chain([&endpoint.token.as_str()]) {
            assert!(!raw.contains(*secret), "{raw}");
        }
        assert!(
            !raw.contains("client_id") && !raw.contains("chat_id"),
            "{raw}"
        );
    }
}

#[tokio::test]
async fn refuses_wrong_token_bad_and_oversized_requests() {
    let fx = fixture();
    let good = endpoint(&fx);
    let wrong = Endpoint {
        v: 1,
        address: good.address.clone(),
        token: "0".repeat(64),
    };
    let (response, _) = call(&wrong, "list_accounts", json!({})).await;
    assert_eq!(code(&response), "UNAUTHORIZED");
    assert!(response["result"].is_null());
    let raw = send(&good.address, b"not json\n").await;
    assert!(raw.contains("BAD_REQUEST"));
    let huge = vec![b'a'; MAX_REQUEST_BYTES + 100];
    let raw = send(&good.address, &huge).await;
    assert!(raw.contains("REQUEST_TOO_LARGE"), "{raw}");
    let (response, _) = call(&good, "search_messages", json!({"limit": 51})).await;
    assert_eq!(code(&response), "INVALID_PARAMS");
    let (response, _) = call(&good, "read_message", json!({"id": 1, "max_chars": 40001})).await;
    assert_eq!(code(&response), "INVALID_PARAMS");
    let (response, _) = call(&good, "delete_message", json!({})).await;
    assert_eq!(code(&response), "UNKNOWN_METHOD");
}

#[tokio::test]
async fn level_applies_to_the_next_request() {
    let fx = fixture();
    let endpoint = endpoint(&fx);
    let (response, _) = call(&endpoint, "list_accounts", json!({})).await;
    assert!(response["error"].is_null());
    set_level(&fx.store, McpAccessLevel::Off);
    for method in [
        "list_accounts",
        "search_messages",
        "read_message",
        "list_rules",
    ] {
        let (response, _) = call(&endpoint, method, json!({"id": 1})).await;
        assert_eq!(code(&response), "MCP_DISABLED", "{method}");
    }
}

#[tokio::test]
async fn stopping_removes_socket_and_endpoint_file() {
    let fx = fixture();
    let address = endpoint(&fx).address;
    drop(fx.server);
    assert!(!fx.dir.path().join(ENDPOINT_FILE).exists());
    assert!(!std::path::Path::new(&address).exists());
}

#[test]
fn an_answer_over_one_megabyte_is_replaced_by_an_error() {
    let big = encode(IpcResponse {
        id: "r".into(),
        result: Some(Value::String("x".repeat(MAX_RESPONSE_BYTES))),
        error: None,
    });
    assert!(big.len() < 512);
    assert!(
        String::from_utf8(big)
            .unwrap()
            .contains("RESPONSE_TOO_LARGE")
    );
}
