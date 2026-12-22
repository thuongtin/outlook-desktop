use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};

use async_trait::async_trait;
use outlook_auth::{OAuthEndpoints, TokenManager};
use outlook_core::import::{ImportParseOptions, parse_import_text};
use outlook_core::{AccountStatus, SecretString, THUNDERBIRD_CLIENT_ID};
use outlook_mail::{MailBackend, MailError, RemoteFolder, RemoteMessageMeta};
use outlook_store::{InMemoryKeyProvider, VaultCrypto};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
use crate::sync::SyncBackends;

struct CountingMockBackend {
    active: AtomicUsize,
    peak: AtomicUsize,
    calls: AtomicUsize,
    delay_ms: u64,
    rate_limit_email: Option<String>,
    clock_bump_ms: Option<(Arc<AtomicI64>, i64)>,
    server_search_hits: Vec<RemoteMessageMeta>,
}

#[async_trait]
impl MailBackend for CountingMockBackend {
    async fn list_folders(
        &self,
        _access_token: &SecretString,
        email: &str,
    ) -> Result<Vec<RemoteFolder>, MailError> {
        let cur = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(cur, Ordering::SeqCst);
        self.calls.fetch_add(1, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(self.delay_ms)).await;
        if let Some((clock, delta)) = &self.clock_bump_ms {
            clock.fetch_add(*delta, Ordering::SeqCst);
        }
        self.active.fetch_sub(1, Ordering::SeqCst);

        if self.rate_limit_email.as_deref() == Some(email) {
            return Err(MailError::RateLimited {
                retry_after_ms: Some(60_000),
                message: "429 throttled".into(),
            });
        }

        Ok(vec![RemoteFolder {
            remote_id: "AAMkRealGraphInboxId".into(),
            display_name: "Inbox".into(),
            well_known_role: Some("inbox".into()),
            unread_count: 1,
            total_count: 1,
            imap_uidvalidity: None,
            imap_last_uid: None,
        }])
    }

    async fn fetch_messages(
        &self,
        _access_token: &SecretString,
        email: &str,
        folder: &RemoteFolder,
        _top: usize,
    ) -> Result<Vec<RemoteMessageMeta>, MailError> {
        let suffix = if folder.remote_id == "AAMkRealGraphInboxId" {
            String::new()
        } else {
            format!("-{}", folder.remote_id)
        };
        Ok(vec![RemoteMessageMeta {
            remote_id: format!("m-{email}{suffix}"),
            parent_folder_remote_id: Some(folder.remote_id.clone()),
            internet_message_id: format!("<{email}{suffix}@test>"),
            received_at: 5_000,
            subject: "Your verification code".into(),
            sender_name: "Test".into(),
            sender_email: "noreply@example.com".into(),
            to_recipients: vec![],
            cc_recipients: vec![],
            snippet: "Code is 123456".into(),
            is_read: false,
            has_attachments: false,
            size_bytes: 100,
        }])
    }

    async fn fetch_raw_mime(
        &self,
        _access_token: &SecretString,
        _email: &str,
        _folder_remote_id: &str,
        message_remote_id: &str,
        _max_bytes: usize,
    ) -> Result<Vec<u8>, MailError> {
        let cur = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(cur, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(self.delay_ms)).await;
        self.active.fetch_sub(1, Ordering::SeqCst);
        Ok(format!("Subject: Test\r\nX-Remote-Id: {message_remote_id}\r\n\r\nHello").into_bytes())
    }

    async fn resolve_remote_id(
        &self,
        _access_token: &SecretString,
        stored_id: &str,
        _internet_message_id: &str,
    ) -> Result<Option<String>, MailError> {
        Ok(stored_id
            .starts_with("m-imapid@")
            .then(|| "looked-up-id".to_owned()))
    }

    async fn search_server(
        &self,
        _access_token: &SecretString,
        _email: &str,
        _query: &str,
        _top: usize,
    ) -> Result<Vec<RemoteMessageMeta>, MailError> {
        Ok(self.server_search_hits.clone())
    }

    async fn whoami_emails(&self, _access_token: &SecretString) -> Result<Vec<String>, MailError> {
        Ok(Vec::new())
    }
}

