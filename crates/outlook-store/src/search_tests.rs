use outlook_core::import::{ImportParseOptions, parse_import_text};
use outlook_core::{DateBound, EmailAddress, SearchQuery, THUNDERBIRD_CLIENT_ID};

use crate::{
    ContactRole, InMemoryKeyProvider, NewStoredMessage, Store, UpsertFolderInput, VaultCrypto,
};

fn test_store() -> Store {
    let crypto = VaultCrypto::from_provider(&InMemoryKeyProvider::from_bytes([0x33; 32]))
        .expect("test crypto");
    Store::open_in_memory(crypto).expect("in-memory store")
}

fn seed_rich_messages(store: &Store) -> (i64, i64) {
    let tok = "M.C501_BAY_test_token_0123456789abcdefghijklmnopqrstuvwxyz";
    let parsed = parse_import_text(
        &format!(
            "alex.chen@outlook.com|pw|{tok}|{THUNDERBIRD_CLIENT_ID}|r1\n\
             maya.lin@hotmail.com|pw|{tok}|{THUNDERBIRD_CLIENT_ID}|r2\n"
        ),
        ImportParseOptions::default(),
    );
    store
        .import_accounts(&parsed.accounts, false, 1_000)
        .expect("import");
    let alex = store
        .get_account_by_email("alex.chen@outlook.com")
        .unwrap()
        .unwrap();
    let maya = store
        .get_account_by_email("maya.lin@hotmail.com")
        .unwrap()
        .unwrap();

    let alex_inbox = store
        .upsert_folder(
            &UpsertFolderInput {
                account_id: alex.id,
                remote_id: "inbox".into(),
                display_name: "Inbox".into(),
                well_known_role: Some("inbox".into()),
                unread_count: 1,
                total_count: 2,
                imap_uidvalidity: None,
                imap_last_uid: None,
            },
            1_000,
        )
        .unwrap();
    let alex_junk = store
        .upsert_folder(
            &UpsertFolderInput {
                account_id: alex.id,
                remote_id: "junk".into(),
                display_name: "Junk Email".into(),
                well_known_role: Some("junk".into()),
                unread_count: 0,
                total_count: 1,
                imap_uidvalidity: None,
                imap_last_uid: None,
            },
            1_000,
        )
        .unwrap();
    let maya_inbox = store
        .upsert_folder(
            &UpsertFolderInput {
                account_id: maya.id,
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

    let dec_10 = DateBound::from_ymd(2026, 12, 10)
        .unwrap()
        .start_of_day_utc_ms()
        + 3_600_000;
    let dec_20 = DateBound::from_ymd(2026, 12, 20)
        .unwrap()
        .start_of_day_utc_ms()
        + 3_600_000;
    let dec_25 = DateBound::from_ymd(2026, 12, 25)
        .unwrap()
        .start_of_day_utc_ms()
        + 3_600_000;

    store
        .upsert_message(&NewStoredMessage {
            account_id: alex.id,
            folder_id: alex_inbox,
            remote_id: "m1".into(),
            internet_message_id: "<m1@github.com>".into(),
            received_at: dec_20,
            first_seen_at: dec_20,
            subject: "[GitHub] Sudo mode verification".into(),
            sender_name: "GitHub Security".into(),
            sender_email: "noreply@github.com".into(),
            to_recipients: vec![EmailAddress {
                name: "Alex Chen".into(),
                address: "alex.chen@outlook.com".into(),
            }],
            cc_recipients: vec![],
            snippet: "Enter code 492018 to confirm sudo access".into(),
            otp_code: Some("492018".into()),
            priority: "high".into(),
            is_read: false,
            has_attachments: false,
            size_bytes: 1200,
        })
        .unwrap();

    store
        .upsert_message(&NewStoredMessage {
            account_id: alex.id,
            folder_id: alex_junk,
            remote_id: "m2".into(),
            internet_message_id: "<m2@stripe.com>".into(),
            received_at: dec_10,
            first_seen_at: dec_10,
            subject: "Invoice #INV-2026-12 ready".into(),
            sender_name: "Stripe Billing".into(),
            sender_email: "billing@stripe.com".into(),
            to_recipients: vec![EmailAddress {
                name: "Finance Team".into(),
                address: "finance@company.example".into(),
            }],
            cc_recipients: vec![],
            snippet: "Your December invoice PDF is attached".into(),
            otp_code: None,
            priority: "normal".into(),
            is_read: true,
            has_attachments: true,
            size_bytes: 24_000,
        })
        .unwrap();

    store
        .upsert_message(&NewStoredMessage {
            account_id: maya.id,
            folder_id: maya_inbox,
            remote_id: "m3".into(),
            internet_message_id: "<m3@microsoft.com>".into(),
            received_at: dec_25,
            first_seen_at: dec_25,
            subject: "Your single-use security code".into(),
            sender_name: "Microsoft Account Team".into(),
            sender_email: "account-security-noreply@accountprotection.microsoft.com".into(),
            to_recipients: vec![EmailAddress {
                name: "Maya Lin".into(),
                address: "maya.lin@hotmail.com".into(),
            }],
            cc_recipients: vec![],
            snippet: "Use 854610 to verify".into(),
            otp_code: Some("854610".into()),
            priority: "high".into(),
            is_read: false,
            has_attachments: true,
            size_bytes: 2048,
        })
        .unwrap();

    (alex.id, maya.id)
}

#[test]
fn search_wires_all_ten_operators_into_sqlite_query() {
    let store = test_store();
    seed_rich_messages(&store);

    let run = |text: &str| {
        store
            .search_messages_fts(&SearchQuery {
                text: text.to_owned(),
                limit: 50,
                ..Default::default()
            })
            .expect("search")
    };

    assert_eq!(run("from:noreply@github.com").len(), 1);
    assert_eq!(run("to:finance@company.example").len(), 1);
    assert_eq!(run("subject:Invoice").len(), 1);
    assert_eq!(run("has:attachment").len(), 2);
    assert_eq!(run("is:unread").len(), 2);
    assert_eq!(run("has:otp").len(), 2);
    assert_eq!(run("account:maya.lin@hotmail.com").len(), 1);
    assert_eq!(run("folder:junk").len(), 1);
    assert_eq!(run("before:2026-12-15").len(), 1);
    assert_eq!(run("after:2026-12-22").len(), 1);

    // Combined operators + FTS5 free text
    let combined = run("from:github has:otp is:unread after:2026-12-15 before:2026-12-22 sudo");
    assert_eq!(combined.len(), 1);
    assert_eq!(combined[0].remote_id, "m1");
}

#[test]
fn recent_search_store_persists_dedups_filters_and_clears() {
    let store = test_store();
    store
        .record_recent_search("from:github has:otp", 100)
        .unwrap();
    store
        .record_recent_search("is:unread invoice", 200)
        .unwrap();
    store
        .record_recent_search("from:github has:otp", 300)
        .unwrap();
    store.record_recent_search("   ", 400).unwrap();

    let all = store.list_recent_searches("", 10).unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].query, "from:github has:otp");
    assert_eq!(all[0].used_count, 2);
    assert_eq!(all[1].query, "is:unread invoice");

    let filtered = store.list_recent_searches("invoice", 10).unwrap();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].query, "is:unread invoice");

    store.delete_recent_search("is:unread invoice").unwrap();
    assert_eq!(store.list_recent_searches("", 10).unwrap().len(), 1);

    store.clear_recent_searches().unwrap();
    assert!(store.list_recent_searches("", 10).unwrap().is_empty());
}

