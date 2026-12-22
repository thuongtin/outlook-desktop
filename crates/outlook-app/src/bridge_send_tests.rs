use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use outlook_auth::{OAuthEndpoints, TokenManager};
use outlook_core::import::{ImportParseOptions, parse_import_text};
use outlook_core::{
    InstanceLock, OutgoingState, ReplyMode, ReplyRequest, SecretString, SendOutcome,
};
use outlook_mail::{DraftIdSink, MailSender};
use outlook_scheduler::{MailSenders, SendService};
use outlook_store::{
    DraftContent, InMemoryKeyProvider, NewStoredMessage, Store, UpsertFolderInput, VaultCrypto,
};

use super::*;

const EMAIL: &str = "alex@example.com";

#[derive(Default)]
struct CountingSender {
    calls: AtomicUsize,
}

#[async_trait]
impl MailSender for CountingSender {
    async fn send_reply(
        &self,
        _token: &SecretString,
        _req: &ReplyRequest,
        _sink: &dyn DraftIdSink,
    ) -> SendOutcome {
        self.calls.fetch_add(1, Ordering::SeqCst);
        tokio::task::yield_now().await;
        SendOutcome::Accepted
    }

    async fn check_unknown(
        &self,
        _token: &SecretString,
        _req: &ReplyRequest,
    ) -> Option<OutgoingState> {
        None
    }
}

struct Fixture {
    store: Store,
    sender: Arc<CountingSender>,
    replies: ReplyController,
    messages: [i64; 2],
    _dir: std::path::PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self._dir);
    }
}