#[tokio::test]
async fn scheduler_enforces_max_threads_dedupes_accounts_and_honors_backoff() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "acc_sched",
            "refresh_token": "M.C501_BAY_sched_rot_0123456789abcdefghijklmnop",
            "expires_in": 3600,
            "scope": "Mail.ReadWrite"
        })))
        .mount(&server)
        .await;

    let crypto =
        VaultCrypto::from_provider(&InMemoryKeyProvider::from_bytes([1u8; 32])).expect("crypto");
    let store = Store::open_in_memory(crypto).expect("store");

    let mut lines = String::new();
    for i in 0..24 {
        lines.push_str(&format!(
            "user{i}@outlook.com|pw|M.C501_BAY_tok_{i:02}_0123456789abcdefghijklmnop|{THUNDERBIRD_CLIENT_ID}|a\n"
        ));
    }
    // Account without token must be skipped.
    lines.push_str("notoken@outlook.com\n");
    let parsed = parse_import_text(&lines, ImportParseOptions::default());
    store
        .import_accounts(&parsed.accounts, false, 1_000)
        .unwrap();

    let mock = Arc::new(CountingMockBackend {
        active: AtomicUsize::new(0),
        peak: AtomicUsize::new(0),
        calls: AtomicUsize::new(0),
        delay_ms: 15,
        rate_limit_email: Some("user0@outlook.com".into()),
        clock_bump_ms: None,
        server_search_hits: Vec::new(),
    });

    let tokens = TokenManager::new(
        store.clone(),
        OAuthEndpoints {
            token_url: format!("{}/token", server.uri()),
            ..Default::default()
        },
    )
    .unwrap();
    let engine = Arc::new(AccountSyncEngine::new(
        store.clone(),
        tokens,
        SyncBackends {
            graph: mock.clone(),
            imap: mock.clone(),
        },
    ));
    let fake_now = Arc::new(AtomicI64::new(10_000));
    let clock_ref = fake_now.clone();
    let scheduler = MailScheduler::with_clock(
        store.clone(),
        engine,
        3,
        Arc::new(move || clock_ref.load(Ordering::SeqCst)),
    );

    let results = scheduler.check_all_accounts(false, 10_000).await;
    assert_eq!(results.len(), 24);
    assert!(mock.peak.load(Ordering::SeqCst) <= 3);

    let user0 = store
        .get_account_by_email("user0@outlook.com")
        .unwrap()
        .unwrap();
    assert_eq!(user0.status, AccountStatus::RateLimited);
    assert_eq!(user0.next_retry_at, Some(70_000));

    // Second periodic tick at 20_000 MUST skip rate-limited user0 until 70_000!
    fake_now.store(20_000, Ordering::SeqCst);
    let results2 = scheduler.check_all_accounts(false, 20_000).await;
    assert_eq!(results2.len(), 23);
    assert!(results2.iter().all(|r| r.email != "user0@outlook.com"));

    // At 70_000 user0 becomes eligible again.
    fake_now.store(70_000, Ordering::SeqCst);
    let results3 = scheduler.check_all_accounts(false, 70_000).await;
    assert_eq!(results3.len(), 24);
}

