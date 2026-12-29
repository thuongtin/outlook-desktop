//! Exercise real Graph requests against loopback with synthetic SQLite stores.
use std::{collections::HashSet, sync::Arc};

use outlook_auth::{OAuthEndpoints, TokenManager};
use outlook_core::{
    THUNDERBIRD_CLIENT_ID,
    import::{ImportParseOptions, parse_import_text},
};
use outlook_mail::GraphBackend;
use outlook_store::{InMemoryKeyProvider, Store, VaultCrypto};
use serde_json::json;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path, query_param},
};

use crate::{AccountSyncEngine, MailScheduler, SchedulerEvent, SyncBackends};

fn vault() -> VaultCrypto {
    VaultCrypto::from_provider(&InMemoryKeyProvider::from_bytes([42; 32])).unwrap()
}

async fn setup(server: &MockServer) -> (MailScheduler, Store, i64) {
    setup_store(server, Store::open_in_memory(vault()).unwrap()).await
}

async fn setup_store(server: &MockServer, store: Store) -> (MailScheduler, Store, i64) {
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token":"fake", "expires_in":3600, "scope":"Mail.ReadWrite"
        })))
        .mount(server)
        .await;
    let inbox = json!({"id":"folder", "displayName":"Inbox"});
    for (endpoint, body) in [
        ("/me/mailFolders", json!({"value":[inbox]})),
        ("/me/mailFolders/inbox", inbox),
    ] {
        Mock::given(path(endpoint))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(server)
            .await;
    }
    let parsed = parse_import_text(
        &format!(
            "mock@outlook.com|pw|M.C501_BAY_mock_0123456789abcdefghijklmnopqrstuvwxyz|{THUNDERBIRD_CLIENT_ID}"
        ),
        ImportParseOptions::default(),
    );
    store
        .import_accounts(&parsed.accounts, false, 1000)
        .unwrap();
    let aid = store.list_accounts().unwrap()[0].id;
    let rule = store.create_rule("test", "{}", None, 1000).unwrap();
    store.set_rule_enabled(rule, true, 1000).unwrap();
    (scheduler_for(server, &store), store, aid)
}

fn scheduler_for(server: &MockServer, store: &Store) -> MailScheduler {
    let uri = server.uri();
    let tokens = TokenManager::new(
        store.clone(),
        OAuthEndpoints {
            token_url: format!("{uri}/token"),
            ..Default::default()
        },
    )
    .unwrap();
    let graph = Arc::new(GraphBackend::new(uri).unwrap());
    let engine = Arc::new(AccountSyncEngine::new(
        store.clone(),
        tokens,
        SyncBackends {
            graph: graph.clone(),
            imap: graph,
        },
    ));
    MailScheduler::with_clock(store.clone(), engine, 1, Arc::new(|| 5000))
}

const HEAD: &str = "/me/mailFolders/folder/messages";

fn seed_folder(store: &Store, account_id: i64, role: &str) -> i64 {
    store
        .upsert_folder(
            &outlook_store::UpsertFolderInput {
                account_id,
                remote_id: "folder".into(),
                display_name: role.into(),
                well_known_role: Some(role.into()),
                unread_count: 0,
                total_count: 0,
                imap_uidvalidity: None,
                imap_last_uid: None,
            },
            1000,
        )
        .unwrap()
}

#[tokio::test]
async fn first_history_head_is_silent_even_before_the_first_poll() {
    let server = MockServer::start().await;
    let (sched, store, aid) = setup(&server).await;
    let fid = seed_folder(&store, aid, "inbox");
    page(&server, HEAD, 0..25, None).await;
    let mut events = sched.subscribe();
    assert_eq!(sched.load_older(aid, fid, false).await.unwrap(), 25);
    assert!(store.due_rule_checks(5000, 100).unwrap().is_empty());
    let poll = sched.check_account(aid, 5000).await.unwrap();
    assert!(poll.ok && poll.new_message_notices.is_empty());
    assert_eq!(poll.new_messages, 0);
    assert!(
        !std::iter::from_fn(|| events.try_recv().ok())
            .any(|e| matches!(e, SchedulerEvent::FolderSynced(n) if !n.is_empty()))
    );
    assert!(store.due_rule_checks(5000, 100).unwrap().is_empty());
}

