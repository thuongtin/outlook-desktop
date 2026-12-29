use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use outlook_auth::{OAuthEndpoints, TokenManager};
use outlook_core::import::{ImportParseOptions, parse_import_text};
use outlook_core::{AccountStatus, CheckSummary, SecretString, THUNDERBIRD_CLIENT_ID};
use outlook_mail::{MailBackend, MailError, RemoteFolder, RemoteMessageMeta};
use outlook_store::{InMemoryKeyProvider, Store, VaultCrypto};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::sync::{AccountSyncEngine, SyncBackends};

const NOW: i64 = 1_000_000;

#[derive(Clone, Copy)]
enum Failure {
    Unauthorized,
    Throttled,
    Server,
}

#[derive(Default)]
struct Mailbox {
    has_junk: bool,
    inbox: Vec<RemoteMessageMeta>,
    junk: Vec<RemoteMessageMeta>,
    junk_failure: Option<Failure>,
}

#[derive(Default)]
struct Backend {
    mailbox: Mutex<Mailbox>,
    junk_fetches: AtomicUsize,
}

fn remote_folder(id: &str, role: Option<&str>) -> RemoteFolder {
    RemoteFolder {
        remote_id: id.into(),
        display_name: id.into(),
        well_known_role: role.map(Into::into),
        unread_count: 0,
        total_count: 0,
        imap_uidvalidity: None,
        imap_last_uid: None,
    }
}

fn meta(remote_id: &str, message_id: &str, code: &str) -> RemoteMessageMeta {
    RemoteMessageMeta {
        remote_id: remote_id.into(),
        parent_folder_remote_id: None,
        internet_message_id: format!("<{message_id}@test>"),
        received_at: 5_000,
        subject: "Your verification code".into(),
        sender_name: "Test".into(),
        sender_email: "noreply@example.com".into(),
        to_recipients: vec![],
        cc_recipients: vec![],
        snippet: format!("Code is {code}"),
        is_read: false,
        has_attachments: false,
        size_bytes: 1,
    }
}

#[async_trait]
impl MailBackend for Backend {
    async fn list_folders(
        &self,
        _token: &SecretString,
        _email: &str,
    ) -> Result<Vec<RemoteFolder>, MailError> {
        let mut folders = vec![
            remote_folder("inbox", Some("inbox")),
            remote_folder("archive", Some("archive")),
        ];
        if self.mailbox.lock().unwrap().has_junk {
            folders.push(remote_folder("junk", Some("junk")));
        }
        Ok(folders)
    }

    async fn fetch_messages(
        &self,
        _token: &SecretString,
        _email: &str,
        folder: &RemoteFolder,
        _top: usize,
    ) -> Result<Vec<RemoteMessageMeta>, MailError> {
        let mailbox = self.mailbox.lock().unwrap();
        match folder.remote_id.as_str() {
            "inbox" => Ok(mailbox.inbox.clone()),
            "junk" => {
                self.junk_fetches.fetch_add(1, Ordering::SeqCst);
                match mailbox.junk_failure {
                    None => Ok(mailbox.junk.clone()),
                    Some(Failure::Unauthorized) => {
                        Err(MailError::Unauthorized("secret server text".into()))
                    }
                    Some(Failure::Throttled) => Err(MailError::RateLimited {
                        retry_after_ms: Some(60_000),
                        message: "secret server text".into(),
                    }),
                    Some(Failure::Server) => Err(MailError::Http {
                        status: 500,
                        code: "boom".into(),
                        message: "secret server text".into(),
                    }),
                }
            }
            other => panic!("unexpected folder fetch: {other}"),
        }
    }

    async fn fetch_raw_mime(
        &self,
        _token: &SecretString,
        _email: &str,
        _folder_remote_id: &str,
        _message_remote_id: &str,
        _max_bytes: usize,
    ) -> Result<Vec<u8>, MailError> {
        unreachable!("a check does not download bodies")
    }

    async fn search_server(
        &self,
        _token: &SecretString,
        _email: &str,
        _query: &str,
        _top: usize,
    ) -> Result<Vec<RemoteMessageMeta>, MailError> {
        unreachable!("a check does not search")
    }

    async fn whoami_emails(&self, _token: &SecretString) -> Result<Vec<String>, MailError> {
        Ok(Vec::new())
    }
}

struct World {
    server: MockServer,
    store: Store,
    backend: Arc<Backend>,
    engine: AccountSyncEngine,
    account: i64,
}

impl World {
    async fn new(mailbox: Mailbox) -> Self {
        Self::with_scope(mailbox, "Mail.ReadWrite").await
    }