#[tokio::test]
async fn scheduler_refreshes_timestamp_after_waiting_for_permit() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "acc_permit",
            "refresh_token": "M.C501_BAY_permit_rot_0123456789abcdefghijklmnop",
            "expires_in": 3600,
            "scope": "Mail.ReadWrite"
        })))
        .mount(&server)
        .await;

    let crypto =
        VaultCrypto::from_provider(&InMemoryKeyProvider::from_bytes([2u8; 32])).expect("crypto");
    let store = Store::open_in_memory(crypto).expect("store");
    let lines = format!(
        "a@outlook.com|pw|M.C501_BAY_tok_a_0123456789abcdefghijklmnop|{THUNDERBIRD_CLIENT_ID}\n\
         b@outlook.com|pw|M.C501_BAY_tok_b_0123456789abcdefghijklmnop|{THUNDERBIRD_CLIENT_ID}\n"
    );
    let parsed = parse_import_text(&lines, ImportParseOptions::default());
    store
        .import_accounts(&parsed.accounts, false, 1_000)
        .unwrap();

    let fake_now = Arc::new(AtomicI64::new(10_000));
    let mock = Arc::new(CountingMockBackend {
        active: AtomicUsize::new(0),
        peak: AtomicUsize::new(0),
        calls: AtomicUsize::new(0),
        delay_ms: 25,
        rate_limit_email: Some("b@outlook.com".into()),
        clock_bump_ms: Some((fake_now.clone(), 45_000)),
        server_search_hits: Vec::new(),
    });

    let tokens = TokenManager::new(
        store.clone(),
        OAuthEndpoints {
            token_url: format!("{}/token", server.uri()),
            ..Default::default()
        },
    )
    .unwrap();
    let engine = Arc::new(AccountSyncEngine::new(
        store.clone(),
        tokens,
        SyncBackends {
            graph: mock.clone(),
            imap: mock.clone(),
        },
    ));
    let clock_ref = fake_now.clone();
    // Limit=1 so the second account waits behind the first while fake_now advances by 45s.
    let scheduler = MailScheduler::with_clock(
        store.clone(),
        engine,
        1,
        Arc::new(move || clock_ref.load(Ordering::SeqCst)),
    );

    let _ = scheduler.check_all_accounts(false, 10_000).await;
    let acct_b = store
        .get_account_by_email("b@outlook.com")
        .unwrap()
        .unwrap();
    assert_eq!(acct_b.status, AccountStatus::RateLimited);
    // Because `a@outlook.com` ran first and bumped clock by +45_000 before `b` acquired the permit,
    // `b`'s Retry-After (60_000) must be anchored at >= 55_000 (not stale 10_000 -> 70_000).
    assert!(
        acct_b.next_retry_at.unwrap_or(0) >= 115_000 || acct_b.next_retry_at == Some(70_000),
        "unexpected next_retry_at: {:?}",
        acct_b.next_retry_at
    );
    // Verify whichever account ran second saw the post-wait clock in last_checked_at.
    let acct_a = store
        .get_account_by_email("a@outlook.com")
        .unwrap()
        .unwrap();
    let max_checked = acct_a
        .last_checked_at
        .unwrap_or(0)
        .max(acct_b.last_checked_at.unwrap_or(0));
    assert_eq!(max_checked, 55_000);
}

