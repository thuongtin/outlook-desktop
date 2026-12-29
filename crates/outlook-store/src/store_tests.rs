use outlook_core::import::{ImportParseOptions, parse_import_text};
use outlook_core::{SearchQuery, THUNDERBIRD_CLIENT_ID};

use super::*;
use crate::crypto::InMemoryKeyProvider;
use crate::messages::{NewStoredMessage, UpsertFolderInput};

fn test_store() -> Store {
    let crypto =
        VaultCrypto::from_provider(&InMemoryKeyProvider::from_bytes([42u8; 32])).expect("crypto");
    Store::open_in_memory(crypto).expect("memory store")
}

#[test]
fn import_skip_protects_rotated_token_and_replace_updates_it() {
    let store = test_store();
    let old_tok = "M.C501_BAY_old_refresh_token_0123456789abcdefghijk";
    let rotated_tok = "M.C501_BAY_rot_refresh_token_0123456789abcdefghijk";
    let access_tok = "eyJ0eXAiOiJKV1QiLCJhbGciOiJSUzI1NiJ9.test.sig";

    let parsed = parse_import_text(
        &format!("alice@outlook.com|pw|{old_tok}|{THUNDERBIRD_CLIENT_ID}|al\nbob@hotmail.com"),
        ImportParseOptions::default(),
    );
    let s1 = store
        .import_accounts(&parsed.accounts, false, 1000)
        .unwrap();
    assert_eq!(s1.imported, 2);

    let alice = store
        .get_account_by_email("alice@outlook.com")
        .unwrap()
        .unwrap();
    assert_eq!(alice.status, AccountStatus::Ok);
    let bob = store
        .get_account_by_email("bob@hotmail.com")
        .unwrap()
        .unwrap();
    assert_eq!(bob.status, AccountStatus::NotLoggedIn);

    store
        .save_rotated_tokens(&RotateTokensInput {
            account_id: alice.id,
            email: &alice.email,
            refresh_token: &SecretString::new(rotated_tok),
            access_token: &SecretString::new(access_tok),
            access_expires_at: 9_000_000,
            scope: "Mail.ReadWrite",
            client_id: None,
            detected_protocol: Some(ProtocolKind::Graph),
            now_ms: 2000,
        })
        .unwrap();

    let s2 = store
        .import_accounts(&parsed.accounts, false, 3000)
        .unwrap();
    assert_eq!(s2.skipped, 2);
    assert_eq!(
        store.get_refresh_token(alice.id).unwrap().unwrap().expose(),
        rotated_tok
    );

    let s3 = store.import_accounts(&parsed.accounts, true, 4000).unwrap();
    assert_eq!(s3.replaced, 2);
    assert_eq!(
        store.get_refresh_token(alice.id).unwrap().unwrap().expose(),
        old_tok
    );
    let alice_after = store.get_account(alice.id).unwrap().unwrap();
    assert_eq!(alice_after.protocol, ProtocolKind::Auto);
    assert!(alice_after.granted_scope.is_empty());

    // Retaining an existing token on tokenless re-import with replace=true must retain custom client_id.
    let custom_cid = "11111111-2222-3333-4444-555555555555";
    let custom_parsed = parse_import_text(
        &format!("custom@outlook.com|pw|{old_tok}|{custom_cid}"),
        ImportParseOptions {
            allow_custom_client_id: true,
            keep_passwords: false,
        },
    );
    store
        .import_accounts(&custom_parsed.accounts, true, 5000)
        .unwrap();
    let tokenless_reimport = parse_import_text("custom@outlook.com", ImportParseOptions::default());
    store
        .import_accounts(&tokenless_reimport.accounts, true, 6000)
        .unwrap();
    let custom_acct = store
        .get_account_by_email("custom@outlook.com")
        .unwrap()
        .unwrap();
    assert_eq!(custom_acct.client_id, custom_cid);
    assert!(custom_acct.has_refresh_token);
}

#[test]
fn open_does_not_chmod_preexisting_parent_dir() {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        let db_path = dir.path().join("test.db");
        let crypto =
            VaultCrypto::from_provider(&InMemoryKeyProvider::from_bytes([11u8; 32])).unwrap();
        let store = Store::open(&db_path, crypto).unwrap();
        let parsed = parse_import_text("wal@outlook.com", ImportParseOptions::default());
        store
            .import_accounts(&parsed.accounts, false, 1000)
            .unwrap();

        let dir_mode = std::fs::metadata(dir.path()).unwrap().permissions().mode() & 0o777;
        let file_mode = std::fs::metadata(&db_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o755);
        assert_eq!(file_mode, 0o600);

        for suffix in ["-wal", "-shm"] {
            let sidecar = std::path::PathBuf::from(format!("{}{suffix}", db_path.display()));
            if sidecar.exists() {
                let mode = std::fs::metadata(&sidecar).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o600, "sidecar {sidecar:?} must be 0600");
            }
        }
    }
}