fn fixture(name: &str, holds_lock: bool) -> Fixture {
    let crypto = VaultCrypto::from_provider(&InMemoryKeyProvider::from_bytes([9u8; 32])).unwrap();
    let store = Store::open_in_memory(crypto).unwrap();
    let parsed = parse_import_text(EMAIL, ImportParseOptions::default());
    store
        .import_accounts(&parsed.accounts, false, 1_000)
        .unwrap();
    let account = store.get_account_by_email(EMAIL).unwrap().unwrap();
    let token = SecretString::new("cached-access");
    store
        .save_rotated_tokens(&outlook_store::RotateTokensInput {
            account_id: account.id,
            email: EMAIL,
            refresh_token: &token,
            access_token: &token,
            access_expires_at: i64::MAX / 2,
            scope: "Mail.ReadWrite Mail.Send",
            detected_protocol: Some(outlook_core::ProtocolKind::Graph),
            client_id: None,
            now_ms: 1_100,
        })
        .unwrap();
    let folder = store
        .upsert_folder(
            &UpsertFolderInput {
                account_id: account.id,
                remote_id: "inbox".into(),
                display_name: "Inbox".into(),
                well_known_role: Some("inbox".into()),
                unread_count: 0,
                total_count: 2,
                imap_uidvalidity: None,
                imap_last_uid: None,
            },
            1_200,
        )
        .unwrap();
    let messages = ["first", "second"].map(|remote_id| {
        store
            .upsert_message(&NewStoredMessage {
                account_id: account.id,
                folder_id: folder,
                remote_id: remote_id.into(),
                internet_message_id: format!("<{remote_id}@example.com>"),
                received_at: 1_300,
                first_seen_at: 1_300,
                subject: remote_id.into(),
                sender_name: "Sam".into(),
                sender_email: "sam@example.com".into(),
                to_recipients: vec![
                    EmailAddress {
                        name: String::new(),
                        address: EMAIL.into(),
                    },
                    EmailAddress {
                        name: "Maya".into(),
                        address: "maya@example.com".into(),
                    },
                ],
                cc_recipients: vec![],
                snippet: "hello".into(),
                otp_code: None,
                priority: "normal".into(),
                is_read: true,
                has_attachments: false,
                size_bytes: 1,
            })
            .unwrap();
        store
            .list_messages(Some(account.id), Some(folder), false, 10)
            .unwrap()
            .into_iter()
            .find(|m| m.remote_id == remote_id)
            .unwrap()
            .id
    });

    let dir = std::env::temp_dir().join(format!("outlook-reply-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let sender = Arc::new(CountingSender::default());
    let service = holds_lock.then(|| {
        let lock = InstanceLock::try_acquire(&dir.join("mailbox.db"))
            .unwrap()
            .unwrap();
        let senders = MailSenders {
            graph: sender.clone(),
            imap: sender.clone(),
        };
        let tokens = TokenManager::new(store.clone(), OAuthEndpoints::default()).unwrap();
        Arc::new(SendService::new(
            store.clone(),
            tokens,
            senders,
            Arc::new(lock),
        ))
    });
    Fixture {
        replies: ReplyController::new(store.clone(), service, HeaderSource::CacheOnly),
        store,
        sender,
        messages,
        _dir: dir,
    }
}

fn with_body(row: &OutgoingMessage, body: &str) -> DraftContent {
    DraftContent {
        body_text: body.into(),
        ..row.content.clone()
    }
}

#[tokio::test]
async fn a_draft_is_still_there_after_visiting_another_message() {
    let f = fixture("switch", true);
    let [a, b] = f.messages;
    let first = f.replies.prepare(a, ReplyMode::Reply).await.unwrap();
    f.replies
        .save(first.id, first.revision, &with_body(&first, "half written"))
        .unwrap();
    let other = f.replies.prepare(b, ReplyMode::Reply).await.unwrap();
    assert_ne!(other.id, first.id);

    let back = f.replies.unsent_for(a).unwrap();
    assert_eq!(back.id, first.id);
    assert_eq!(back.content.body_text, "half written");
}

#[tokio::test]
async fn reply_all_keeps_the_text_and_adds_the_other_recipients() {
    let f = fixture("mode", true);
    let row = f
        .replies
        .prepare(f.messages[0], ReplyMode::Reply)
        .await
        .unwrap();
    f.replies
        .save(row.id, row.revision, &with_body(&row, "text"))
        .unwrap();
    assert_eq!(row.content.to.len(), 1);

    let all = f
        .replies
        .prepare(f.messages[0], ReplyMode::ReplyAll)
        .await
        .unwrap();
    assert_eq!(all.id, row.id);
    assert_eq!(all.content.body_text, "text");
    let everyone: Vec<_> = all
        .content
        .to
        .iter()
        .chain(&all.content.cc)
        .map(|a| a.address.as_str())
        .collect();
    assert_eq!(everyone, ["sam@example.com", "maya@example.com"]);
}

#[tokio::test]
async fn pressing_send_twice_sends_once() {
    let f = fixture("twice", true);
    let row = f
        .replies
        .prepare(f.messages[0], ReplyMode::Reply)
        .await
        .unwrap();
    let revision = f
        .replies
        .save(row.id, row.revision, &with_body(&row, "text"))
        .unwrap();

    let (one, two) = tokio::join!(
        f.replies.run(SendAction::Send, row.id, revision),
        f.replies.run(SendAction::Send, row.id, revision),
    );
    assert_eq!(f.sender.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        [one.is_ok(), two.is_ok()].iter().filter(|ok| **ok).count(),
        1
    );
    assert_eq!(
        f.store.get_outgoing(row.id).unwrap().unwrap().state,
        OutgoingState::Sent
    );
    assert!(f.replies.unsent_for(f.messages[0]).is_none());
}

#[tokio::test]
async fn a_second_instance_can_draft_but_not_send() {
    let f = fixture("second", false);
    let row = f
        .replies
        .prepare(f.messages[0], ReplyMode::Reply)
        .await
        .unwrap();
    assert!(!f.replies.can_send());
    let result = f.replies.run(SendAction::Send, row.id, row.revision).await;
    assert_eq!(
        result,
        Err("Another window is already running background tasks".to_owned())
    );
    assert!(!f.replies.mark_sent(row.id));
    assert_eq!(f.sender.calls.load(Ordering::SeqCst), 0);
}