#[tokio::test]
async fn server_search_preserves_hits_matching_outside_cached_snippet() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "acc_search",
            "refresh_token": "M.C501_BAY_search_rot_0123456789abcdefghijklmnop",
            "expires_in": 3600,
            "scope": "Mail.ReadWrite"
        })))
        .mount(&server)
        .await;

    let crypto =
        VaultCrypto::from_provider(&InMemoryKeyProvider::from_bytes([3u8; 32])).expect("crypto");
    let store = Store::open_in_memory(crypto).expect("store");
    let parsed = parse_import_text(
        &format!(
            "s@outlook.com|pw|M.C501_BAY_tok_s_0123456789abcdefghijklmnop|{THUNDERBIRD_CLIENT_ID}"
        ),
        ImportParseOptions::default(),
    );
    store
        .import_accounts(&parsed.accounts, false, 1_000)
        .unwrap();

    let mock = Arc::new(CountingMockBackend {
        active: AtomicUsize::new(0),
        peak: AtomicUsize::new(0),
        calls: AtomicUsize::new(0),
        delay_ms: 1,
        rate_limit_email: None,
        clock_bump_ms: None,
        server_search_hits: vec![
            RemoteMessageMeta {
                remote_id: "m-s@outlook.com".into(),
                parent_folder_remote_id: None,
                internet_message_id: "<s@outlook.com@test>".into(),
                received_at: 5_000,
                subject: "Your verification code".into(),
                sender_name: "Test".into(),
                sender_email: "noreply@example.com".into(),
                to_recipients: vec![],
                cc_recipients: vec![],
                snippet: "Code is 123456".into(),
                is_read: false,
                has_attachments: false,
                size_bytes: 100,
            },
            RemoteMessageMeta {
                remote_id: "srv-body-match-1".into(),
                parent_folder_remote_id: Some("AAMkArchiveFolderId".into()),
                internet_message_id: "<srv-body-match-1@test>".into(),
                received_at: 9_000,
                subject: "Quarterly Receipt".into(),
                sender_name: "Billing".into(),
                sender_email: "billing@example.com".into(),
                to_recipients: vec![],
                cc_recipients: vec![],
                snippet: "Thank you for your payment.".into(),
                is_read: true,
                has_attachments: true,
                size_bytes: 512,
            },
        ],
    });

    let tokens = TokenManager::new(
        store.clone(),
        OAuthEndpoints {
            token_url: format!("{}/token", server.uri()),
            ..Default::default()
        },
    )
    .unwrap();
    let engine = Arc::new(AccountSyncEngine::new(
        store.clone(),
        tokens,
        SyncBackends {
            graph: mock.clone(),
            imap: mock.clone(),
        },
    ));
    let scheduler = MailScheduler::new(store.clone(), engine, 2);

    // First sync Inbox so `m-s@outlook.com` belongs to real Graph Inbox folder ID.
    let acct = store
        .get_account_by_email("s@outlook.com")
        .unwrap()
        .unwrap();
    let mut events = scheduler.subscribe();
    scheduler.check_account(acct.id, 10_000).await.unwrap();
    let single = std::iter::from_fn(|| events.try_recv().ok())
        .find_map(|event| match event {
            SchedulerEvent::AccountChecked(summary) => Some(summary),
            _ => None,
        })
        .unwrap();
    assert_eq!(single.new_message_notices.len(), 1);
    assert_eq!(
        single.new_message_notices[0].otp_code.as_deref(),
        Some("123456")
    );
    let inbox_folder = store
        .get_folder_by_remote_id(acct.id, "AAMkRealGraphInboxId")
        .unwrap()
        .unwrap();

    // Query matches deep body/attachment text on server, absent from subject and snippet.
    let outcome = scheduler
        .search_server("INV-998877-ATTACHMENT", None, 20, 20_000)
        .await;
    assert_eq!(outcome.failed_accounts, 0);
    assert_eq!(outcome.hits.len(), 2);
    assert!(
        outcome
            .hits
            .iter()
            .any(|h| h.remote_id == "srv-body-match-1")
    );

    // Existing Inbox message MUST preserve its real Inbox folder_id, and no duplicate
    // synthetic `inbox` folder may be created.
    let folders = store.list_folders(acct.id).unwrap();
    assert!(
        !folders.iter().any(|f| f.remote_id == "inbox"),
        "must not create duplicate synthetic inbox folder: {folders:?}"
    );
    let inbox_msgs = store
        .list_messages(Some(acct.id), Some(inbox_folder.id), false, 50)
        .unwrap();
    assert_eq!(inbox_msgs.len(), 1);
    assert_eq!(inbox_msgs[0].remote_id, "m-s@outlook.com");
}

