//! Builds the RFC 5322 message sent over SMTP.

use lettre::Address;
use lettre::message::header::ContentType;
use lettre::message::{Mailbox, Message};
use outlook_core::{EmailAddress, ReplyRequest, SendFailure};
use sha2::{Digest, Sha256};

use crate::reply_headers::reply_threading;

fn rejected(code: &str) -> SendFailure {
    SendFailure::Rejected { code: code.into() }
}

/// Header values must never carry a line break.
fn header_safe(value: &str) -> Result<&str, SendFailure> {
    if value.contains(['\r', '\n', '\0']) {
        Err(rejected("invalid_header"))
    } else {
        Ok(value)
    }
}

pub(crate) fn mail_address(address: &str) -> Result<Address, SendFailure> {
    header_safe(address)?
        .trim()
        .parse()
        .map_err(|_| rejected("invalid_address"))
}

fn mailbox(addr: &EmailAddress) -> Result<Mailbox, SendFailure> {
    let name = header_safe(&addr.name)?.trim();
    Ok(Mailbox::new(
        (!name.is_empty()).then(|| name.to_owned()),
        mail_address(&addr.address)?,
    ))
}

/// Stable for the same content of the same draft, so a user-requested resend
/// carries the same `Message-ID` and receivers can drop the duplicate.
fn message_id(req: &ReplyRequest, from: &Address) -> String {
    let mut hasher = Sha256::new();
    for part in [&req.local_id, &req.subject, &req.body_text] {
        hasher.update(part.as_bytes());
        hasher.update([0]);
    }
    let hex: String = hasher.finalize()[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("<{hex}@{}>", from.domain())
}

pub fn build_reply_mime(req: &ReplyRequest) -> Result<Vec<u8>, SendFailure> {
    if req.to.is_empty() {
        return Err(rejected("no_recipient"));
    }
    let from = mail_address(&req.from)?;
    let mut builder = Message::builder()
        .message_id(Some(message_id(req, &from)))
        .from(Mailbox::new(None, from))
        .subject(header_safe(&req.subject)?.to_owned());
    for addr in &req.to {
        builder = builder.to(mailbox(addr)?);
    }
    for addr in &req.cc {
        builder = builder.cc(mailbox(addr)?);
    }
    let (in_reply_to, references) = reply_threading(&req.headers, &req.source_message_id);
    if let Some(id) = in_reply_to {
        builder = builder.in_reply_to(id);
    }
    if !references.is_empty() {
        builder = builder.references(references);
    }

    let mut body = req.body_text.trim_end().to_owned();
    if !req.quoted_text.is_empty() {
        body.push_str("\n\n");
        body.push_str(&req.quoted_text);
    }
    let body = body.replace("\r\n", "\n").replace('\r', "\n");
    builder
        .header(ContentType::TEXT_PLAIN)
        .body(body)
        .map(|message| message.formatted())
        .map_err(|_| rejected("invalid_message"))
}

#[cfg(test)]
pub(crate) mod tests {
    use mail_parser::MessageParser;
    use outlook_core::{ReplyHeaders, ReplyMode, reply_subject};

    use super::*;

    pub(crate) fn request() -> ReplyRequest {
        let addr = |address: &str| EmailAddress {
            name: "Cửa hàng".into(),
            address: address.into(),
        };
        ReplyRequest {
            source_remote_id: "remote-1".into(),
            source_message_id: "<orig@example.com>".into(),
            mode: ReplyMode::ReplyAll,
            from: "me@example.com".into(),
            to: vec![addr("shop@example.com")],
            cc: vec![addr("team@example.com")],
            subject: reply_subject("Re: Đơn hàng đã được gửi"),
            body_text: "Cảm ơn bạn\n.dấu chấm".into(),
            quoted_text: "> xin chào\n".into(),
            headers: ReplyHeaders {
                references: vec!["<root@example.com>".into()],
                ..ReplyHeaders::default()
            },
            remote_draft_id: None,
            resend: false,
            local_id: "7.1000".into(),
        }
    }

    #[test]
    fn keeps_vietnamese_text_and_threading_headers() {
        let raw = build_reply_mime(&request()).unwrap();
        let message = MessageParser::default().parse(&raw).unwrap();
        assert_eq!(message.subject(), Some("Re: Đơn hàng đã được gửi"));
        assert_eq!(
            message.in_reply_to().and_then(|l| l.first()),
            Some("orig@example.com")
        );
        let references: Vec<_> = message.references().unwrap().iter().collect();
        assert_eq!(references, ["root@example.com", "orig@example.com"]);
        let text = message.body_text(0).unwrap().replace("\r\n", "\n");
        assert_eq!(text, "Cảm ơn bạn\n.dấu chấm\n\n> xin chào\n");
        assert_eq!(build_reply_mime(&request()).unwrap().len(), raw.len());
        assert!(!String::from_utf8_lossy(&raw).contains("Bcc"));
    }

    #[test]
    fn line_breaks_in_any_header_value_are_refused() {
        let inject = "x\r\nBcc: evil@example.com";
        let mut subject = request();
        subject.subject = inject.into();
        let mut name = request();
        name.to[0].name = inject.into();
        let mut address = request();
        address.cc[0].address = "a@example.com\r\nBcc: e@example.com".into();
        let mut from = request();
        from.from = "me@example.com\n".into();
        for req in [subject, name, address, from] {
            assert!(build_reply_mime(&req).is_err());
        }

        let mut ids = request();
        ids.source_message_id = inject.into();
        ids.headers.references = vec![inject.into()];
        let raw = String::from_utf8(build_reply_mime(&ids).unwrap()).unwrap();
        assert!(!raw.contains("evil@example.com"));
    }
}