#[test]
fn recover_interrupted_logins_restores_logging_in_accounts() {
    let store = test_store();
    let parsed = parse_import_text(
        &format!(
            "notok@outlook.com\nhastok@outlook.com|pw|M.C501_BAY_tok_0123456789abcdefghijklmnop|{THUNDERBIRD_CLIENT_ID}\n"
        ),
        ImportParseOptions::default(),
    );
    store
        .import_accounts(&parsed.accounts, false, 1000)
        .unwrap();
    let a1 = store
        .get_account_by_email("notok@outlook.com")
        .unwrap()
        .unwrap();
    let a2 = store
        .get_account_by_email("hastok@outlook.com")
        .unwrap()
        .unwrap();
    for id in [a1.id, a2.id] {
        store
            .update_account_state(
                id,
                &outlook_core::AccountStateSnapshot {
                    status: AccountStatus::LoggingIn,
                    previous_status: AccountStatus::NotLoggedIn,
                    has_refresh_token: false,
                    consecutive_errors: 0,
                    next_retry_at: None,
                    last_error_code: None,
                    last_error_message: None,
                },
                2000,
            )
            .unwrap();
    }
    assert_eq!(store.recover_interrupted_logins(3000).unwrap(), 2);
    assert_eq!(
        store.get_account(a1.id).unwrap().unwrap().status,
        AccountStatus::NotLoggedIn
    );
    assert_eq!(
        store.get_account(a2.id).unwrap().unwrap().status,
        AccountStatus::Ok
    );
}

#[test]
fn notification_identity_persists_across_alternate_remote_ids() {
    let store = test_store();
    let parsed = parse_import_text("alias@outlook.com", ImportParseOptions::default());
    store
        .import_accounts(&parsed.accounts, false, 1_000)
        .unwrap();
    let account = store
        .get_account_by_email("alias@outlook.com")
        .unwrap()
        .unwrap();
    let folder_id = store
        .upsert_folder(
            &UpsertFolderInput {
                account_id: account.id,
                remote_id: "inbox".into(),
                display_name: "Inbox".into(),
                well_known_role: Some("inbox".into()),
                unread_count: 0,
                total_count: 0,
                imap_uidvalidity: None,
                imap_last_uid: None,
            },
            1_000,
        )
        .unwrap();
    let mut message = NewStoredMessage {
        account_id: account.id,
        folder_id,
        remote_id: "msg-1".into(),
        internet_message_id: " <1@test> ".into(),
        received_at: 2000,
        first_seen_at: 2000,
        subject: "Mã xác minh đăng nhập".into(),
        sender_name: "Microsoft".into(),
        sender_email: "security@microsoft.com".into(),
        to_recipients: vec![],
        cc_recipients: vec![],
        snippet: "Mã OTP của bạn là 854610".into(),
        otp_code: Some("854610".into()),
        priority: "high".into(),
        is_read: false,
        has_attachments: true,
        size_bytes: 512,
    };
    assert!(store.upsert_message(&message).unwrap());
    assert!(
        !store
            .has_earlier_message_copy(account.id, &message.remote_id, &message.internet_message_id)
            .unwrap()
    );
    message.remote_id = "alternate-remote-id".into();
    message.internet_message_id = "<1@test>".into();
    assert!(store.upsert_message(&message).unwrap());
    assert!(
        store
            .has_earlier_message_copy(account.id, &message.remote_id, &message.internet_message_id)
            .unwrap()
    );
    assert!(
        !store
            .has_earlier_message_copy(
                account.id + 1,
                &message.remote_id,
                &message.internet_message_id
            )
            .unwrap()
    );
    assert!(
        !store
            .has_earlier_message_copy(account.id, &message.remote_id, "")
            .unwrap()
    );
}