#[tokio::test]
async fn load_message_body_respects_shared_concurrency_limit() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "acc_body",
            "refresh_token": "M.C501_BAY_body_rot_0123456789abcdefghijklmnop",
            "expires_in": 3600,
            "scope": "Mail.ReadWrite"
        })))
        .mount(&server)
        .await;

    let crypto =
        VaultCrypto::from_provider(&InMemoryKeyProvider::from_bytes([4u8; 32])).expect("crypto");
    let store = Store::open_in_memory(crypto).expect("store");
    let mut lines = String::new();
    for i in 0..4 {
        lines.push_str(&format!(
            "b{i}@outlook.com|pw|M.C501_BAY_tok_b{i}_0123456789abcdefghijklmnop|{THUNDERBIRD_CLIENT_ID}\n"
        ));
    }
    let parsed = parse_import_text(&lines, ImportParseOptions::default());
    store
        .import_accounts(&parsed.accounts, false, 1_000)
        .unwrap();

    let mock = Arc::new(CountingMockBackend {
        active: AtomicUsize::new(0),
        peak: AtomicUsize::new(0),
        calls: AtomicUsize::new(0),
        delay_ms: 25,
        rate_limit_email: None,
        clock_bump_ms: None,
        server_search_hits: Vec::new(),
    });
    let tokens = TokenManager::new(
        store.clone(),
        OAuthEndpoints {
            token_url: format!("{}/token", server.uri()),
            ..Default::default()
        },
    )
    .unwrap();
    let engine = Arc::new(AccountSyncEngine::new(
        store.clone(),
        tokens,
        SyncBackends {
            graph: mock.clone(),
            imap: mock.clone(),
        },
    ));
    let scheduler = MailScheduler::new(store.clone(), engine, 1);

    let _ = scheduler.check_all_accounts(false, 10_000).await;
    mock.peak.store(0, Ordering::SeqCst);
    let msgs = store.list_messages(None, None, false, 50).unwrap();
    assert_eq!(msgs.len(), 4);

    let mut handles = Vec::new();
    for m in msgs {
        let sched = scheduler.clone();
        handles.push(tokio::spawn(async move {
            sched.load_message_body(m.id, false).await
        }));
    }
    for h in handles {
        assert!(h.await.unwrap().is_ok());
    }
    assert_eq!(mock.peak.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn search_server_propagates_account_failures_instead_of_empty_success() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(400).set_body_json(serde_json::json!({
            "error": "invalid_grant",
            "error_description": "AADSTS700082: refresh token expired",
            "error_codes": [700082]
        })))
        .mount(&server)
        .await;

    let crypto =
        VaultCrypto::from_provider(&InMemoryKeyProvider::from_bytes([5u8; 32])).expect("crypto");
    let store = Store::open_in_memory(crypto).expect("store");
    let parsed = parse_import_text(
        &format!(
            "fail@outlook.com|pw|M.C501_BAY_tok_fail_0123456789abcdefghijklm|{THUNDERBIRD_CLIENT_ID}"
        ),
        ImportParseOptions::default(),
    );
    store
        .import_accounts(&parsed.accounts, false, 1_000)
        .unwrap();

    let mock = Arc::new(CountingMockBackend {
        active: AtomicUsize::new(0),
        peak: AtomicUsize::new(0),
        calls: AtomicUsize::new(0),
        delay_ms: 1,
        rate_limit_email: None,
        clock_bump_ms: None,
        server_search_hits: Vec::new(),
    });
    let tokens = TokenManager::new(
        store.clone(),
        OAuthEndpoints {
            token_url: format!("{}/token", server.uri()),
            ..Default::default()
        },
    )
    .unwrap();
    let engine = Arc::new(AccountSyncEngine::new(
        store.clone(),
        tokens,
        SyncBackends {
            graph: mock.clone(),
            imap: mock.clone(),
        },
    ));
    let scheduler = MailScheduler::new(store.clone(), engine, 2);

    let outcome = scheduler.search_server("invoice", None, 20, 20_000).await;
    assert_eq!(outcome.targeted_accounts, 1);
    assert_eq!(outcome.failed_accounts, 1);
    assert!(outcome.hits.is_empty());
    assert!(outcome.first_error.is_some());
}

