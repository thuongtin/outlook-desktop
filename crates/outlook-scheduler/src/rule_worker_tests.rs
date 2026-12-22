use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};

use outlook_core::import::{ImportParseOptions, parse_import_text};
use outlook_core::rules::{RuleField, RuleNode, RuleOp};
use outlook_core::{EmailAddress, THUNDERBIRD_CLIENT_ID};
use outlook_store::{
    InMemoryKeyProvider, NewStoredMessage, UpdateMessageBodyInput, UpsertFolderInput, VaultCrypto,
};
use proptest::prelude::*;

use super::*;

const T0: i64 = 1_000_000_000_000;
const EMAIL: &str = "Seller@outlook.com";

fn crypto() -> VaultCrypto {
    VaultCrypto::from_provider(&InMemoryKeyProvider::from_bytes([7u8; 32])).unwrap()
}

fn add_account(store: &Store, now: i64) -> i64 {
    let line =
        format!("{EMAIL}|pw|M.C501_BAY_tok_r_0123456789abcdefghijklmnop|{THUNDERBIRD_CLIENT_ID}");
    let parsed = parse_import_text(&line, ImportParseOptions::default());
    store.import_accounts(&parsed.accounts, false, now).unwrap();
    store.list_accounts().unwrap()[0].id
}

fn folder(store: &Store, account_id: i64, role: &str) -> i64 {
    store
        .upsert_folder(
            &UpsertFolderInput {
                account_id,
                remote_id: role.into(),
                display_name: role.into(),
                well_known_role: (role != "other").then(|| role.into()),
                unread_count: 0,
                total_count: 0,
                imap_uidvalidity: None,
                imap_last_uid: None,
            },
            T0,
        )
        .unwrap()
}

#[derive(Debug, Clone)]
struct Mail {
    remote_id: String,
    message_id: String,
    subject: String,
    received_at: i64,
}

fn mail(n: usize) -> Mail {
    Mail {
        remote_id: format!("r{n}"),
        message_id: format!("<m{n}@example.com>"),
        subject: format!("Item sold #{n}"),
        received_at: T0 + 1_000 + n as i64,
    }
}

fn insert(store: &Store, account_id: i64, folder_id: i64, mail: &Mail) {
    store
        .upsert_message_with_options(
            &NewStoredMessage {
                account_id,
                folder_id,
                remote_id: mail.remote_id.clone(),
                internet_message_id: mail.message_id.clone(),
                received_at: mail.received_at,
                first_seen_at: mail.received_at,
                subject: mail.subject.clone(),
                sender_name: "Market".into(),
                sender_email: "no-reply@market.test".into(),
                to_recipients: vec![EmailAddress {
                    name: String::new(),
                    address: EMAIL.into(),
                }],
                cc_recipients: Vec::new(),
                snippet: "snippet says sold".into(),
                otp_code: None,
                priority: "normal".into(),
                is_read: false,
                has_attachments: false,
                size_bytes: 1,
            },
            false,
        )
        .unwrap();
}

fn condition(field: RuleField, value: &str) -> RuleNode {
    RuleNode::Condition {
        field,
        op: RuleOp::Contains,
        value: value.into(),
    }
}

fn add_rule(store: &Store, name: &str, root: RuleNode, enabled_at: i64) -> i64 {
    let json = RuleDefinition { version: 1, root }.to_json().unwrap();
    let id = store.create_rule(name, &json, None, enabled_at).unwrap();
    store.set_rule_enabled(id, true, enabled_at).unwrap();
    id
}

fn sold_rule(store: &Store) -> i64 {
    add_rule(store, "Sale", condition(RuleField::Subject, "sold"), T0)
}

struct Policy {
    ready: AtomicBool,
    excerpt: bool,
}

