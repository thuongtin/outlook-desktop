use std::sync::{Arc, Barrier};

use outlook_core::import::{ImportParseOptions, parse_import_text};
use outlook_core::{EmailAddress, OutgoingState, ReplyHeaders, ReplyMode, THUNDERBIRD_CLIENT_ID};
use proptest::prelude::*;

use super::{DraftContent, NewOutgoing};
use crate::McpDraft;
use crate::crypto::{InMemoryKeyProvider, VaultCrypto};
use crate::messages::{NewStoredMessage, UpsertFolderInput};
use crate::store::Store;

fn crypto() -> VaultCrypto {
    VaultCrypto::from_provider(&InMemoryKeyProvider::from_bytes([42u8; 32])).expect("crypto")
}

fn seed(store: &Store) -> NewOutgoing {
    let token = "M.C501_BAY_test_token_0123456789abcdefghijklmnopqrstuvwxyz";
    let parsed = parse_import_text(
        &format!("me@example.com|pw|{token}|{THUNDERBIRD_CLIENT_ID}|r1\n"),
        ImportParseOptions::default(),
    );
    store
        .import_accounts(&parsed.accounts, false, 1_000)
        .unwrap();
    let account = store
        .get_account_by_email("me@example.com")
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
            folder_id,
            remote_id: "remote-1".into(),
            internet_message_id: "<one@example.com>".into(),
            received_at: 1_000,
            first_seen_at: 1_000,
            subject: "Đơn hàng".into(),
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
    let message = store
        .list_unified_inbox_messages(false, 10)
        .unwrap()
        .remove(0);
    NewOutgoing {
        account_id: account.id,
        source_message_id: message.id,
        source_remote_id: "remote-1".into(),
        source_internet_id: "<one@example.com>".into(),
        content: DraftContent {
            mode: ReplyMode::Reply,
            to: vec![EmailAddress {
                name: "Shop".into(),
                address: "shop@example.com".into(),
            }],
            cc: vec![],
            subject: "Re: Đơn hàng".into(),
            body_text: "Chào bạn".into(),
        },
        quoted_text: "> hi\n".into(),
        headers: ReplyHeaders::default(),
    }
}

#[test]
fn one_unsent_reply_per_message_and_stale_revisions_are_refused() {
    let store = Store::open_in_memory(crypto()).unwrap();
    let new = seed(&store);
    let first = store.open_outgoing_draft(&new, 2_000).unwrap();
    let again = store.open_outgoing_draft(&new, 3_000).unwrap();
    assert_eq!(first.id, again.id);
    assert_eq!(first.content, new.content);

    let mut edited = first.content.clone();
    edited.body_text = "Được".into();
    let revision = store
        .save_outgoing_draft(first.id, first.revision, &edited, 4_000)
        .unwrap()
        .unwrap();
    assert!(
        store
            .save_outgoing_draft(first.id, first.revision, &edited, 5_000)
            .unwrap()
            .is_none()
    );
    assert!(!store.begin_send(first.id, first.revision, 5_000).unwrap());
    assert!(store.begin_send(first.id, revision, 5_000).unwrap());
    assert!(!store.begin_send(first.id, revision, 5_000).unwrap());
    assert!(!store.discard_outgoing(first.id).unwrap());

    assert!(
        store
            .finish_send(first.id, OutgoingState::Sent, None, 6_000)
            .unwrap()
    );
    let sent = store.get_outgoing(first.id).unwrap().unwrap();
    assert_eq!(sent.state, OutgoingState::Sent);
    assert_eq!(sent.sent_at, Some(6_000));
    let next = store.open_outgoing_draft(&new, 7_000).unwrap();
    assert_ne!(next.id, first.id);
}

#[test]
fn two_instances_of_the_database_cannot_both_claim_a_send() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vault.db");
    let a = Store::open(&path, crypto()).unwrap();
    let draft = a.open_outgoing_draft(&seed(&a), 2_000).unwrap();
    let b = Store::open(&path, crypto()).unwrap();
    let barrier = Arc::new(Barrier::new(2));
    let handles: Vec<_> = [a, b]
        .into_iter()
        .map(|store| {
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                store
                    .begin_send(draft.id, draft.revision, 3_000)
                    .unwrap_or(false)
            })
        })
        .collect();
    let wins = handles
        .into_iter()
        .map(|h| h.join().unwrap())
        .filter(|won| *won)
        .count();
    assert_eq!(wins, 1);
}

#[test]
fn reopening_turns_sending_into_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vault.db");
    let id = {
        let store = Store::open(&path, crypto()).unwrap();
        let draft = store.open_outgoing_draft(&seed(&store), 2_000).unwrap();
        assert!(store.begin_send(draft.id, draft.revision, 3_000).unwrap());
        draft.id
    };
    let store = Store::open(&path, crypto()).unwrap();
    assert_eq!(store.recover_interrupted_sends(4_000).unwrap(), 1);
    let row = store.get_outgoing(id).unwrap().unwrap();
    assert_eq!(row.state, OutgoingState::Unknown);
    assert!(!store.begin_send(id, row.revision, 5_000).unwrap());
}