    async fn with_scope(mailbox: Mailbox, scope: &str) -> Self {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "acc_junk_check",
                "refresh_token": "M.C501_BAY_junkcheck_rot_0123456789abcdefghijklmnop",
                "expires_in": 3600,
                "scope": scope
            })))
            .mount(&server)
            .await;
        let crypto =
            VaultCrypto::from_provider(&InMemoryKeyProvider::from_bytes([3u8; 32])).unwrap();
        let store = Store::open_in_memory(crypto).unwrap();
        let parsed = parse_import_text(
            &format!(
                "a@outlook.com|pw|M.C501_BAY_tok_j_0123456789abcdefghijklmnop|{THUNDERBIRD_CLIENT_ID}"
            ),
            ImportParseOptions::default(),
        );
        store
            .import_accounts(&parsed.accounts, false, 1_000)
            .unwrap();
        let account = store.list_accounts().unwrap()[0].id;
        let tokens = TokenManager::new(
            store.clone(),
            OAuthEndpoints {
                token_url: format!("{}/token", server.uri()),
                ..Default::default()
            },
        )
        .unwrap();
        let backend = Arc::new(Backend {
            mailbox: Mutex::new(mailbox),
            ..Default::default()
        });
        let engine = AccountSyncEngine::new(
            store.clone(),
            tokens,
            SyncBackends {
                graph: backend.clone(),
                imap: backend.clone(),
            },
        );
        Self {
            server,
            store,
            backend,
            engine,
            account,
        }
    }

    async fn check(&self) -> CheckSummary {
        self.engine.sync_account(self.account, 20, NOW).await
    }

    fn account(&self) -> outlook_core::Account {
        self.store.get_account(self.account).unwrap().unwrap()
    }

    /// `(remote_id, folder role)` of every stored message.
    fn stored(&self) -> Vec<(String, String)> {
        let folders = self.store.list_folders(self.account).unwrap();
        let mut out: Vec<_> = self
            .store
            .list_messages(None, None, false, 50)
            .unwrap()
            .into_iter()
            .map(|m| {
                let role = folders
                    .iter()
                    .find(|f| f.id == m.folder_id)
                    .and_then(|f| f.well_known_role.clone())
                    .unwrap_or_default();
                (m.remote_id, role)
            })
            .collect();
        out.sort();
        out
    }
}

fn both() -> Mailbox {
    Mailbox {
        has_junk: true,
        inbox: vec![meta("i1", "inbox-mail", "111111")],
        junk: vec![meta("j1", "junk-mail", "222222")],
        junk_failure: None,
    }
}

fn pair(remote_id: &str, role: &str) -> (String, String) {
    (remote_id.into(), role.into())
}

#[tokio::test]
async fn new_imap_uids_with_an_old_date_are_claimed_once_in_inbox_and_junk() {
    let w = World::with_scope(
        Mailbox {
            has_junk: true,
            inbox: vec![meta("inbox:77:101", "baseline", "111111")],
            ..Default::default()
        },
        "https://outlook.office.com/IMAP.AccessAsUser.All offline_access",
    )
    .await;
    assert!(w.check().await.ok);
    assert_eq!(w.account().protocol, outlook_core::ProtocolKind::Imap);
    let rule = w.store.create_rule("test", "{}", None, 1000).unwrap();
    w.store.set_rule_enabled(rule, true, 1000).unwrap();
    {
        let mut mailbox = w.backend.mailbox.lock().unwrap();
        // Both carry the same old Date as UID 101.
        mailbox
            .inbox
            .insert(0, meta("inbox:77:102", "late", "222222"));
        mailbox.junk.push(meta("junk:77:102", "junk", "333333"));
    }
    for role in ["inbox", "junk"] {
        let fid = w
            .store
            .get_folder_by_remote_id(w.account, role)
            .unwrap()
            .unwrap()
            .id;
        let page = w
            .engine
            .folder_page(
                w.account,
                fid,
                20,
                NOW,
                crate::sync::history::FolderRequest::Restart,
            )
            .await
            .unwrap();
        assert_eq!(page.inserted, 1);
        assert_eq!(page.notices.len(), usize::from(role == "inbox"));
    }
    let checks = w.store.due_rule_checks(NOW, 10).unwrap();
    assert_eq!(checks.len(), 2);
    for item in checks {
        w.store
            .finish_rule_check(item.message_id, None, |_| unreachable!(), NOW)
            .unwrap();
    }
    let poll = w.check().await;
    assert!(poll.ok && poll.new_messages == 0 && poll.new_message_notices.is_empty());
    assert!(w.store.due_rule_checks(NOW, 10).unwrap().is_empty());
}