impl NotificationPolicy for Policy {
    fn ready(&self) -> bool {
        self.ready.load(Ordering::SeqCst)
    }
    fn wants_excerpt(&self) -> bool {
        self.excerpt
    }
    fn payload(&self, mail: &MatchedMail<'_>) -> String {
        format!(
            "{}|{}|{}{}",
            mail.rule_names.join("+"),
            mail.subject,
            mail.body.unwrap_or(mail.snippet),
            if mail.in_junk { "|junk" } else { "" }
        )
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Fetch {
    #[default]
    Succeed,
    Fail,
    /// Stores the body and never returns, like an app killed right after.
    HangAfterStore,
}

struct Loader {
    store: Store,
    mode: Mutex<Fetch>,
    body: &'static str,
    calls: AtomicUsize,
}

#[async_trait]
impl BodyLoader for Loader {
    async fn load_body(&self, message_id: i64) -> Result<(), String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let mode = *self.mode.lock().unwrap();
        if mode == Fetch::Fail {
            return Err("offline".into());
        }
        self.store
            .update_message_body(&UpdateMessageBodyInput {
                message_id,
                to_recipients: Vec::new(),
                cc_recipients: Vec::new(),
                body_text: Some(self.body.into()),
                body_html_sanitized: None,
                raw_headers: None,
                attachments: Vec::new(),
                has_blocked_remote_images: false,
                raw_mime_sha256: "x".into(),
                size_bytes: 1,
                otp_code: None,
            })
            .unwrap();
        if mode == Fetch::HangAfterStore {
            std::future::pending::<()>().await;
        }
        Ok(())
    }
}

struct World {
    store: Store,
    account: i64,
    inbox: i64,
    now: Arc<AtomicI64>,
    loader: Arc<Loader>,
    worker: RuleWorker,
}

fn world_on(store: Store, excerpt: bool) -> World {
    let account = match store.list_accounts().unwrap().first() {
        Some(a) => a.id,
        None => add_account(&store, T0),
    };
    let inbox = folder(&store, account, "inbox");
    let now = Arc::new(AtomicI64::new(T0 + 60_000));
    let loader = Arc::new(Loader {
        store: store.clone(),
        mode: Mutex::default(),
        body: "Buyer: please ship today",
        calls: AtomicUsize::new(0),
    });
    let clock = now.clone();
    let worker = RuleWorker::new(
        store.clone(),
        loader.clone(),
        Arc::new(Policy {
            ready: AtomicBool::new(true),
            excerpt,
        }),
        Arc::new(move || clock.load(Ordering::SeqCst)),
    );
    World {
        store,
        account,
        inbox,
        now,
        loader,
        worker,
    }
}

fn world() -> World {
    world_on(Store::open_in_memory(crypto()).unwrap(), false)
}

fn file_world(path: &Path) -> World {
    world_on(Store::open(path, crypto()).unwrap(), false)
}

impl World {
    fn insert(&self, mail: &Mail) {
        insert(&self.store, self.account, self.inbox, mail);
    }
    async fn run(&self) -> usize {
        self.worker.run_due().await.unwrap()
    }
    fn outbox(&self) -> Vec<outlook_store::NotifyEntry> {
        self.store.list_notifications(1_000).unwrap()
    }
    fn queued(&self) -> usize {
        self.store.due_rule_checks(i64::MAX, 1_000).unwrap().len()
    }
}

#[tokio::test]
async fn one_notification_names_every_matching_rule() {
    let w = world();
    sold_rule(&w.store);
    add_rule(
        &w.store,
        "Market",
        condition(RuleField::FromDomain, "market"),
        T0,
    );
    w.insert(&mail(1));
    assert_eq!(w.run().await, 1);
    let entry = &w.outbox()[0];
    assert_eq!(entry.rule_names, ["Sale", "Market"]);
    assert_eq!(entry.account_key, "seller@outlook.com");
    assert_eq!(entry.message_key, "mid:m1@example.com");
    assert_eq!(w.queued(), 0);
    assert_eq!(w.loader.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn first_sync_of_a_hundred_old_mails_sends_nothing() {
    let w = world();
    // Mail exists before the rule is switched on: never queued.
    w.insert(&mail(0));
    sold_rule(&w.store);
    assert_eq!(w.queued(), 0);
    // Older than the rule, arriving afterwards with a first sync.
    for n in 1..=100 {
        let mut old = mail(n);
        old.received_at = T0 - n as i64 * 1_000;
        w.insert(&old);
    }
    assert_eq!(w.run().await, 0);
    assert!(w.outbox().is_empty());
    assert_eq!(w.queued(), 0);
}

#[tokio::test]
async fn skips_stale_other_folders_and_mail_before_the_account() {
    let w = world();
    add_rule(&w.store, "Sale", condition(RuleField::Subject, "sold"), 0);
    for role in ["other", "sent", "archive"] {
        let elsewhere = folder(&w.store, w.account, role);
        insert(&w.store, w.account, elsewhere, &mail(1));
    }
    let mut before_account = mail(2);
    before_account.received_at = T0 - 1;
    w.insert(&before_account);
    assert_eq!(w.run().await, 0);
    w.insert(&mail(3));
    w.now.store(T0 + MAX_MAIL_AGE_MS + 10_000, Ordering::SeqCst);
    assert_eq!(w.run().await, 0);
    assert_eq!(w.queued(), 0);
}

#[tokio::test]
async fn switching_off_and_on_or_editing_moves_the_mark() {
    let w = world();
    let id = sold_rule(&w.store);
    w.insert(&mail(1));
    w.store.set_rule_enabled(id, false, T0 + 30_000).unwrap();
    w.store.set_rule_enabled(id, true, T0 + 40_000).unwrap();
    assert_eq!(w.run().await, 0);

    let mut later = mail(2);
    later.received_at = T0 + 45_000;
    w.insert(&later);
    let json = RuleDefinition {
        version: 1,
        root: condition(RuleField::Subject, "item"),
    }
    .to_json()
    .unwrap();
    w.store.update_rule(id, "Sale", &json, T0 + 50_000).unwrap();
    assert_eq!(w.run().await, 0);
    // A rename alone keeps the mark.
    w.store
        .update_rule(id, "Renamed", &json, T0 + 55_000)
        .unwrap();
    assert_eq!(
        w.store.list_rules().unwrap()[0].enabled_at,
        Some(T0 + 50_000)
    );
}

#[tokio::test]
async fn mail_first_stored_by_a_server_search_is_still_checked() {
    let w = world();
    sold_rule(&w.store);
    let other = folder(&w.store, w.account, "other");
    insert(&w.store, w.account, other, &mail(1));
    assert_eq!(w.run().await, 0);
    w.insert(&mail(1));
    assert_eq!(w.run().await, 1);
}

#[tokio::test]
async fn body_is_loaded_only_when_needed_and_retried_then_parked() {
    let w = world();
    add_rule(
        &w.store,
        "Ship",
        condition(RuleField::Body, "ship today"),
        T0,
    );
    w.insert(&mail(1));
    *w.loader.mode.lock().unwrap() = Fetch::Fail;
    for minutes in [1, 5, 15, 60, 180] {
        assert_eq!(w.run().await, 0);
        let calls = w.loader.calls.load(Ordering::SeqCst);
        w.now.fetch_add(minutes * MINUTE_MS - 1, Ordering::SeqCst);
        assert_eq!(w.run().await, 0);
        assert_eq!(w.loader.calls.load(Ordering::SeqCst), calls);
        w.now.fetch_add(1, Ordering::SeqCst);
    }
    assert_eq!(w.run().await, 0);
    assert_eq!(w.store.failed_rule_checks().unwrap(), 1);
    // The snippet is never used as a stand-in for the body.
    assert!(w.outbox().is_empty());

    *w.loader.mode.lock().unwrap() = Fetch::Succeed;
    assert_eq!(w.store.retry_failed_rule_checks().unwrap(), 1);
    assert_eq!(w.run().await, 1);
}

#[tokio::test]
async fn a_header_match_is_reported_even_when_the_body_cannot_load() {
    let w = world_on(Store::open_in_memory(crypto()).unwrap(), true);
    sold_rule(&w.store);
    add_rule(&w.store, "Ship", condition(RuleField::Body, "ship"), T0);
    *w.loader.mode.lock().unwrap() = Fetch::Fail;
    w.insert(&mail(1));
    assert_eq!(w.run().await, 1);
    let entry = &w.outbox()[0];
    assert_eq!(entry.rule_names, ["Sale"]);
    assert!(entry.payload_text.ends_with("snippet says sold"));
}

#[tokio::test]
async fn an_excerpt_downloads_the_body_of_a_header_match() {
    let w = world_on(Store::open_in_memory(crypto()).unwrap(), true);
    sold_rule(&w.store);
    w.insert(&mail(1));
    assert_eq!(w.run().await, 1);
    assert!(w.outbox()[0].payload_text.ends_with("please ship today"));
}

#[tokio::test]
async fn nothing_is_consumed_while_there_is_nowhere_to_send() {
    let mut w = world();
    let policy = Arc::new(Policy {
        ready: AtomicBool::new(false),
        excerpt: false,
    });
    w.worker.policy = policy.clone();
    sold_rule(&w.store);
    w.insert(&mail(1));
    assert_eq!(w.run().await, 0);
    assert_eq!(w.queued(), 1);
    policy.ready.store(true, Ordering::SeqCst);
    assert_eq!(w.run().await, 1);
}

#[tokio::test]
async fn resync_protocol_switch_restart_and_account_readd_stay_single() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mail.db");
    let w = file_world(&path);
    sold_rule(&w.store);
    w.insert(&mail(1));
    assert_eq!(w.run().await, 1);
    // Resync, then the same mail under another protocol's remote id.
    w.insert(&mail(1));
    let mut imap = mail(1);
    imap.remote_id = "imap:42".into();
    imap.message_id = "m1@example.com".into();
    w.insert(&imap);
    assert_eq!(w.run().await, 0);
    drop(w);

    let w = file_world(&path);
    assert_eq!(w.run().await, 0);
    w.store.delete_account(w.account).unwrap();
    let w = file_world(&path);
    // Re-added before the mail arrived, so only the outbox can stop a repeat.
    w.insert(&mail(1));
    assert_eq!(w.run().await, 0);
    assert_eq!(w.outbox().len(), 1);
}

#[tokio::test]
async fn a_crash_at_any_step_neither_loses_nor_repeats() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mail.db");

    // Killed after the mail was written.
    let w = file_world(&path);
    add_rule(&w.store, "Ship", condition(RuleField::Body, "ship"), T0);
    w.insert(&mail(1));
    drop(w);

    // Killed after the body was stored.
    let w = file_world(&path);
    assert_eq!(w.queued(), 1);
    *w.loader.mode.lock().unwrap() = Fetch::HangAfterStore;
    let killed = tokio::time::timeout(Duration::from_millis(200), w.worker.run_due()).await;
    assert!(killed.is_err());
    assert!(w.outbox().is_empty());
    drop(w);

    // Killed before the commit: the queue delete fails, so the insert rolls back too.
    let fault = rusqlite::Connection::open(&path).unwrap();
    fault
        .execute_batch(
            "CREATE TRIGGER fault BEFORE DELETE ON rule_eval_queue
             BEGIN SELECT RAISE(ABORT, 'fault'); END;",
        )
        .unwrap();
    let w = file_world(&path);
    assert!(w.worker.run_due().await.is_err());
    assert!(w.outbox().is_empty());
    assert_eq!(w.queued(), 1);
    fault.execute_batch("DROP TRIGGER fault;").unwrap();

    assert_eq!(w.run().await, 1);
    assert_eq!(w.run().await, 0);
    assert_eq!(w.outbox().len(), 1);
}

#[derive(Debug, Clone)]
enum Step {
    Sync {
        mail: usize,
        protocol: bool,
        junk: bool,
    },
    Run,
    Restart,
    Readd,
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        4 => (0usize..4, any::<bool>(), any::<bool>())
            .prop_map(|(mail, protocol, junk)| Step::Sync { mail, protocol, junk }),
        2 => Just(Step::Run),
        1 => Just(Step::Restart),
        1 => Just(Step::Readd),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn any_order_of_events_keeps_one_notification_per_mail(steps in prop::collection::vec(step(), 1..24)) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let store = Store::open_in_memory(crypto()).unwrap();
        let mut w = world_on(store.clone(), false);
        sold_rule(&store);
        let mut delivered = std::collections::BTreeSet::new();
        let mut pending = std::collections::BTreeSet::new();
        for step in steps {
            match step {
                Step::Sync { mail: n, protocol, junk } => {
                    let mut m = mail(n);
                    if protocol {
                        m.remote_id = format!("imap:{n}");
                    }
                    let target = if junk {
                        folder(&store, w.account, "junk")
                    } else {
                        w.inbox
                    };
                    insert(&store, w.account, target, &m);
                    pending.insert(n);
                }
                Step::Run => {
                    runtime.block_on(w.run());
                    delivered.append(&mut pending);
                }
                // A new worker over the same database.
                Step::Restart => w = world_on(store.clone(), false),
                Step::Readd => {
                    // Deleting the account drops its queued checks.
                    store.delete_account(w.account).unwrap();
                    pending.clear();
                    w = world_on(store.clone(), false);
                }
            }
        }
        runtime.block_on(w.run());
        delivered.append(&mut pending);
        let mut keys: Vec<String> = w.outbox().into_iter().map(|e| e.message_key).collect();
        keys.sort();
        let expected: Vec<String> = delivered
            .iter()
            .map(|n| format!("mid:m{n}@example.com"))
            .collect();
        prop_assert_eq!(keys, expected);
    }
}