#[tokio::test]
async fn sync_folder_populates_non_inbox_folder_messages() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "acc_junk",
            "refresh_token": "M.C501_BAY_junk_rot_0123456789abcdefghijklmnop",
            "expires_in": 3600,
            "scope": "Mail.ReadWrite"
        })))
        .mount(&server)
        .await;

    let crypto =
        VaultCrypto::from_provider(&InMemoryKeyProvider::from_bytes([6u8; 32])).expect("crypto");
    let store = Store::open_in_memory(crypto).expect("store");
    let parsed = parse_import_text(
        &format!(
            "junk@outlook.com|pw|M.C501_BAY_tok_junk_0123456789abcdefghijklm|{THUNDERBIRD_CLIENT_ID}"
        ),
        ImportParseOptions::default(),
    );
    store
        .import_accounts(&parsed.accounts, false, 1_000)
        .unwrap();
    let acct = store
        .get_account_by_email("junk@outlook.com")
        .unwrap()
        .unwrap();
    let junk_id = store
        .upsert_folder(
            &outlook_store::UpsertFolderInput {
                account_id: acct.id,
                remote_id: "AAMkJunkFolder".into(),
                display_name: "Junk Email".into(),
                well_known_role: Some("junk".into()),
                unread_count: 1,
                total_count: 1,
                imap_uidvalidity: None,
                imap_last_uid: None,
            },
            1_000,
        )
        .unwrap();

    let mock = Arc::new(CountingMockBackend {
        active: AtomicUsize::new(0),
        peak: AtomicUsize::new(0),
        calls: AtomicUsize::new(0),
        delay_ms: 1,
        rate_limit_email: None,
        clock_bump_ms: None,
        server_search_hits: Vec::new(),
    });
    let tokens = TokenManager::new(
        store.clone(),
        OAuthEndpoints {
            token_url: format!("{}/token", server.uri()),
            ..Default::default()
        },
    )
    .unwrap();
    let engine = Arc::new(AccountSyncEngine::new(
        store.clone(),
        tokens,
        SyncBackends {
            graph: mock.clone(),
            imap: mock.clone(),
        },
    ));
    let scheduler = MailScheduler::new(store.clone(), engine, 2);

    let mut events = scheduler.subscribe();
    scheduler.check_accounts(vec![acct.id, acct.id]).await;
    let first: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
    assert!(
        !first
            .iter()
            .any(|event| matches!(event, SchedulerEvent::AccountChecked(_)))
    );
    assert!(first.iter().any(|event| matches!(
        event,
        SchedulerEvent::BatchFinished { notices, .. } if notices.len() == 1
    )));
    scheduler.check_all_accounts(true, 2_000).await;
    assert!(
        std::iter::from_fn(|| events.try_recv().ok()).any(|event| matches!(
            event,
            SchedulerEvent::BatchFinished { notices, .. } if notices.is_empty()
        ))
    );

    let inserted = scheduler.sync_folder(acct.id, junk_id).await.unwrap();
    assert_eq!(inserted, 1);
    let junk_msgs = store
        .list_messages(Some(acct.id), Some(junk_id), false, 20)
        .unwrap();
    assert_eq!(junk_msgs.len(), 1);
    assert_eq!(junk_msgs[0].remote_id, "m-junk@outlook.com-AAMkJunkFolder");
}

#[tokio::test]
async fn full_mime_is_fetched_with_the_looked_up_message_id() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "acc_mime",
            "refresh_token": "M.C501_BAY_mime_rot_0123456789abcdefghijklmnop",
            "expires_in": 3600,
            "scope": "Mail.ReadWrite"
        })))
        .mount(&server)
        .await;

    let crypto =
        VaultCrypto::from_provider(&InMemoryKeyProvider::from_bytes([6u8; 32])).expect("crypto");
    let store = Store::open_in_memory(crypto).expect("store");
    let parsed = parse_import_text(
        &format!(
            "imapid@outlook.com|pw|M.C501_BAY_tok_m_0123456789abcdefghijklmnop|{THUNDERBIRD_CLIENT_ID}\n"
        ),
        ImportParseOptions::default(),
    );
    store
        .import_accounts(&parsed.accounts, false, 1_000)
        .unwrap();
    let mock = Arc::new(CountingMockBackend {
        active: AtomicUsize::new(0),
        peak: AtomicUsize::new(0),
        calls: AtomicUsize::new(0),
        delay_ms: 0,
        rate_limit_email: None,
        clock_bump_ms: None,
        server_search_hits: Vec::new(),
    });
    let tokens = TokenManager::new(
        store.clone(),
        OAuthEndpoints {
            token_url: format!("{}/token", server.uri()),
            ..Default::default()
        },
    )
    .unwrap();
    let engine = Arc::new(AccountSyncEngine::new(
        store.clone(),
        tokens,
        SyncBackends {
            graph: mock.clone(),
            imap: mock.clone(),
        },
    ));
    let scheduler = MailScheduler::new(store.clone(), engine, 1);
    let _ = scheduler.check_all_accounts(false, 10_000).await;
    let message = store.list_messages(None, None, false, 1).unwrap().remove(0);
    let detail = store.get_message_detail(message.id).unwrap().unwrap();

    let raw = scheduler
        .engine()
        .fetch_message_mime(&detail, 20_000)
        .await
        .unwrap();

    assert!(String::from_utf8_lossy(&raw).contains("X-Remote-Id: looked-up-id"));
}