#[test]
fn palette_recents_store_orders_most_recent_first() {
    let store = test_store();
    store.record_palette_recent("screen:mailbox", 10).unwrap();
    store.record_palette_recent("account:42", 20).unwrap();
    store.record_palette_recent("screen:mailbox", 30).unwrap();

    let recents = store.list_palette_recents(10).unwrap();
    assert_eq!(recents.len(), 2);
    assert_eq!(recents[0].item_key, "screen:mailbox");
    assert_eq!(recents[0].used_count, 2);
    assert_eq!(recents[1].item_key, "account:42");

    store.clear_palette_recents().unwrap();
    assert!(store.list_palette_recents(10).unwrap().is_empty());
}

#[test]
fn sender_and_recipient_completion_uses_index_and_caps_results() {
    let store = test_store();
    seed_rich_messages(&store);

    let plan = store.explain_contact_prefix_plan(ContactRole::Sender, "noreply");
    assert!(
        plan.contains("idx_contact_index_role_email"),
        "expected indexed plan, got: {plan}"
    );

    let senders = store
        .suggest_contacts(ContactRole::Sender, "noreply", 10)
        .unwrap();
    assert_eq!(senders.len(), 2);
    assert_eq!(senders[0].email, "noreply@github.com");
    assert_eq!(
        senders[1].email,
        "account-security-noreply@accountprotection.microsoft.com"
    );

    // Display-name prefix match
    let by_name = store
        .suggest_contacts(ContactRole::Sender, "stripe", 10)
        .unwrap();
    assert_eq!(by_name.len(), 1);
    assert_eq!(by_name[0].email, "billing@stripe.com");

    // Recipient completion
    let rcpts = store
        .suggest_contacts(ContactRole::Recipient, "fin", 10)
        .unwrap();
    assert_eq!(rcpts.len(), 1);
    assert_eq!(rcpts[0].email, "finance@company.example");

    // Cap enforcement with many contacts
    let (alex_id, _) = seed_rich_messages(&store);
    let folders = store.list_folders(alex_id).unwrap();
    let fid = folders[0].id;
    for i in 0..40 {
        store
            .upsert_message(&NewStoredMessage {
                account_id: alex_id,
                folder_id: fid,
                remote_id: format!("bulk-{i}"),
                internet_message_id: format!("<bulk-{i}@example.com>"),
                received_at: 10_000 + i,
                first_seen_at: 10_000 + i,
                subject: format!("Notice {i}"),
                sender_name: format!("Bulk Sender {i}"),
                sender_email: format!("alert{i:03}@notify.example.com"),
                to_recipients: vec![],
                cc_recipients: vec![],
                snippet: "hello".into(),
                otp_code: None,
                priority: "normal".into(),
                is_read: true,
                has_attachments: false,
                size_bytes: 512,
            })
            .unwrap();
    }
    let capped = store
        .suggest_contacts(ContactRole::Sender, "alert", 8)
        .unwrap();
    assert_eq!(capped.len(), 8);
}

