//! Types and pure rules for replying to a stored message.

use chrono::DateTime;
use serde::{Deserialize, Serialize};

use crate::model::{EmailAddress, ProtocolKind};

/// Upper bound for the plain-text quote of the original message.
pub const MAX_QUOTED_BYTES: usize = 100 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReplyMode {
    Reply,
    ReplyAll,
}

impl ReplyMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Reply => "reply",
            Self::ReplyAll => "reply_all",
        }
    }

    pub fn from_db_str(raw: &str) -> Self {
        match raw {
            "reply_all" => Self::ReplyAll,
            _ => Self::Reply,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OutgoingState {
    Draft,
    Sending,
    Sent,
    /// Certainly not sent; safe to edit and send again.
    Failed,
    /// May have been sent; only the user decides what happens next.
    Unknown,
}

impl OutgoingState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Sending => "sending",
            Self::Sent => "sent",
            Self::Failed => "failed",
            Self::Unknown => "unknown",
        }
    }

    /// Unrecognized values map to `Unknown` so they are never resent automatically.
    pub fn from_db_str(raw: &str) -> Self {
        match raw {
            "draft" => Self::Draft,
            "sending" => Self::Sending,
            "sent" => Self::Sent,
            "failed" => Self::Failed,
            _ => Self::Unknown,
        }
    }

    pub fn is_editable(self) -> bool {
        matches!(self, Self::Draft | Self::Failed)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplyHeaders {
    pub message_id: Option<String>,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    pub reply_to: Vec<EmailAddress>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplyRequest {
    pub source_remote_id: String,
    /// `Message-ID` of the original message, possibly without angle brackets.
    pub source_message_id: String,
    pub mode: ReplyMode,
    pub from: String,
    pub to: Vec<EmailAddress>,
    pub cc: Vec<EmailAddress>,
    pub subject: String,
    pub body_text: String,
    pub quoted_text: String,
    pub headers: ReplyHeaders,
    pub remote_draft_id: Option<String>,
    /// The user asked to send the same message again after an unknown outcome:
    /// reuse the server draft as it is instead of rebuilding it.
    pub resend: bool,
    /// Stable identifier of the stored draft (used to derive the SMTP `Message-ID`).
    pub local_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendFailure {
    MissingPermission,
    SmtpDisabled,
    Unauthorized,
    RateLimited { retry_after_ms: Option<u64> },
    Rejected { code: String },
    NotSent { code: String },
}

impl SendFailure {
    pub fn code(&self) -> &str {
        match self {
            Self::MissingPermission => "missing_permission",
            Self::SmtpDisabled => "smtp_disabled",
            Self::Unauthorized => "unauthorized",
            Self::RateLimited { .. } => "rate_limited",
            Self::Rejected { code } | Self::NotSent { code } => code,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendOutcome {
    Accepted,
    Failed(SendFailure),
    Unknown { code: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendCapability {
    Yes,
    Missing,
    Unknown,
}

/// Reads the granted scope list. An empty list (imported tokens) is `Unknown`.
pub fn send_capability(protocol: ProtocolKind, granted_scope: &str) -> SendCapability {
    let names: Vec<String> = granted_scope
        .split_whitespace()
        .map(|s| s.rsplit('/').next().unwrap_or(s).to_ascii_lowercase())
        .collect();
    if names.is_empty() {
        return SendCapability::Unknown;
    }
    let has = |wanted: &str| names.iter().any(|n| n == wanted);
    let allowed = match protocol {
        ProtocolKind::Imap => has("smtp.send"),
        ProtocolKind::Graph | ProtocolKind::Auto => has("mail.send") && has("mail.readwrite"),
    };
    if allowed {
        SendCapability::Yes
    } else {
        SendCapability::Missing
    }
}

/// `Re: <subject>` without stacking prefixes and without line breaks.
pub fn reply_subject(original: &str) -> String {
    let flat = original
        .split(['\r', '\n'])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let already = flat
        .get(..3)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("re:"));
    if already {
        flat
    } else {
        format!("Re: {flat}").trim_end().to_owned()
    }
}

pub struct RecipientSource<'a> {
    pub own_address: &'a str,
    pub from: EmailAddress,
    pub reply_to: &'a [EmailAddress],
    pub to: &'a [EmailAddress],
    pub cc: &'a [EmailAddress],
}

/// Returns `(to, cc)` for a reply: `Reply-To` wins over `From`; reply-all adds the
/// original recipients; the account itself and duplicates are removed.
pub fn reply_recipients(
    mode: ReplyMode,
    source: &RecipientSource<'_>,
) -> (Vec<EmailAddress>, Vec<EmailAddress>) {
    let own = source.own_address.trim();
    let mut seen: Vec<String> = vec![own.to_lowercase()];
    let mut take = |list: &[EmailAddress]| -> Vec<EmailAddress> {
        let mut out = Vec::new();
        for addr in list {
            let key = addr.address.trim().to_lowercase();
            if key.is_empty() || seen.contains(&key) {
                continue;
            }
            seen.push(key);
            out.push(addr.clone());
        }
        out
    };

    let primary = if source.reply_to.is_empty() {
        std::slice::from_ref(&source.from)
    } else {
        source.reply_to
    };
    let mut to = take(primary);
    // Replying to a message the account sent itself addresses its recipients.
    if to.is_empty() {
        to = take(source.to);
    }
    let mut cc = Vec::new();
    if mode == ReplyMode::ReplyAll {
        to.extend(take(source.to));
        cc = take(source.cc);
    }
    (to, cc)
}

/// Plain-text quote with `> ` prefixes, capped at [`MAX_QUOTED_BYTES`].
pub fn quote_original(sender: &EmailAddress, received_at_ms: i64, body: &str) -> String {
    let date = DateTime::from_timestamp_millis(received_at_ms)
        .map(|d| d.format("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_default();
    let who = if sender.name.trim().is_empty() {
        format!("<{}>", sender.address)
    } else {
        format!("{} <{}>", sender.name.trim(), sender.address)
    };
    let mut out = format!("On {date}, {who} wrote:\n");
    for line in body.replace("\r\n", "\n").replace('\r', "\n").lines() {
        let quoted = if line.starts_with('>') {
            format!(">{line}\n")
        } else {
            format!("> {line}\n")
        };
        if out.len() + quoted.len() > MAX_QUOTED_BYTES {
            break;
        }
        out.push_str(&quoted);
    }
    out
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn addr(address: &str) -> EmailAddress {
        EmailAddress {
            name: String::new(),
            address: address.into(),
        }
    }

    fn addresses(list: &[EmailAddress]) -> Vec<&str> {
        list.iter().map(|a| a.address.as_str()).collect()
    }

    #[test]
    fn capability_compares_the_last_scope_segment() {
        let graph =
            "https://graph.microsoft.com/Mail.Send https://graph.microsoft.com/mail.readwrite";
        assert_eq!(
            send_capability(ProtocolKind::Graph, graph),
            SendCapability::Yes
        );
        assert_eq!(
            send_capability(ProtocolKind::Graph, "Mail.ReadWrite"),
            SendCapability::Missing
        );
        assert_eq!(
            send_capability(ProtocolKind::Imap, "https://outlook.office.com/SMTP.Send"),
            SendCapability::Yes
        );
        assert_eq!(
            send_capability(ProtocolKind::Imap, graph),
            SendCapability::Missing
        );
        assert_eq!(
            send_capability(ProtocolKind::Graph, "  "),
            SendCapability::Unknown
        );
    }

    #[test]
    fn subject_gets_one_prefix_and_no_line_breaks() {
        assert_eq!(reply_subject("Đơn hàng #1"), "Re: Đơn hàng #1");
        assert_eq!(reply_subject("RE: Đơn hàng"), "RE: Đơn hàng");
        assert_eq!(
            reply_subject("a\r\nBcc: x@example.com"),
            "Re: a Bcc: x@example.com"
        );
        assert_eq!(reply_subject(""), "Re:");
    }

    #[test]
    fn reply_prefers_reply_to_and_reply_all_drops_self_and_duplicates() {
        let reply_to = [addr("relay@example.com")];
        let to = [addr("Me@example.com"), addr("b@example.com")];
        let cc = [addr("RELAY@example.com"), addr("c@example.com")];
        let source = RecipientSource {
            own_address: "me@example.com",
            from: addr("shop@example.com"),
            reply_to: &reply_to,
            to: &to,
            cc: &cc,
        };
        let (to_only, none) = reply_recipients(ReplyMode::Reply, &source);
        assert_eq!(addresses(&to_only), ["relay@example.com"]);
        assert!(none.is_empty());
        let (all_to, all_cc) = reply_recipients(ReplyMode::ReplyAll, &source);
        assert_eq!(addresses(&all_to), ["relay@example.com", "b@example.com"]);
        assert_eq!(addresses(&all_cc), ["c@example.com"]);
    }

    #[test]
    fn replying_to_own_message_addresses_its_recipients() {
        let to = [addr("b@example.com")];
        let source = RecipientSource {
            own_address: "me@example.com",
            from: addr("me@example.com"),
            reply_to: &[],
            to: &to,
            cc: &[],
        };
        let (got, _) = reply_recipients(ReplyMode::Reply, &source);
        assert_eq!(addresses(&got), ["b@example.com"]);
    }

    #[test]
    fn quote_prefixes_lines_and_stays_bounded() {
        let quoted = quote_original(&addr("a@example.com"), 0, "hi\r\n> older");
        assert_eq!(
            quoted,
            "On 1970-01-01 00:00 UTC, <a@example.com> wrote:\n> hi\n>> older\n"
        );
        let long = "x".repeat(200) + "\n";
        let huge = quote_original(&addr("a@example.com"), 0, &long.repeat(2000));
        assert!(huge.len() <= MAX_QUOTED_BYTES);
    }

    proptest! {
        #[test]
        fn recipients_never_contain_self_or_duplicates(
            names in prop::collection::vec("(me|a|b|c|A|ME)@example\\.com", 0..8),
            split in 0usize..8,
        ) {
            let list: Vec<EmailAddress> = names.iter().map(|n| addr(n)).collect();
            let at = split.min(list.len());
            let source = RecipientSource {
                own_address: "me@example.com",
                from: addr("a@example.com"),
                reply_to: &[],
                to: &list[..at],
                cc: &list[at..],
            };
            let (to, cc) = reply_recipients(ReplyMode::ReplyAll, &source);
            let mut keys: Vec<String> =
                to.iter().chain(&cc).map(|a| a.address.to_lowercase()).collect();
            prop_assert!(!keys.contains(&"me@example.com".to_owned()));
            let total = keys.len();
            keys.sort();
            keys.dedup();
            prop_assert_eq!(keys.len(), total);
        }
    }
}
