//! Frozen DDL extracted from release tags, independent of run_migrations.
//! v0.2.0/0.2.1 share V2, v0.3.0/0.4.0 and pre-pagination 8550e30 share V4.
use std::{collections::BTreeMap, path::Path};

use outlook_store::{InMemoryKeyProvider, NewStoredMessage, Store, VaultCrypto};
use rusqlite::{Connection, types::Value};

fn vault() -> VaultCrypto {
    VaultCrypto::from_provider(&InMemoryKeyProvider::from_bytes([42; 32])).unwrap()
}

fn fixture(path: &Path, version: usize) -> Connection {
    let db = Connection::open(path).unwrap();
    db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL;")
        .unwrap();
    for ddl in [
        include_str!("fixtures/v1.sql"),
        include_str!("fixtures/v2.sql"),
        include_str!("fixtures/v3.sql"),
        include_str!("fixtures/v4.sql"),
    ]
    .iter()
    .take(version)
    {
        db.execute_batch(ddl).unwrap();
    }
    db.execute_batch(include_str!("fixtures/mailbox.sql"))
        .unwrap();
    if version >= 2 {
        db.execute_batch("
            INSERT INTO message_recipients SELECT id,'a@example.invalid','A' FROM messages WHERE account_id=7;
            INSERT INTO contact_index VALUES ('sender@example.invalid','','sender',25,100),
                                             ('a@example.invalid','A','recipient',25,100);
            INSERT INTO recent_searches VALUES ('saved',5,100);
            INSERT INTO palette_recents VALUES ('inbox',2,100);").unwrap();
    }
    if version >= 3 {
        db.execute_batch(
            "
            INSERT INTO outgoing_messages(account_id,source_message_id,source_remote_id,mode,
                to_json,cc_json,subject,body_text,headers_json,state,created_at,updated_at)
            VALUES (7,1,'id-1','reply','[]','[]','re','unsent','{}','draft',10,11);",
        )
        .unwrap();
    }
    if version >= 4 {
        db.execute_batch(
            "
            INSERT INTO notify_rules(name,definition_json,enabled,created_at,updated_at)
                VALUES ('saved','{}',1,10,11);
            INSERT INTO rule_eval_queue(message_id,attempts) VALUES (1,2);
            INSERT INTO notify_outbox(account_key,message_key,message_id,rule_names_json,
                payload_text,state,created_at,updated_at)
                VALUES ('a','m',2,'[]','saved notice','pending',10,11);",
        )
        .unwrap();
    }
    db
}

fn scalar(db: &Connection, sql: &str) -> i64 {
    db.query_row(sql, [], |r| r.get(0)).unwrap()
}

fn version(db: &Connection) -> i64 {
    scalar(
        db,
        "SELECT CAST(value AS INTEGER) FROM schema_meta WHERE key='schema_version'",
    )
}

// Compare every column of every original application row, including opaque settings,
// ciphertext, local IDs and outgoing references. FTS is checked by an actual MATCH.
fn snapshot(db: &Connection) -> BTreeMap<String, Vec<Vec<Value>>> {
    let mut names = db
        .prepare(
            "SELECT name FROM sqlite_master WHERE type='table'
        AND name NOT LIKE 'sqlite_%' AND name NOT LIKE 'messages_fts%' AND name <> 'schema_meta'",
        )
        .unwrap();
    names
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .map(|name| {
            let name = name.unwrap();
            let mut stmt = db
                .prepare(&format!("SELECT * FROM {name} ORDER BY rowid"))
                .unwrap();
            let n = stmt.column_count();
            let rows = stmt
                .query_map([], |r| {
                    (0..n)
                        .map(|i| r.get(i))
                        .collect::<rusqlite::Result<Vec<Value>>>()
                })
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            (name, rows)
        })
        .collect()
}

fn history(n: usize) -> NewStoredMessage {
    NewStoredMessage {
        account_id: 7,
        folder_id: 11,
        remote_id: format!("id-{n}"),
        internet_message_id: String::new(),
        received_at: 50,
        first_seen_at: 200,
        subject: "history".into(),
        sender_name: String::new(),
        sender_email: String::new(),
        to_recipients: vec![],
        cc_recipients: vec![],
        snippet: String::new(),
        otp_code: None,
        priority: "normal".into(),
        is_read: false,
        has_attachments: false,
        size_bytes: 0,
    }
}

fn upgrade(old: usize) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mailbox.db");
    let db = fixture(&path, old);
    assert_eq!(version(&db), old as i64);
    let original = snapshot(&db);
    // Keep this idle handle open so the old commits are still in the WAL.
    let store = Store::open(&path, vault()).unwrap();
    assert_eq!(version(&db), 4);
    let upgraded = snapshot(&db);
    for (table, rows) in original {
        assert_eq!(upgraded[&table], rows, "{table}");
    }
    assert_eq!(upgraded["message_recipients"].len(), 25);
    assert_eq!(
        scalar(
            &db,
            "SELECT message_count FROM contact_index WHERE role='recipient'"
        ),
        25
    );
    drop(store);
    drop(db);

    let store = Store::open(&path, vault()).unwrap();
    let db = Connection::open(&path).unwrap();
    assert_eq!(snapshot(&db), upgraded);
    assert_eq!(store.list_accounts().unwrap().len(), 2);
    assert_eq!(store.list_folders(7).unwrap().len(), 2);
    assert_eq!(store.load_settings().unwrap().sync_top, 37);
    assert_eq!(
        store.get_refresh_token(7).unwrap().unwrap().expose(),
        "fixture-refresh"
    );
    assert_eq!(
        store
            .get_cached_access_token(7, 0, 0)
            .unwrap()
            .unwrap()
            .0
            .expose(),
        "fixture-access"
    );
    assert_eq!(
        store.get_stored_password(7).unwrap().unwrap().expose(),
        "fixture-password"
    );

    // Overlap the cache with stale metadata, then replay the same pages.
    let rows: Vec<_> = (1..=76).map(history).collect();
    for expected in [51, 0] {
        let inserted: usize = rows
            .chunks(25)
            .map(|page| store.store_history_page(page).unwrap())
            .sum();
        assert_eq!(inserted, expected);
    }
    drop(store);
    drop(db);
    let store = Store::open(&path, vault()).unwrap();
    let db = Connection::open(&path).unwrap();
    let after = snapshot(&db);
    for (table, rows) in upgraded {
        if table == "messages" {
            assert_eq!(&after[&table][..rows.len()], rows);
            assert_eq!(after[&table].len(), 77);
        } else {
            assert_eq!(after[&table], rows, "{table}");
        }
    }
    let saved = store.get_message_detail(1).unwrap().unwrap();
    assert!(saved.summary.is_read);
    assert_eq!(saved.attachments[0].filename, "a.txt");
    assert_eq!(saved.body_text.as_deref(), Some("cachedbody 1"));
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) FROM messages_fts WHERE messages_fts MATCH 'cachedbody'"
        ),
        25
    );
    assert_eq!(
        scalar(&db, "SELECT count(*) FROM pragma_foreign_key_check"),
        0
    );
    assert_eq!(
        db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "ok"
    );

    let mut cursor = None;
    let mut ids = Vec::new();
    for size in [25, 25, 25, 1, 0] {
        let page = store
            .list_message_page(Some(7), Some(11), false, false, cursor, 25)
            .unwrap();
        assert_eq!(page.len(), size);
        cursor = page.last().map(|m| (m.received_at, m.id));
        ids.extend(page.into_iter().map(|m| m.remote_id));
    }
    let expected: Vec<_> = (1..=25)
        .rev()
        .chain((26..=76).rev())
        .map(|n| format!("id-{n}"))
        .collect();
    assert_eq!(ids, expected);
}