#[derive(Debug, Clone, Copy)]
enum Op {
    Send,
    Resend,
    Finish(OutgoingState),
    Restart,
    Edit,
    ConfirmSent,
}

fn any_op() -> impl Strategy<Value = Op> {
    prop_oneof![
        Just(Op::Send),
        Just(Op::Resend),
        Just(Op::Finish(OutgoingState::Sent)),
        Just(Op::Finish(OutgoingState::Failed)),
        Just(Op::Finish(OutgoingState::Unknown)),
        Just(Op::Restart),
        Just(Op::Edit),
        Just(Op::ConfirmSent),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn unknown_only_becomes_sending_when_the_user_resends(
        ops in prop::collection::vec(any_op(), 0..30),
    ) {
        let store = Store::open_in_memory(crypto()).unwrap();
        let draft = store.open_outgoing_draft(&seed(&store), 2_000).unwrap();
        let id = draft.id;
        for (step, op) in ops.into_iter().enumerate() {
            let before = store.get_outgoing(id).unwrap().unwrap();
            let now = 3_000 + step as i64;
            match op {
                Op::Send => { store.begin_send(id, before.revision, now).unwrap(); }
                Op::Resend => { store.begin_resend(id, before.revision, now).unwrap(); }
                Op::Finish(state) => { store.finish_send(id, state, None, now).unwrap(); }
                Op::Restart => { store.recover_interrupted_sends(now).unwrap(); }
                Op::Edit => {
                    store.save_outgoing_draft(id, before.revision, &before.content, now).unwrap();
                }
                Op::ConfirmSent => { store.confirm_unknown_sent(id, now).unwrap(); }
            }
            let after = store.get_outgoing(id).unwrap().unwrap().state;
            if before.state == OutgoingState::Unknown && after == OutgoingState::Sending {
                prop_assert!(matches!(op, Op::Resend));
            }
            if before.state == OutgoingState::Sent {
                prop_assert_eq!(after, OutgoingState::Sent);
            }
        }
    }
}

#[test]
fn an_mcp_request_id_creates_one_draft_and_never_takes_over_a_users_reply() {
    let store = Store::open_in_memory(crypto()).unwrap();
    let new = seed(&store);
    let McpDraft::Created(first) = store.create_mcp_draft(&new, "req-1", 2_000).unwrap() else {
        panic!("expected a new draft");
    };
    assert!(store.is_mcp_draft(first.id).unwrap());
    let McpDraft::Replayed(again) = store.create_mcp_draft(&new, "req-1", 3_000).unwrap() else {
        panic!("expected a replay");
    };
    assert_eq!(again.id, first.id);
    assert!(matches!(
        store.create_mcp_draft(&new, "req-2", 3_000).unwrap(),
        McpDraft::Exists
    ));

    assert!(store.discard_outgoing(first.id).unwrap());
    let own = store.open_outgoing_draft(&new, 4_000).unwrap();
    assert!(!store.is_mcp_draft(own.id).unwrap());
    assert!(matches!(
        store.create_mcp_draft(&new, "req-3", 5_000).unwrap(),
        McpDraft::Exists
    ));
    assert_eq!(
        store.get_outgoing(own.id).unwrap().unwrap().content,
        own.content
    );
}

#[test]
fn the_hourly_send_budget_survives_reopening_the_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vault.db");
    let store = Store::open(&path, crypto()).unwrap();
    for n in 0..10 {
        assert!(store.reserve_mcp_send(10, 1_000 + n).unwrap());
    }
    drop(store);
    let store = Store::open(&path, crypto()).unwrap();
    assert!(!store.reserve_mcp_send(10, 2_000).unwrap());
    // A clock set back frees nothing.
    assert!(!store.reserve_mcp_send(10, 0).unwrap());
    // One hour after the first send there is room for exactly one more.
    assert!(store.reserve_mcp_send(10, 3_601_000).unwrap());
    assert!(!store.reserve_mcp_send(10, 3_601_000).unwrap());
}

#[test]
fn a_discarded_draft_id_is_never_issued_again() {
    let store = Store::open_in_memory(crypto()).unwrap();
    let new = seed(&store);
    let first = store.open_outgoing_draft(&new, 1_000).unwrap();
    assert!(store.discard_outgoing(first.id).unwrap());
    let McpDraft::Created(next) = store.create_mcp_draft(&new, "req-1", 2_000).unwrap() else {
        panic!("expected a new draft");
    };
    assert!(next.id > first.id);
}
