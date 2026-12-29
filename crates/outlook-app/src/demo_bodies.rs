//! Fake message bodies for `--demo-seed`, so the reader never tries to fetch them.

use outlook_core::EmailAddress;
use outlook_store::{Store, UpdateMessageBodyInput};

const PLAIN: &str = "Xin chào Alex,\n\nMã đăng nhập một lần của bạn là 854610.\n    - Mã có hiệu lực trong 10 phút.\n    - Không chia sẻ mã này với bất kỳ ai.\n\nKý tự đặc biệt: <b>không đậm</b> & \"nháy kép\"  (hai   dấu cách).\n\nTrân trọng,\nĐội hỗ trợ (dữ liệu mẫu)";

pub fn seed(store: &Store, account_id: i64, folder_id: i64) {
    let Ok(messages) = store.list_messages(Some(account_id), Some(folder_id), false, 10) else {
        return;
    };
    for message in messages {
        let body = match message.remote_id.as_str() {
            "demo-1" => PLAIN.to_owned(),
            _ => format!("Hello Alex,\n\n{}\n\nSample data only.", message.snippet),
        };
        let html = (message.remote_id == "demo-3").then(|| {
            "<p>Hello Alex,</p><p>We noticed a <b>new sign-in</b> to your dashboard.</p>\
             <ul><li>Device: macOS arm64</li><li>Location: sample city</li></ul>\
             <p>Sample data only.</p>"
                .to_owned()
        });
        let headers = format!(
            "From: {} <{}>\nTo: Alex Chen <alex.chen@outlook.com>\nSubject: {}\nMessage-ID: {}\nMIME-Version: 1.0\nContent-Type: text/plain; charset=utf-8\nReceived: from mail.example.com\n\tby mx.example.com; sample data",
            message.sender_name, message.sender_email, message.subject, message.internet_message_id
        );
        let _ = store.update_message_body(&UpdateMessageBodyInput {
            message_id: message.id,
            to_recipients: vec![EmailAddress {
                name: "Alex Chen".into(),
                address: "alex.chen@outlook.com".into(),
            }],
            cc_recipients: if message.remote_id == "demo-2" {
                [
                    ("Maya Lin", "maya@example.com"),
                    ("Sam Vo", "sam@example.com"),
                ]
                .map(|(name, address)| EmailAddress {
                    name: name.into(),
                    address: address.into(),
                })
                .to_vec()
            } else {
                Vec::new()
            },
            body_text: Some(body),
            body_html_sanitized: html,
            raw_headers: Some(headers),
            attachments: Vec::new(),
            has_blocked_remote_images: false,
            raw_mime_sha256: String::new(),
            size_bytes: message.size_bytes,
            otp_code: message.otp_code.clone(),
        });
    }
}

/// A disposable local scroll/search fixture. Intentionally reuse remote IDs
/// across accounts and timestamps within a folder.
pub fn history(store: &Store) -> anyhow::Result<()> {
    let now = outlook_scheduler::scheduler::now_epoch_ms();
    for (email, team) in [
        ("alex.chen@outlook.com", "Studio"),
        ("dev.ops.alerts@outlook.com", "Operations"),
    ] {
        let account = store.get_account_by_email(email)?.unwrap();
        let folder = store.upsert_folder(
            &outlook_store::UpsertFolderInput {
                account_id: account.id,
                remote_id: "inbox".into(),
                display_name: "Inbox".into(),
                well_known_role: Some("inbox".into()),
                unread_count: if team == "Studio" { 2 } else { 0 },
                total_count: if team == "Studio" { 543 } else { 540 },
                imap_uidvalidity: None,
                imap_last_uid: None,
            },
            now,
        )?;
        for batch in 0..6 {
            let rows = (batch * 90..(batch + 1) * 90)
                .map(|i| {
                    let (sender, subject, snippet) = match i % 4 {
                        0 => (
                            "Maya Lin",
                            "Project notes",
                            "The updated timeline is ready for review.",
                        ),
                        1 => (
                            "Jordan Wu",
                            "Design review",
                            "Here are the notes and decisions from this week.",
                        ),
                        2 => (
                            "Sam Vo",
                            "Weekly digest",
                            "New updates from your team are available.",
                        ),
                        _ => (
                            "Alex Chen",
                            "Meeting recap",
                            "I added the action items to the project calendar.",
                        ),
                    };
                    outlook_store::NewStoredMessage {
                        account_id: account.id,
                        folder_id: folder,
                        remote_id: format!("sample-{i}"),
                        internet_message_id: String::new(),
                        received_at: now - 7_200_000 - (i / 2) * 3_600_000,
                        first_seen_at: now,
                        subject: format!("{subject} · {team} {i:04}"),
                        sender_name: sender.into(),
                        sender_email: "team@example.invalid".into(),
                        to_recipients: vec![],
                        cc_recipients: vec![],
                        snippet: snippet.into(),
                        otp_code: None,
                        priority: "normal".into(),
                        is_read: true,
                        has_attachments: false,
                        size_bytes: 150,
                    }
                })
                .collect::<Vec<_>>();
            store.store_history_page(&rows)?;
        }
        let mut before = None;
        loop {
            let page = store.list_message_page(
                Some(account.id),
                Some(folder),
                false,
                false,
                before,
                100,
            )?;
            let Some(last) = page.last() else { break };
            before = Some((last.received_at, last.id));
            for message in page
                .into_iter()
                .filter(|m| m.remote_id.starts_with("sample-"))
            {
                store.update_message_body(&UpdateMessageBodyInput {
                    message_id: message.id,
                    to_recipients: vec![],
                    cc_recipients: vec![],
                    body_text: Some(format!(
                        "{}\n\n{}\n\nSample for {email}",
                        message.subject, message.snippet
                    )),
                    body_html_sanitized: None,
                    raw_headers: None,
                    attachments: vec![],
                    has_blocked_remote_images: false,
                    raw_mime_sha256: String::new(),
                    size_bytes: 150,
                    otp_code: None,
                })?;
            }
        }
        store.mark_account_checked(account.id, now, true)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn demo_history_keeps_same_remote_ids_separate() {
        let store = Store::open_in_memory(
            outlook_store::VaultCrypto::from_provider(
                &outlook_store::InMemoryKeyProvider::from_bytes([42; 32]),
            )
            .unwrap(),
        )
        .unwrap();
        crate::seed_demo_data(&store);
        history(&store).unwrap();
        let hits = store
            .search_messages_fts(&outlook_core::SearchQuery {
                text: "0539".into(),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].remote_id, hits[1].remote_id);
        assert_ne!(hits[0].account_id, hits[1].account_id);
        for row in hits {
            let detail = store.get_message_detail(row.id).unwrap().unwrap();
            assert!(detail.body_text.unwrap().contains(&row.account_email));
        }
    }
}