#[test]
fn upgrade_v1() {
    upgrade(1);
}
#[test]
fn upgrade_v2() {
    upgrade(2);
}
#[test]
fn upgrade_intermediate_v3() {
    upgrade(3);
}
#[test]
fn reopen_pre_pagination_v4() {
    upgrade(4);
}

#[test]
fn malformed_version_is_not_treated_as_v1() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mailbox.db");
    let db = fixture(&path, 2);
    db.execute_batch("UPDATE schema_meta SET value='invalid' WHERE key='schema_version'")
        .unwrap();
    let before = snapshot(&db);
    assert!(Store::open(&path, vault()).is_err());
    assert_eq!(snapshot(&db), before);
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) FROM schema_meta WHERE key='schema_version' AND value='invalid'"
        ),
        1
    );
}

#[test]
fn cold_backup_restores_original_version_and_rows() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mailbox.db");
    let backup = dir.path().join("backup.db");
    let db = fixture(&path, 2);
    let before = snapshot(&db);
    db.close().unwrap();
    assert!(!dir.path().join("mailbox.db-wal").exists());
    std::fs::copy(&path, &backup).unwrap();
    drop(Store::open(&path, vault()).unwrap());
    assert_eq!(version(&Connection::open(&path).unwrap()), 4);

    // Restore to a clean directory so no newer WAL can be applied.
    let restored = tempfile::tempdir().unwrap();
    let copy = restored.path().join("mailbox.db");
    std::fs::copy(backup, &copy).unwrap();
    let db = Connection::open(&copy).unwrap();
    assert_eq!(version(&db), 2);
    assert_eq!(snapshot(&db), before);
    let store = Store::open(&copy, vault()).unwrap();
    assert_eq!(
        store.get_refresh_token(7).unwrap().unwrap().expose(),
        "fixture-refresh"
    );
}

#[test]
fn late_failure_rolls_back_ddl_backfill_and_version_then_retries() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mailbox.db");
    let db = fixture(&path, 1);
    let before = snapshot(&db);
    db.execute_batch(
        "CREATE TRIGGER fail_v4 BEFORE INSERT ON schema_meta
        WHEN NEW.value='4' BEGIN SELECT RAISE(ABORT,'fixture failure'); END;",
    )
    .unwrap();
    let err = Store::open(&path, vault()).err().unwrap();
    assert!(err.to_string().contains("fixture failure"));
    assert_eq!(version(&db), 1);
    assert_eq!(snapshot(&db), before);
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) FROM sqlite_master WHERE name='idx_messages_internet_identity'"
        ),
        0
    );
    db.execute_batch("DROP TRIGGER fail_v4").unwrap();
    drop(Store::open(&path, vault()).unwrap());
    assert_eq!(version(&db), 4);
    assert_eq!(
        scalar(
            &db,
            "SELECT message_count FROM contact_index WHERE role='recipient'"
        ),
        25
    );
}