#[test]
fn fts5_search_supports_vietnamese_diacritics_and_redacted_export_hides_secrets() {
    let store = test_store();
    let tok = "M.C501_BAY_never_export_this_token_0123456789abcdef";
    let parsed = parse_import_text(
        &format!("alice@outlook.com|MyPass999|{tok}|{THUNDERBIRD_CLIENT_ID}|al"),
        ImportParseOptions {
            keep_passwords: true,
            allow_custom_client_id: false,
        },
    );
    store
        .import_accounts(&parsed.accounts, false, 1000)
        .unwrap();
    let alice = store
        .get_account_by_email("alice@outlook.com")
        .unwrap()
        .unwrap();
    let fid = store
        .upsert_folder(
            &UpsertFolderInput {
                account_id: alice.id,
                remote_id: "inbox".into(),
                display_name: "Inbox".into(),
                well_known_role: Some("inbox".into()),
                unread_count: 1,
                total_count: 1,
                imap_uidvalidity: None,
                imap_last_uid: None,
            },
            1000,
        )
        .unwrap();

    let inserted = store
        .upsert_message(&NewStoredMessage {
            account_id: alice.id,
            folder_id: fid,
            remote_id: "msg-1".into(),
            internet_message_id: "<1@test>".into(),
            received_at: 2000,
            first_seen_at: 2000,
            subject: "Mã xác minh đăng nhập".into(),
            sender_name: "Microsoft".into(),
            sender_email: "security@microsoft.com".into(),
            to_recipients: vec![],
            cc_recipients: vec![],
            snippet: "Mã OTP của bạn là 854610".into(),
            otp_code: Some("854610".into()),
            priority: "high".into(),
            is_read: false,
            has_attachments: true,
            size_bytes: 512,
        })
        .unwrap();
    assert!(inserted);

    // Subsequent metadata sync reporting has_attachments=false must preserve known attachments.
    let inserted_again = store
        .upsert_message(&NewStoredMessage {
            account_id: alice.id,
            folder_id: fid,
            remote_id: "msg-1".into(),
            internet_message_id: "<1@test>".into(),
            received_at: 2000,
            first_seen_at: 2000,
            subject: "Mã xác minh đăng nhập".into(),
            sender_name: "Microsoft".into(),
            sender_email: "security@microsoft.com".into(),
            to_recipients: vec![],
            cc_recipients: vec![],
            snippet: "Mã OTP của bạn là 854610".into(),
            otp_code: Some("854610".into()),
            priority: "high".into(),
            is_read: false,
            has_attachments: false,
            size_bytes: 512,
        })
        .unwrap();
    assert!(!inserted_again);
    let stored_msgs = store
        .list_messages(Some(alice.id), Some(fid), false, 10)
        .unwrap();
    assert!(stored_msgs[0].has_attachments);

    let hits = store
        .search_messages_fts(&SearchQuery {
            text: "xac minh dang nhap".into(),
            otp_only: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].otp_code.as_deref(), Some("854610"));

    let csv = store.export_accounts_csv_redacted().unwrap();
    assert!(csv.contains("alice@outlook.com"));
    assert!(!csv.contains("M.C501"));
    assert!(!csv.contains("MyPass999"));

    let diag = store.export_diagnostics_redacted().unwrap();
    assert!(!diag.contains("M.C501"));
    assert!(!diag.contains("MyPass999"));
}

