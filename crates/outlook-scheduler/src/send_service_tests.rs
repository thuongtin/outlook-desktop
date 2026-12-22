use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Duration;

use outlook_auth::OAuthEndpoints;
use outlook_core::import::{ImportParseOptions, parse_import_text};
use outlook_core::{EmailAddress, ReplyHeaders, ReplyMode, SecretString, THUNDERBIRD_CLIENT_ID};
use outlook_store::{DraftContent, InMemoryKeyProvider, NewOutgoing, VaultCrypto};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;

#[derive(Default)]
struct FakeSender {
    outcomes: Mutex<VecDeque<SendOutcome>>,
    /// `(access token, server draft id, resend)` of every send call.
    calls: Mutex<Vec<(String, Option<String>, bool)>>,
    status: Mutex<Option<OutgoingState>>,
}

#[async_trait]
impl MailSender for FakeSender {
    async fn send_reply(
        &self,
        token: &SecretString,
        req: &ReplyRequest,
        sink: &dyn DraftIdSink,
    ) -> SendOutcome {
        self.calls.lock().unwrap().push((
            token.expose().to_owned(),
            req.remote_draft_id.clone(),
            req.resend,
        ));
        sink.save(Some("draft-1")).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        self.outcomes
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(SendOutcome::Accepted)
    }

    async fn check_unknown(&self, _: &SecretString, _: &ReplyRequest) -> Option<OutgoingState> {
        *self.status.lock().unwrap()
    }
}

struct Fixture {
    service: SendService,
    store: Store,
    sender: Arc<FakeSender>,
    id: i64,
    revision: i64,
    _server: MockServer,
    _dir: tempfile::TempDir,
}

async fn mount_token(server: &MockServer, token: &str, scope: &str, times: u64) {
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": token,
            "refresh_token": "M.C501_BAY_rotated_0123456789abcdefghijklmnop",
            "expires_in": 3600,
            "scope": scope,
        })))
        .up_to_n_times(times)
        .mount(server)
        .await;
}

async fn fixture(scope: &str, outcomes: Vec<SendOutcome>) -> Fixture {
    let server = MockServer::start().await;
    mount_token(&server, "access-1", scope, 1).await;
    mount_token(&server, "access-2", scope, u64::MAX).await;

    let crypto =
        VaultCrypto::from_provider(&InMemoryKeyProvider::from_bytes([7u8; 32])).expect("crypto");
    let store = Store::open_in_memory(crypto).expect("store");
    let parsed = parse_import_text(
        &format!(
            "me@example.com|pw|M.C501_BAY_token_0123456789abcdefghijklmnop|{THUNDERBIRD_CLIENT_ID}\n"
        ),
        ImportParseOptions::default(),
    );
    store
        .import_accounts(&parsed.accounts, false, 1_000)
        .unwrap();
    let account = store
        .get_account_by_email("me@example.com")
        .unwrap()
        .unwrap();
    let draft = store
        .open_outgoing_draft(
            &NewOutgoing {
                account_id: account.id,
                source_message_id: seed_message(&store, account.id),
                source_remote_id: "remote-1".into(),
                source_internet_id: "<one@example.com>".into(),
                content: DraftContent {
                    mode: ReplyMode::Reply,
                    to: vec![EmailAddress {
                        name: String::new(),
                        address: "shop@example.com".into(),
                    }],
                    cc: vec![],
                    subject: "Re: hello".into(),
                    body_text: "hi".into(),
                },
                quoted_text: String::new(),
                headers: ReplyHeaders::default(),
            },
            1_000,
        )
        .unwrap();

    let tokens = TokenManager::new(
        store.clone(),
        OAuthEndpoints {
            token_url: format!("{}/token", server.uri()),
            ..Default::default()
        },
    )
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let lock = InstanceLock::try_acquire(&dir.path().join("vault.db"))
        .unwrap()
        .expect("lock");
    let sender = Arc::new(FakeSender {
        outcomes: Mutex::new(outcomes.into()),
        ..FakeSender::default()
    });
    let service = SendService::new(
        store.clone(),
        tokens,
        MailSenders {
            graph: sender.clone(),
            imap: sender.clone(),
        },
        Arc::new(lock),
    );
    Fixture {
        service,
        store,
        sender,
        id: draft.id,
        revision: draft.revision,
        _server: server,
        _dir: dir,
    }
}