#[tokio::test]
async fn mail_found_before_the_inbox_was_known_is_still_reported() {
    let w = world();
    sold_rule(&w.store);
    let upsert = |role: Option<&str>| {
        w.store
            .upsert_folder(
                &UpsertFolderInput {
                    account_id: w.account,
                    remote_id: "AAMk-inbox".into(),
                    display_name: "Inbox".into(),
                    well_known_role: role.map(Into::into),
                    unread_count: 0,
                    total_count: 0,
                    imap_uidvalidity: None,
                    imap_last_uid: None,
                },
                T0,
            )
            .unwrap()
    };
    let folder_id = upsert(None);
    insert(&w.store, w.account, folder_id, &mail(1));
    assert_eq!(w.worker.run_due().await.unwrap(), 0);

    assert_eq!(upsert(Some("inbox")), folder_id);
    insert(&w.store, w.account, folder_id, &mail(1));
    assert_eq!(w.worker.run_due().await.unwrap(), 1);
    // Later syncs keep the role and add nothing.
    upsert(Some("inbox"));
    assert!(w.store.due_rule_checks(i64::MAX, 10).unwrap().is_empty());
}

#[tokio::test]
async fn open_alerts_follow_the_rule_id_through_a_rename() {
    let w = world();
    let id = sold_rule(&w.store);
    w.insert(&mail(1));
    assert_eq!(w.run().await, 1);

    let json = w.store.list_rules().unwrap()[0].definition_json.clone();
    w.store.update_rule(id, "Orders", &json, T0 + 1).unwrap();
    let counts = w.store.open_alert_counts().unwrap();
    assert_eq!(counts, [(id, "pending".to_owned(), 1)]);

    // A new rule never takes over the id of a deleted one, so it starts with no alerts.
    w.store.delete_rule(id).unwrap();
    assert_ne!(sold_rule(&w.store), id);
}