#[tokio::test]
async fn rescan_restart_and_reopened_head_deliver_new_mail_once_between_polls() {
    for action in ["rescan", "restart", "reopen", "select"] {
        let server = MockServer::start().await;
        let (sched, store, aid) = setup(&server).await;
        let mut first = json!({"value":[{"id":"seen","isRead":true}]});
        if action == "restart" {
            first["@odata.nextLink"] = json!(link(&server, 1));
            Mock::given(path("/more/1"))
                .respond_with(ResponseTemplate::new(500))
                .mount(&server)
                .await;
        }
        Mock::given(path(HEAD))
            .respond_with(ResponseTemplate::new(200).set_body_json(first))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        let head = json!({"@odata.nextLink":link(&server, 2),"value":[
            {"id":"new","subject":"Verification code 123456","receivedDateTime":"1970-01-01T00:00:04Z"},
            {"id":"seen","isRead":false}
        ]});
        Mock::given(path(HEAD))
            .respond_with(ResponseTemplate::new(200).set_body_json(head))
            .mount(&server)
            .await;
        // An actual continuation has the same timestamp as the late arrival.
        let older = json!({"value":[
            {"id":"historical","receivedDateTime":"1970-01-01T00:00:04Z"}
        ]});
        Mock::given(path("/more/2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(older))
            .mount(&server)
            .await;
        assert!(sched.check_account(aid, 5000).await.unwrap().ok);
        let fid = store.list_folders(aid).unwrap()[0].id;
        let existing = store.due_rule_checks(5000, 100).unwrap()[0].message_id;
        if action == "restart" {
            assert!(sched.load_older(aid, fid, false).await.is_err());
        }
        let sched = if action == "reopen" {
            scheduler_for(&server, &store)
        } else {
            sched
        };
        let mut events = sched.subscribe();
        let added = if action == "select" {
            sched.sync_folder(aid, fid).await
        } else {
            sched.load_older(aid, fid, action != "reopen").await
        };
        assert_eq!(added.unwrap(), 1, "{action}");
        assert_eq!(
            store
                .get_message_detail(existing)
                .unwrap()
                .unwrap()
                .summary
                .is_read,
            action != "select",
            "{action}"
        );
        assert_eq!(sched.load_older(aid, fid, true).await.unwrap(), 0);
        assert_eq!(sched.load_older(aid, fid, false).await.unwrap(), 1);
        let poll = sched.check_account(aid, 5000).await.unwrap();
        assert!(poll.ok && poll.new_message_notices.is_empty());
        assert_eq!(poll.new_messages, 0);
        let notices: Vec<_> = std::iter::from_fn(|| events.try_recv().ok())
            .filter_map(|e| {
                if let SchedulerEvent::FolderSynced(n) = e {
                    Some(n)
                } else {
                    None
                }
            })
            .flatten()
            .collect();
        assert_eq!(notices.len(), 1, "{action}");
        assert_eq!(notices[0].message_key, "remote:new");
        assert_eq!(notices[0].otp_code.as_deref(), Some("123456"));
        let due = store.due_rule_checks(5000, 100).unwrap();
        assert_eq!(due.len(), 2, "{action}");
        assert_eq!(due[0].message_id, existing);
        assert_eq!(
            store
                .get_message_detail(due[1].message_id)
                .unwrap()
                .unwrap()
                .summary
                .remote_id,
            "new"
        );
    }
}

#[tokio::test]
async fn refresh_updates_inbox_and_junk_metadata_but_history_preserves_it() {
    for role in ["inbox", "junk"] {
        let server = MockServer::start().await;
        let (sched, store, aid) = setup(&server).await;
        let fid = seed_folder(&store, aid, role);
        store.mark_account_checked(aid, 5000, true).unwrap();
        for (subject, read) in [("s1", false), ("s2", true), ("stale", false)] {
            let body = json!({"value":[{"id":"m","subject":subject,"isRead":read,
                "receivedDateTime":"1970-01-01T00:00:04Z"}]});
            Mock::given(path(HEAD))
                .respond_with(ResponseTemplate::new(200).set_body_json(body))
                .up_to_n_times(1)
                .mount(&server)
                .await;
        }
        let mut events = sched.subscribe();
        for (step, expected) in [(0, ("s1", false)), (1, ("s2", true)), (2, ("s2", true))] {
            let inserted = if step == 2 {
                sched.load_older(aid, fid, true).await
            } else {
                sched.sync_folder(aid, fid).await
            };
            assert_eq!(inserted.unwrap(), usize::from(step == 0));
            let rows = store
                .list_messages(Some(aid), Some(fid), false, 10)
                .unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(
                (rows[0].subject.as_str(), rows[0].is_read),
                expected,
                "{role}"
            );
            assert_eq!(store.due_rule_checks(5000, 10).unwrap().len(), 1);
        }
        let count: usize = std::iter::from_fn(|| events.try_recv().ok())
            .map(|e| match e {
                SchedulerEvent::FolderSynced(n) => n.len(),
                _ => 0,
            })
            .sum();
        assert_eq!(count, usize::from(role == "inbox"));
    }
}

#[tokio::test]
async fn concurrent_poll_refresh_and_restart_claim_each_remote_id_once() {
    let server = MockServer::start().await;
    let (sched, store, aid) = setup(&server).await;
    sched.set_max_concurrent_threads(3);
    let body = json!({"value":[
        {"id":"a","receivedDateTime":"1970-01-01T00:00:04Z"},
        {"id":"b","receivedDateTime":"1970-01-01T00:00:04Z"}
    ]});
    Mock::given(path(HEAD))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(&server)
        .await;
    let fid = seed_folder(&store, aid, "inbox");
    store.mark_account_checked(aid, 5000, true).unwrap();
    let mut events = sched.subscribe();
    let (poll, refresh, restart) = tokio::join!(
        sched.check_account(aid, 5000),
        sched.sync_folder(aid, fid),
        sched.load_older(aid, fid, true),
    );
    let poll = poll.unwrap();
    assert!(poll.ok);
    assert_eq!(poll.new_messages + refresh.unwrap() + restart.unwrap(), 2);
    let mut keys: Vec<_> = std::iter::from_fn(|| events.try_recv().ok())
        .flat_map(|e| match e {
            SchedulerEvent::FolderSynced(n) => n,
            SchedulerEvent::AccountChecked(s) => s.new_message_notices,
            _ => vec![],
        })
        .map(|n| n.message_key)
        .collect();
    keys.sort();
    assert_eq!(keys, ["remote:a", "remote:b"]);
    assert_eq!(store.due_rule_checks(5000, 10).unwrap().len(), 2);
    assert_eq!(
        sched.check_account(aid, 5000).await.unwrap().new_messages,
        0
    );
}

#[tokio::test]
async fn junk_head_queues_arrivals_without_native_notices() {
    let server = MockServer::start().await;
    let (sched, store, aid) = setup(&server).await;
    let fid = seed_folder(&store, aid, "junk");
    store.mark_account_checked(aid, 4000, true).unwrap();
    page(&server, HEAD, [1], Some(&link(&server, 1))).await;
    page(&server, "/more/1", [2], None).await;
    let mut events = sched.subscribe();
    for _ in 0..2 {
        assert_eq!(sched.load_older(aid, fid, false).await.unwrap(), 1);
    }
    assert_eq!(store.due_rule_checks(5000, 100).unwrap().len(), 1);
    assert!(
        !std::iter::from_fn(|| events.try_recv().ok())
            .any(|e| matches!(e, SchedulerEvent::FolderSynced(n) if !n.is_empty()))
    );
}

#[tokio::test]
async fn reopened_500_message_cache_advances_to_first_uncached_page_in_one_request() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("reopen.db");
    let (sched, store, aid) = setup_store(&server, Store::open(&db, vault()).unwrap()).await;
    assert_eq!(store.load_settings().unwrap().sync_top, 25);
    for index in 0..=20 {
        let url = if index == 0 {
            HEAD.into()
        } else {
            format!("/more/{index}")
        };
        let next = (index < 20).then(|| link(&server, index + 1));
        page(&server, &url, index * 25..(index + 1) * 25, next.as_deref()).await;
    }
    assert!(sched.check_account(aid, 5000).await.unwrap().ok);
    let fid = store.list_folders(aid).unwrap()[0].id;
    for _ in 1..20 {
        assert_eq!(sched.load_older(aid, fid, false).await.unwrap(), 25);
    }
    drop(sched);
    drop(store);
    let store = Store::open(&db, vault()).unwrap();
    let sched = scheduler_for(&server, &store);
    assert_eq!(sched.load_older(aid, fid, false).await.unwrap(), 25);
    assert!(sched.engine().history_complete(aid, fid));
    assert_eq!(
        store
            .get_messages_by_remote_ids(aid, &["m524".into()])
            .unwrap()
            .len(),
        1
    );
    assert_eq!(store.due_rule_checks(5000, 100).unwrap().len(), 25);
}

#[tokio::test]
async fn replay_budget_stops_unique_links_returning_only_duplicates() {
    let server = MockServer::start().await;
    let (sched, store, aid) = setup(&server).await;
    page(&server, HEAD, [0], Some(&link(&server, 1))).await;
    for i in 1..=32 {
        page(
            &server,
            &format!("/more/{i}"),
            [0],
            Some(&link(&server, i + 1)),
        )
        .await;
    }
    page(&server, "/more/33", [1], None).await;
    assert!(sched.check_account(aid, 5000).await.unwrap().ok);
    let fid = store.list_folders(aid).unwrap()[0].id;
    assert_eq!(sched.load_older(aid, fid, false).await.unwrap(), 0);
    assert!(!sched.engine().history_complete(aid, fid));
    assert_eq!(sched.load_older(aid, fid, false).await.unwrap(), 1);
}

#[tokio::test]
async fn history_429_blocks_retry_and_restart_until_deadline_then_resumes_same_cursor() {
    let server = MockServer::start().await;
    let (sched, store, aid) = setup(&server).await;
    page(&server, HEAD, [0], Some(&link(&server, 1))).await;
    Mock::given(path("/more/1"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "60"))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    page(&server, "/more/1", [1], None).await;
    assert!(sched.check_account(aid, 5000).await.unwrap().ok);
    let fid = store.list_folders(aid).unwrap()[0].id;
    assert!(sched.load_older(aid, fid, false).await.is_err());
    let account = store.get_account(aid).unwrap().unwrap();
    assert_eq!(account.status, outlook_core::AccountStatus::RateLimited);
    assert_eq!(account.last_error_code.as_deref(), Some("mail_429"));
    assert_eq!(account.next_retry_at, Some(65000));
    let count = server.received_requests().await.unwrap().len();
    for restart in [false, true] {
        assert!(sched.load_older(aid, fid, restart).await.is_err());
    }
    assert_eq!(server.received_requests().await.unwrap().len(), count);
    let later =
        MailScheduler::with_clock(store.clone(), sched.engine().clone(), 1, Arc::new(|| 65000));
    assert_eq!(later.load_older(aid, fid, false).await.unwrap(), 1);
    assert!(later.engine().history_complete(aid, fid));
}

async fn page(
    server: &MockServer,
    endpoint: &str,
    ids: impl IntoIterator<Item = usize>,
    next: Option<&str>,
) {
    let rows: Vec<_> = ids
        .into_iter()
        .map(|i| json!({"id":format!("m{i}"),"receivedDateTime":"2026-01-01T00:00:00Z"}))
        .collect();
    let mut body = json!({"value":rows});
    if let Some(link) = next {
        body["@odata.nextLink"] = json!(link);
    }
    let route = Mock::given(method("GET")).and(path(endpoint));
    let route = if endpoint == HEAD {
        route.and(query_param("$top", "25"))
    } else {
        route.and(query_param("opaque", "a+b/c="))
    };
    route
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(server)
        .await;
}

fn link(server: &MockServer, index: usize) -> String {
    format!("{}/more/{index}?opaque=a%2Bb%2Fc%3D", server.uri())
}

#[tokio::test]
async fn graph_reads_zero_exact_one_over_and_many_pages_without_gaps() {
    for total in [0usize, 25, 26, 76, 526] {
        let server = MockServer::start().await;
        let (scheduler, store, aid) = setup(&server).await;
        let pages = total.div_ceil(25).max(1);
        for index in 0..pages {
            let endpoint = if index == 0 {
                HEAD.to_owned()
            } else {
                format!("/more/{index}")
            };
            let next = (index + 1 < pages).then(|| link(&server, index + 1));
            page(
                &server,
                &endpoint,
                index * 25..total.min((index + 1) * 25),
                next.as_deref(),
            )
            .await;
        }
        let summary = scheduler.check_account(aid, 5000).await.unwrap();
        assert!(summary.ok, "{:?}", summary.error_message);
        assert_eq!(summary.fetched, total.min(25));
        let fid = store.list_folders(aid).unwrap()[0].id;
        for _ in 1..pages {
            assert!(!scheduler.engine().history_complete(aid, fid));
            scheduler.load_older(aid, fid, false).await.unwrap();
        }
        assert!(scheduler.engine().history_complete(aid, fid));
        assert_eq!(scheduler.load_older(aid, fid, false).await.unwrap(), 0);
        // An older page must not produce notifications for historical mail.
        assert_eq!(
            store.due_rule_checks(5000, 100).unwrap().len(),
            total.min(25)
        );
        let mut before = None;
        let mut ids = HashSet::new();
        loop {
            let rows = store
                .list_message_page(None, None, false, true, before, 100)
                .unwrap();
            let Some(last) = rows.last() else { break };
            before = Some((last.received_at, last.id));
            for row in rows {
                assert!(ids.insert(row.remote_id));
            }
        }
        assert_eq!(ids, (0..total).map(|i| format!("m{i}")).collect());
    }
}

#[tokio::test]
async fn failed_page_is_retryable_and_refresh_preserves_progress_across_overlap_and_empty_page() {
    let server = MockServer::start().await;
    let (scheduler, store, aid) = setup(&server).await;
    page(&server, HEAD, 0..25, Some(&link(&server, 1))).await;
    Mock::given(path("/more/1"))
        .respond_with(ResponseTemplate::new(500))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    page(&server, "/more/1", [24, 25, 25], Some(&link(&server, 2))).await;
    page(&server, "/more/2", [], Some(&link(&server, 3))).await;
    page(&server, "/more/3", [26], None).await;
    assert!(scheduler.check_account(aid, 5000).await.unwrap().ok);
    let fid = store.list_folders(aid).unwrap()[0].id;
    assert!(scheduler.load_older(aid, fid, false).await.is_err());
    assert_eq!(
        store.list_messages(None, None, false, 50).unwrap().len(),
        25
    );
    assert_eq!(scheduler.load_older(aid, fid, false).await.unwrap(), 1);
    assert!(scheduler.check_account(aid, 5000).await.unwrap().ok);
    assert_eq!(scheduler.load_older(aid, fid, false).await.unwrap(), 0);
    assert_eq!(scheduler.load_older(aid, fid, false).await.unwrap(), 1);
    assert!(scheduler.engine().history_complete(aid, fid));
    assert_eq!(
        store.list_messages(None, None, false, 50).unwrap().len(),
        27
    );
    assert_eq!(store.due_rule_checks(5000, 100).unwrap().len(), 25);
}

#[tokio::test]
async fn cross_origin_and_cyclic_next_links_cannot_be_followed() {
    let server = MockServer::start().await;
    let foreign = MockServer::start().await;
    let (scheduler, store, aid) = setup(&server).await;
    page(&server, HEAD, [0], Some(&link(&server, 1))).await;
    Mock::given(path("/more/1"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"value":[], "@odata.nextLink":foreign.uri()})),
        )
        .up_to_n_times(1)
        .mount(&server)
        .await;
    page(&server, "/more/1", [1], Some(&link(&server, 2))).await;
    page(&server, "/more/2", [2], Some(&link(&server, 1))).await;
    assert!(scheduler.check_account(aid, 5000).await.unwrap().ok);
    let fid = store.list_folders(aid).unwrap()[0].id;
    assert!(scheduler.load_older(aid, fid, false).await.is_err());
    assert!(foreign.received_requests().await.unwrap().is_empty());
    scheduler.load_older(aid, fid, false).await.unwrap();
    assert!(scheduler.load_older(aid, fid, false).await.is_err());
    scheduler.load_older(aid, fid, true).await.unwrap();
    assert!(!scheduler.engine().history_complete(aid, fid));
}

#[tokio::test]
async fn graph_retries_unauthorized_and_transient_pages_at_the_same_opaque_url() {
    let server = MockServer::start().await;
    let (scheduler, store, aid) = setup(&server).await;
    page(&server, HEAD, [0], Some(&link(&server, 1))).await;
    for status in [401, 429, 503] {
        Mock::given(path("/more/1"))
            .and(query_param("opaque", "a+b/c="))
            .respond_with(ResponseTemplate::new(status).insert_header("retry-after", "0"))
            .up_to_n_times(1)
            .expect(1)
            .mount(&server)
            .await;
    }
    page(&server, "/more/1", [1], None).await;
    assert!(scheduler.check_account(aid, 5000).await.unwrap().ok);
    let fid = store.list_folders(aid).unwrap()[0].id;
    assert_eq!(scheduler.load_older(aid, fid, false).await.unwrap(), 1);
    assert!(scheduler.engine().history_complete(aid, fid));
    assert_eq!(store.list_messages(None, None, false, 50).unwrap().len(), 2);
}