fn seed_message(store: &Store, account_id: i64) -> i64 {
    let folder_id = store
        .upsert_folder(
            &outlook_store::UpsertFolderInput {
                account_id,
                remote_id: "inbox".into(),
                display_name: "Inbox".into(),
                well_known_role: Some("inbox".into()),
                unread_count: 0,
                total_count: 1,
                imap_uidvalidity: None,
                imap_last_uid: None,
            },
            1_000,
        )
        .unwrap();
    store
        .upsert_message(&outlook_store::NewStoredMessage {
            account_id,
            folder_id,
            remote_id: "remote-1".into(),
            internet_message_id: "<one@example.com>".into(),
            received_at: 1_000,
            first_seen_at: 1_000,
            subject: "hello".into(),
            sender_name: "Shop".into(),
            sender_email: "shop@example.com".into(),
            to_recipients: vec![],
            cc_recipients: vec![],
            snippet: String::new(),
            otp_code: None,
            priority: "normal".into(),
            is_read: false,
            has_attachments: false,
            size_bytes: 1,
        })
        .unwrap();
    store.list_unified_inbox_messages(false, 10).unwrap()[0].id
}

const FULL: &str = "Mail.ReadWrite Mail.Send";

fn row(f: &Fixture) -> OutgoingMessage {
    f.store.get_outgoing(f.id).unwrap().unwrap()
}

fn calls(f: &Fixture) -> Vec<(String, Option<String>, bool)> {
    f.sender.calls.lock().unwrap().clone()
}

#[tokio::test]
async fn two_concurrent_sends_reach_the_sender_once() {
    let f = fixture(FULL, vec![]).await;
    let (a, b) = tokio::join!(
        f.service.send_draft(f.id, f.revision, 2_000),
        f.service.send_draft(f.id, f.revision, 2_000),
    );
    assert_eq!([&a, &b].iter().filter(|r| r.is_ok()).count(), 1);
    assert!([a, b].iter().any(|r| matches!(r, Err(SendError::Conflict))));
    assert_eq!(calls(&f).len(), 1);
    assert_eq!(row(&f).state, OutgoingState::Sent);
    assert_eq!(row(&f).sent_at, Some(2_000));
}

#[tokio::test]
async fn refused_token_is_refreshed_and_retried_exactly_once() {
    let refused = SendOutcome::Failed(SendFailure::Unauthorized);
    let f = fixture(FULL, vec![refused.clone(), SendOutcome::Accepted]).await;
    let state = f.service.send_draft(f.id, f.revision, 2_000).await.unwrap();
    assert_eq!(state, OutgoingState::Sent);
    assert_eq!(
        calls(&f),
        [
            ("access-1".to_owned(), None, false),
            ("access-2".to_owned(), Some("draft-1".to_owned()), false),
        ]
    );

    let f = fixture(FULL, vec![refused.clone(), refused]).await;
    let state = f.service.send_draft(f.id, f.revision, 2_000).await.unwrap();
    assert_eq!(state, OutgoingState::Failed);
    assert_eq!(row(&f).error_code.as_deref(), Some("unauthorized"));
    assert_eq!(calls(&f).len(), 2);
}

#[tokio::test]
async fn other_failures_are_not_retried() {
    let failure = SendFailure::Rejected {
        code: "http_400".into(),
    };
    let f = fixture(FULL, vec![SendOutcome::Failed(failure)]).await;
    let state = f.service.send_draft(f.id, f.revision, 2_000).await.unwrap();
    assert_eq!(state, OutgoingState::Failed);
    assert_eq!(calls(&f).len(), 1);
}

#[tokio::test]
async fn missing_send_permission_never_reaches_the_sender() {
    let f = fixture("Mail.ReadWrite", vec![]).await;
    let state = f.service.send_draft(f.id, f.revision, 2_000).await.unwrap();
    assert_eq!(state, OutgoingState::Failed);
    assert_eq!(row(&f).error_code.as_deref(), Some("missing_permission"));
    assert!(calls(&f).is_empty());
}

#[tokio::test]
async fn unknown_is_only_sent_again_on_request_and_stays_unknown_on_failure() {
    let unknown = SendOutcome::Unknown {
        code: "network".into(),
    };
    let not_sent = SendOutcome::Failed(SendFailure::NotSent {
        code: "connect".into(),
    });
    let f = fixture(FULL, vec![unknown, not_sent]).await;
    let state = f.service.send_draft(f.id, f.revision, 2_000).await.unwrap();
    assert_eq!(state, OutgoingState::Unknown);
    assert!(matches!(
        f.service.send_draft(f.id, f.revision, 3_000).await,
        Err(SendError::Conflict)
    ));
    assert_eq!(f.service.check_status(f.id, 3_000).await.unwrap(), state);
    assert_eq!(calls(&f).len(), 1);

    let state = f.service.send_again(f.id, f.revision, 4_000).await.unwrap();
    assert_eq!(state, OutgoingState::Unknown);
    assert_eq!(row(&f).error_code.as_deref(), Some("connect"));
    assert!(calls(&f)[1].2);

    *f.sender.status.lock().unwrap() = Some(OutgoingState::Sent);
    let state = f.service.check_status(f.id, 5_000).await.unwrap();
    assert_eq!(state, OutgoingState::Sent);
    assert_eq!(calls(&f).len(), 2);
}