#[tokio::test]
async fn junk_mail_is_reported_once_and_marked() {
    let w = world();
    sold_rule(&w.store);
    let junk = folder(&w.store, w.account, "junk");
    insert(&w.store, w.account, junk, &mail(1));
    assert_eq!(w.run().await, 1);
    assert!(w.outbox()[0].payload_text.ends_with("|junk"));
    insert(&w.store, w.account, junk, &mail(1));
    assert_eq!(w.run().await, 0);
}

#[tokio::test]
async fn moving_between_inbox_and_junk_stays_one_notification() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mail.db");
    let w = file_world(&path);
    sold_rule(&w.store);
    let junk = folder(&w.store, w.account, "junk");
    // (first folder, folder it moves to, whether the move changes the remote id)
    for (n, from_junk, new_id) in [
        (1, true, false),
        (2, true, true),
        (3, false, false),
        (4, false, true),
    ] {
        let (from, to) = if from_junk {
            (junk, w.inbox)
        } else {
            (w.inbox, junk)
        };
        insert(&w.store, w.account, from, &mail(n));
        assert_eq!(w.run().await, 1);
        let mut moved = mail(n);
        if new_id {
            moved.remote_id = format!("moved-{n}");
        }
        insert(&w.store, w.account, to, &moved);
        assert_eq!(w.run().await, 0);
    }
    drop(w);

    // The junk triggers belong to the connection, so a restart installs them again.
    let w = file_world(&path);
    let junk = folder(&w.store, w.account, "junk");
    insert(&w.store, w.account, junk, &mail(3));
    assert_eq!(w.run().await, 0);
    assert_eq!(w.outbox().len(), 4);
    let other = folder(&w.store, w.account, "other");
    insert(&w.store, w.account, other, &mail(5));
    assert_eq!(w.run().await, 0);
    insert(&w.store, w.account, junk, &mail(5));
    assert_eq!(w.run().await, 1);
}

