//! Threading headers of the original message.

use mail_parser::{AddressList, MessageParser, TextList};
use outlook_core::{EmailAddress, ReplyHeaders};

/// Stored raw headers are cut at this size; at or above it they may be incomplete
/// and the raw message has to be downloaded again.
pub const RAW_HEADERS_LIMIT: usize = 16 * 1024;

pub fn headers_truncated(raw_headers: &str) -> bool {
    raw_headers.len() >= RAW_HEADERS_LIMIT
}

/// Parses a raw message or just its header block.
pub fn parse_reply_headers(raw: &[u8]) -> ReplyHeaders {
    let mut block = raw.to_vec();
    if !raw.windows(4).any(|w| w == b"\r\n\r\n") && !raw.windows(2).any(|w| w == b"\n\n") {
        block.extend_from_slice(b"\r\n\r\n");
    }
    let Some(message) = MessageParser::default().parse_headers(&block) else {
        return ReplyHeaders::default();
    };
    ReplyHeaders {
        message_id: message.message_id().and_then(bracketed),
        in_reply_to: id_list(message.in_reply_to()).into_iter().next(),
        references: id_list(message.references()),
        reply_to: message.reply_to().map(addresses).unwrap_or_default(),
    }
}

/// `(In-Reply-To, References)` for a reply, per RFC 5322 section 3.6.4.
pub fn reply_threading(
    headers: &ReplyHeaders,
    source_message_id: &str,
) -> (Option<String>, String) {
    let original = headers
        .message_id
        .as_deref()
        .and_then(bracketed)
        .or_else(|| bracketed(source_message_id));
    let mut chain: Vec<String> = headers
        .references
        .iter()
        .filter_map(|id| bracketed(id))
        .collect();
    if chain.is_empty() {
        chain.extend(headers.in_reply_to.as_deref().and_then(bracketed));
    }
    if let Some(id) = &original
        && !chain.contains(id)
    {
        chain.push(id.clone());
    }
    (original, chain.join(" "))
}

/// Normalizes a message id to `<id>`; ids with whitespace or line breaks are dropped.
pub(crate) fn bracketed(id: &str) -> Option<String> {
    let inner = id.trim().trim_start_matches('<').trim_end_matches('>');
    let valid = !inner.is_empty()
        && !inner
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '<' || c == '>');
    valid.then(|| format!("<{inner}>"))
}

fn id_list(list: Option<TextList<'_>>) -> Vec<String> {
    list.map(|list| list.iter().filter_map(bracketed).collect())
        .unwrap_or_default()
}

fn addresses(list: AddressList<'_>) -> Vec<EmailAddress> {
    list.mailboxes()
        .filter_map(|mailbox| {
            let address = mailbox.address()?.trim().to_owned();
            (!address.is_empty()).then(|| EmailAddress {
                name: mailbox.name().unwrap_or_default().to_owned(),
                address,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_ids_and_reply_to_from_a_header_block() {
        let raw = "Message-ID: <c@example.com>\r\nIn-Reply-To: <b@example.com>\r\n\
                   References: <a@example.com>\r\n <b@example.com>\r\n\
                   Reply-To: =?utf-8?q?C=E1=BB=ADa_h=C3=A0ng?= <relay@example.com>";
        let headers = parse_reply_headers(raw.as_bytes());
        assert_eq!(headers.message_id.as_deref(), Some("<c@example.com>"));
        assert_eq!(headers.in_reply_to.as_deref(), Some("<b@example.com>"));
        assert_eq!(headers.references, ["<a@example.com>", "<b@example.com>"]);
        assert_eq!(headers.reply_to[0].address, "relay@example.com");
        assert_eq!(headers.reply_to[0].name, "Cửa hàng");

        let (in_reply_to, references) = reply_threading(&headers, "");
        assert_eq!(in_reply_to.as_deref(), Some("<c@example.com>"));
        assert_eq!(
            references,
            "<a@example.com> <b@example.com> <c@example.com>"
        );
    }

    #[test]
    fn falls_back_to_in_reply_to_and_the_stored_message_id() {
        let headers = ReplyHeaders {
            in_reply_to: Some("p@example.com".into()),
            ..ReplyHeaders::default()
        };
        let (in_reply_to, references) = reply_threading(&headers, "me@example.com");
        assert_eq!(in_reply_to.as_deref(), Some("<me@example.com>"));
        assert_eq!(references, "<p@example.com> <me@example.com>");
        assert_eq!(bracketed("a@b>\r\nBcc: x@example.com"), None);
        assert!(!headers_truncated("short"));
        assert!(headers_truncated(&"x".repeat(RAW_HEADERS_LIMIT)));
    }
}
