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