#[tokio::test]
async fn junk_mail_from_before_the_rule_is_not_reported() {
    let w = world();
    let junk = folder(&w.store, w.account, "junk");
    insert(&w.store, w.account, junk, &mail(1));
    sold_rule(&w.store);
    let mut old = mail(2);
    old.received_at = T0 - 1_000;
    insert(&w.store, w.account, junk, &old);
    insert(&w.store, w.account, junk, &mail(1));
    assert_eq!(w.run().await, 0);
    assert!(w.outbox().is_empty());
}

#[tokio::test]
async fn mail_found_before_its_folder_was_known_as_junk_is_still_reported() {
    let w = world();
    sold_rule(&w.store);
    let upsert = |role: Option<&str>| {
        w.store
            .upsert_folder(
                &UpsertFolderInput {
                    account_id: w.account,
                    remote_id: "AAMk-junk".into(),
                    display_name: "Courrier".into(),
                    well_known_role: role.map(Into::into),
                    unread_count: 0,
                    total_count: 0,
                    imap_uidvalidity: None,
                    imap_last_uid: None,
                },
                T0,
            )
            .unwrap()
    };
    let folder_id = upsert(None);
    insert(&w.store, w.account, folder_id, &mail(1));
    assert_eq!(w.run().await, 0);
    assert_eq!(upsert(Some("junk")), folder_id);
    assert_eq!(w.run().await, 1);
}