#[test]
fn to_operator_does_not_match_json_keys_and_resync_does_not_inflate_recipient_counts() {
    let store = test_store();
    let (alex_id, _) = seed_rich_messages(&store);
    let folders = store.list_folders(alex_id).unwrap();
    let inbox_id = folders
        .iter()
        .find(|f| f.well_known_role.as_deref() == Some("inbox"))
        .unwrap()
        .id;

    let msg = NewStoredMessage {
        account_id: alex_id,
        folder_id: inbox_id,
        remote_id: "bob-msg".into(),
        internet_message_id: "<bob@example.com>".into(),
        received_at: 50_000,
        first_seen_at: 50_000,
        subject: "Project sync".into(),
        sender_name: "Alice".into(),
        sender_email: "alice@example.com".into(),
        to_recipients: vec![EmailAddress {
            name: "Bob".into(),
            address: "bob@example.com".into(),
        }],
        cc_recipients: vec![],
        snippet: "Hello Bob".into(),
        otp_code: None,
        priority: "normal".into(),
        is_read: false,
        has_attachments: false,
        size_bytes: 512,
    };

    // Initial insert + repeated re-sync + body load must keep Bob's recipient count at 1.
    assert!(store.upsert_message(&msg).unwrap());
    assert!(!store.upsert_message(&msg).unwrap());
    let bob_row = store
        .search_messages_fts(&SearchQuery {
            text: "to:bob@example.com".into(),
            limit: 10,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(bob_row.len(), 1);
    store
        .update_message_body(&crate::UpdateMessageBodyInput {
            message_id: bob_row[0].id,
            to_recipients: msg.to_recipients.clone(),
            cc_recipients: vec![],
            body_text: Some("Hello Bob full body".into()),
            body_html_sanitized: None,
            raw_headers: None,
            attachments: vec![],
            has_blocked_remote_images: false,
            raw_mime_sha256: "abc".into(),
            size_bytes: 512,
            otp_code: None,
        })
        .unwrap();

    let bob_contacts = store
        .suggest_contacts(ContactRole::Recipient, "bob@example.com", 10)
        .unwrap();
    assert_eq!(bob_contacts.len(), 1);
    assert_eq!(bob_contacts[0].message_count, 1);

    // Substrings of JSON keys ("address", "name") must NOT match Bob.
    for key_sub in ["to:ad", "to:na", "to:address", "to:name"] {
        let hits = store
            .search_messages_fts(&SearchQuery {
                text: key_sub.into(),
                limit: 20,
                ..Default::default()
            })
            .unwrap();
        assert!(
            !hits.iter().any(|m| m.remote_id == "bob-msg"),
            "query {key_sub} falsely matched bob-msg via JSON key"
        );
    }

    // filter_message_ids_matching_query enforces `to:` and `folder:` identically.
    let all_ids: Vec<i64> = store
        .list_messages(None, None, false, 50)
        .unwrap()
        .into_iter()
        .map(|m| m.id)
        .collect();
    let bob_only = store
        .filter_message_ids_matching_query(
            &all_ids,
            &SearchQuery {
                text: "to:bob@example.com folder:Inbox".into(),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(bob_only.len(), 1);
    assert!(bob_only.contains(&bob_row[0].id));

    let wrong_folder = store
        .filter_message_ids_matching_query(
            &all_ids,
            &SearchQuery {
                text: "to:bob@example.com folder:Junk".into(),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(wrong_folder.is_empty());
}

#[test]
fn deleting_account_removes_orphaned_contacts_and_preserves_remaining_counts() {
    let store = test_store();
    let (alex_id, maya_id) = seed_rich_messages(&store);

    assert!(
        !store
            .suggest_contacts(ContactRole::Sender, "noreply@github.com", 10)
            .unwrap()
            .is_empty()
    );
    assert!(
        !store
            .suggest_contacts(ContactRole::Recipient, "finance@company.example", 10)
            .unwrap()
            .is_empty()
    );

    assert!(store.delete_account(alex_id).unwrap());

    // Alex's senders and recipients must be purged from contact_index.
    assert!(
        store
            .suggest_contacts(ContactRole::Sender, "noreply@github.com", 10)
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .suggest_contacts(ContactRole::Recipient, "finance@company.example", 10)
            .unwrap()
            .is_empty()
    );

    // Maya's contacts must remain intact with exact counts.
    let remaining = store
        .suggest_contacts(ContactRole::Sender, "account-security", 10)
        .unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].message_count, 1);

    // Deleting the last remaining account clears contact_index completely.
    assert!(store.delete_account(maya_id).unwrap());
    assert!(
        store
            .suggest_contacts(ContactRole::Any, "", 10)
            .unwrap()
            .is_empty()
    );
}