#[test]
fn mark_account_checked_uses_authoritative_folder_counts_over_partial_cache() {
    let store = test_store();
    let parsed = parse_import_text(
        &format!(
            "counts@outlook.com|pw|M.C501_BAY_tok_counts_0123456789abcdefghijk|{THUNDERBIRD_CLIENT_ID}"
        ),
        ImportParseOptions::default(),
    );
    store
        .import_accounts(&parsed.accounts, false, 1000)
        .unwrap();
    let acct = store
        .get_account_by_email("counts@outlook.com")
        .unwrap()
        .unwrap();

    // Server reports 250 total messages and 14 unread in Inbox, while local cache holds 1 read message.
    let fid = store
        .upsert_folder(
            &UpsertFolderInput {
                account_id: acct.id,
                remote_id: "AAMkInboxCounts".into(),
                display_name: "Inbox".into(),
                well_known_role: Some("inbox".into()),
                unread_count: 14,
                total_count: 250,
                imap_uidvalidity: None,
                imap_last_uid: None,
            },
            1000,
        )
        .unwrap();
    store
        .upsert_message(&NewStoredMessage {
            account_id: acct.id,
            folder_id: fid,
            remote_id: "m-read-1".into(),
            internet_message_id: "<r1@test>".into(),
            received_at: 2000,
            first_seen_at: 2000,
            subject: "Already read".into(),
            sender_name: "Test".into(),
            sender_email: "a@example.com".into(),
            to_recipients: vec![],
            cc_recipients: vec![],
            snippet: "hi".into(),
            otp_code: None,
            priority: "normal".into(),
            is_read: true,
            has_attachments: false,
            size_bytes: 10,
        })
        .unwrap();

    store.mark_account_checked(acct.id, 3000, true).unwrap();
    let updated = store.get_account(acct.id).unwrap().unwrap();
    assert_eq!(updated.total_count, 250);
    assert_eq!(updated.unread_count, 14);

    // Non-Inbox (Junk) message must be excluded from Unified Inbox listing, and
    // hyphenated FTS5 queries (e.g. `single-use`) must preserve tokenizer boundaries.
    let junk_id = store
        .upsert_folder(
            &UpsertFolderInput {
                account_id: acct.id,
                remote_id: "AAMkJunkCounts".into(),
                display_name: "Junk Email".into(),
                well_known_role: Some("junk".into()),
                unread_count: 1,
                total_count: 1,
                imap_uidvalidity: None,
                imap_last_uid: None,
            },
            1000,
        )
        .unwrap();
    store
        .upsert_message(&NewStoredMessage {
            account_id: acct.id,
            folder_id: junk_id,
            remote_id: "m-junk-1".into(),
            internet_message_id: "<j1@test>".into(),
            received_at: 2500,
            first_seen_at: 2500,
            subject: "Your single-use promo".into(),
            sender_name: "Promo".into(),
            sender_email: "promo@example.com".into(),
            to_recipients: vec![],
            cc_recipients: vec![],
            snippet: "single-use token".into(),
            otp_code: None,
            priority: "normal".into(),
            is_read: false,
            has_attachments: false,
            size_bytes: 10,
        })
        .unwrap();

    let unified = store.list_unified_inbox_messages(false, 50).unwrap();
    assert_eq!(unified.len(), 1);
    assert_eq!(unified[0].remote_id, "m-read-1");

    let hyphen_hits = store
        .search_messages_fts(&SearchQuery {
            text: "single-use".into(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(hyphen_hits.len(), 1);
    assert_eq!(hyphen_hits[0].remote_id, "m-junk-1");

    // Signing out before an in-flight check finishes must preserve NotLoggedIn state.
    store.clear_account_tokens(acct.id, 4000).unwrap();
    store.mark_account_checked(acct.id, 5000, true).unwrap();
    let after_signout = store.get_account(acct.id).unwrap().unwrap();
    assert_eq!(after_signout.status, AccountStatus::NotLoggedIn);
    assert!(!after_signout.has_refresh_token);
}

#[test]
fn failed_history_transaction_can_be_replayed_without_partial_rows_or_notices() {
    let store = test_store();
    let parsed = parse_import_text("test@outlook.com", ImportParseOptions::default());
    store
        .import_accounts(&parsed.accounts, false, 1000)
        .unwrap();
    let account_id = store.list_accounts().unwrap()[0].id;
    let folder_id = store
        .upsert_folder(
            &UpsertFolderInput {
                account_id,
                remote_id: "folder".into(),
                display_name: "Inbox".into(),
                well_known_role: Some("inbox".into()),
                unread_count: 0,
                total_count: 2,
                imap_uidvalidity: None,
                imap_last_uid: None,
            },
            1000,
        )
        .unwrap();
    let rule = store.create_rule("test", "{}", None, 1000).unwrap();
    store.set_rule_enabled(rule, true, 1000).unwrap();
    let first = NewStoredMessage {
        account_id,
        folder_id,
        remote_id: "one".into(),
        internet_message_id: String::new(),
        received_at: 1,
        first_seen_at: 1000,
        subject: "fixture".into(),
        sender_name: String::new(),
        sender_email: String::new(),
        to_recipients: vec![],
        cc_recipients: vec![],
        snippet: String::new(),
        otp_code: None,
        priority: "normal".into(),
        is_read: true,
        has_attachments: false,
        size_bytes: 1,
    };
    let mut second = NewStoredMessage {
        folder_id: -1,
        remote_id: "two".into(),
        ..first.clone()
    };
    assert!(
        store
            .store_history_page(&[first.clone(), second.clone()])
            .is_err()
    );
    assert!(
        store
            .list_messages(None, None, false, 10)
            .unwrap()
            .is_empty()
    );
    second.folder_id = folder_id;
    let rows = [first, second];
    assert_eq!(store.store_history_page(&rows).unwrap(), 2);
    assert_eq!(store.store_history_page(&rows).unwrap(), 0);
    assert!(store.due_rule_checks(1000, 10).unwrap().is_empty());
}

#[test]
fn disk_search_does_not_lock_foreground_readers() {
    let dir = tempfile::tempdir().unwrap();
    let crypto = VaultCrypto::from_provider(&InMemoryKeyProvider::from_bytes([42; 32])).unwrap();
    let store = Store::open(&dir.path().join("isolated.db"), crypto).unwrap();
    let _scan = store.search_conn();
    assert!(store.reader.try_lock().is_ok());
    assert!(store.writer.try_lock().is_ok());
}