#[tokio::test]
async fn junk_is_stored_without_counting_as_new_mail_or_code() {
    let w = World::new(both()).await;
    let summary = w.check().await;
    assert!(summary.ok);
    assert_eq!((summary.fetched, summary.new_messages), (1, 1));
    assert_eq!(summary.new_otp_codes, ["111111"]);
    assert_eq!(summary.new_message_notices.len(), 1);
    assert_eq!(
        summary.new_message_notices[0].message_key,
        "internet:<inbox-mail@test>"
    );
    assert_eq!(w.stored(), [pair("i1", "inbox"), pair("j1", "junk")]);
    assert_eq!(w.account().last_error_code, None);
}

#[tokio::test]
async fn an_account_without_junk_is_left_alone() {
    let w = World::new(Mailbox {
        has_junk: false,
        ..both()
    })
    .await;
    let summary = w.check().await;
    assert!(summary.ok);
    assert_eq!(summary.status, AccountStatus::Ok);
    assert_eq!(w.backend.junk_fetches.load(Ordering::SeqCst), 0);
    assert_eq!(w.stored(), [pair("i1", "inbox")]);
    assert_eq!(w.account().last_error_code, None);
}

#[tokio::test]
async fn a_junk_failure_keeps_the_inbox_and_is_retried_next_check() {
    for (failure, code) in [
        (Failure::Server, "junk_graph_500"),
        (Failure::Unauthorized, "junk_mail_401"),
    ] {
        let w = World::new(Mailbox {
            junk_failure: Some(failure),
            ..both()
        })
        .await;
        let summary = w.check().await;
        assert!(summary.ok);
        assert_eq!(summary.status, AccountStatus::Ok);
        assert_eq!(summary.new_message_notices.len(), 1);
        assert_eq!(w.stored(), [pair("i1", "inbox")]);
        let account = w.account();
        assert_eq!(account.status, AccountStatus::Ok);
        assert_eq!(account.last_error_code.as_deref(), Some(code));
        assert_eq!(
            account.last_error_message.as_deref(),
            Some("Could not check the Junk folder")
        );
        // No forced token refresh and no retry inside the same check.
        assert_eq!(w.server.received_requests().await.unwrap().len(), 1);
        assert_eq!(w.backend.junk_fetches.load(Ordering::SeqCst), 1);

        w.backend.mailbox.lock().unwrap().junk_failure = None;
        assert!(w.check().await.ok);
        assert_eq!(w.stored(), [pair("i1", "inbox"), pair("j1", "junk")]);
        assert_eq!(w.account().last_error_code, None);
    }
}

#[tokio::test]
async fn junk_throttling_holds_the_account_back_for_retry_after() {
    let w = World::new(Mailbox {
        junk_failure: Some(Failure::Throttled),
        ..both()
    })
    .await;
    let summary = w.check().await;
    assert!(summary.ok);
    assert_eq!(summary.status, AccountStatus::RateLimited);
    assert_eq!(summary.new_message_notices.len(), 1);
    assert_eq!(w.stored(), [pair("i1", "inbox")]);
    let account = w.account();
    assert_eq!(account.status, AccountStatus::RateLimited);
    assert_eq!(account.next_retry_at, Some(NOW + 60_000));
    assert_eq!(account.last_error_code.as_deref(), Some("junk_mail_429"));
}

#[tokio::test]
async fn mail_rescued_from_junk_still_gets_its_inbox_notice() {
    let w = World::new(Mailbox {
        inbox: vec![],
        ..both()
    })
    .await;
    assert!(w.check().await.new_message_notices.is_empty());
    {
        let mut mailbox = w.backend.mailbox.lock().unwrap();
        mailbox.junk.clear();
        mailbox.inbox = vec![meta("i9", "junk-mail", "222222")];
    }
    assert_eq!(w.check().await.new_message_notices.len(), 1);
}

#[tokio::test]
async fn a_folder_once_guessed_as_junk_loses_the_role() {
    let w = World::new(both()).await;
    let guessed = w
        .store
        .upsert_folder(
            &outlook_store::UpsertFolderInput {
                account_id: w.account,
                remote_id: "user-spam".into(),
                display_name: "Spam".into(),
                well_known_role: Some("junk".into()),
                unread_count: 0,
                total_count: 0,
                imap_uidvalidity: None,
                imap_last_uid: None,
            },
            1_000,
        )
        .unwrap();
    w.check().await;
    let folders = w.store.list_folders(w.account).unwrap();
    let junk: Vec<_> = folders
        .iter()
        .filter(|f| f.well_known_role.as_deref() == Some("junk"))
        .map(|f| f.remote_id.as_str())
        .collect();
    assert_eq!(junk, ["junk"]);
    assert!(folders.iter().any(|f| f.id == guessed));
}
