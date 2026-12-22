//! What a notification says.

use std::sync::LazyLock;

use chrono::{Local, TimeZone};
use outlook_core::{detect_otp, redact_secrets_in_text};
use outlook_scheduler::rule_worker::{MatchedMail, NotificationPolicy};
use outlook_store::Store;
use regex::Regex;

/// Telegram accepts 4096 characters; stay clear of it.
const MAX_MESSAGE_CHARS: usize = 3_500;
const MAX_FIELD_CHARS: usize = 300;
const MAX_EXCERPT_CHARS: usize = 300;
const MASK: &str = "••••";

static LINK_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)\b(?:https?://|www\.)[^\s<>"]+"#).expect("link regex"));

/// Reads the Telegram settings each time, so changes apply without a restart.
pub struct TelegramPolicy {
    store: Store,
}

impl TelegramPolicy {
    pub fn new(store: Store) -> Self {
        Self { store }
    }
}

impl NotificationPolicy for TelegramPolicy {
    fn ready(&self) -> bool {
        self.store.telegram_ready().unwrap_or(false)
    }

    fn wants_excerpt(&self) -> bool {
        self.store
            .load_telegram_config()
            .is_ok_and(|config| config.include_excerpt)
    }

    fn payload(&self, mail: &MatchedMail<'_>) -> String {
        render(mail, self.wants_excerpt())
    }
}

/// Cuts at `max` characters without leaving a dangling emoji joiner.
fn truncate(text: &str, max: usize) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max).collect();
    if chars.next().is_none() {
        return head;
    }
    let mut head: String = head.chars().take(max.saturating_sub(1)).collect();
    while head.ends_with(['\u{200d}', '\u{fe0f}']) {
        head.pop();
    }
    head.push('…');
    head
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Hides every one-time code the detector finds, using `context` to recognise them.
fn mask_codes(subject: &str, context: &str, text: &str) -> String {
    let mut text = text.to_owned();
    let mut context = context.to_owned();
    let mut subject = subject.to_owned();
    for _ in 0..8 {
        let Some(code) = detect_otp(&subject, &context).code else {
            break;
        };
        // The detector reports "123 456" and "123-456" as "123456".
        let pattern: Vec<String> = code
            .chars()
            .map(|c| regex::escape(&c.to_string()))
            .collect();
        let Ok(found) = Regex::new(&pattern.join("[ -]?")) else {
            break;
        };
        text = found.replace_all(&text, MASK).into_owned();
        let next_context = found.replace_all(&context, MASK).into_owned();
        let next_subject = found.replace_all(&subject, MASK).into_owned();
        if next_context == context && next_subject == subject {
            break;
        }
        context = next_context;
        subject = next_subject;
    }
    text
}

fn field(mail: &MatchedMail<'_>, context: &str, value: &str) -> String {
    let masked = mask_codes(mail.subject, context, value);
    truncate(&one_line(&masked), MAX_FIELD_CHARS)
}

/// The message minus the quoted mail. The fields above it are single lines, so the
/// first blank line starts the excerpt.
pub(crate) fn without_excerpt(payload: &str) -> &str {
    payload.split_once("\n\n").map_or(payload, |(head, _)| head)
}

fn render(mail: &MatchedMail<'_>, include_excerpt: bool) -> String {
    let context = mail
        .body
        .filter(|b| !b.trim().is_empty())
        .unwrap_or(mail.snippet);
    let sender = if mail.sender_name.trim().is_empty() {
        mail.sender_email.to_owned()
    } else {
        format!("{} <{}>", mail.sender_name, mail.sender_email)
    };
    let received = Local
        .timestamp_millis_opt(mail.received_at)
        .single()
        .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default();
    let folder = if mail.in_junk { "\nFolder: Junk" } else { "" };
    let mut text = format!(
        "Rule: {}\nAccount: {}{folder}\nFrom: {}\nSubject: {}\nReceived: {received}",
        truncate(&one_line(&mail.rule_names.join(", ")), MAX_FIELD_CHARS),
        mail.account,
        field(mail, context, &sender),
        field(mail, context, mail.subject),
    );
    if include_excerpt {
        // Links often carry sign-in or reset keys.
        let clean = LINK_RE.replace_all(context, "[link]");
        let masked = mask_codes(mail.subject, context, &redact_secrets_in_text(&clean));
        let excerpt = truncate(&one_line(&masked), MAX_EXCERPT_CHARS);
        if !excerpt.is_empty() {
            text.push_str("\n\n");
            text.push_str(&excerpt);
        }
    }
    truncate(&text, MAX_MESSAGE_CHARS)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mail<'a>(names: &'a [String], subject: &'a str, body: &'a str) -> MatchedMail<'a> {
        MatchedMail {
            rule_names: names,
            account: "seller@example.com",
            sender_name: "Shop",
            sender_email: "no-reply@example.com",
            subject,
            in_junk: false,
            received_at: 1_700_000_000_000,
            snippet: "",
            body: Some(body),
        }
    }

    #[test]
    fn default_message_lists_the_fields_and_a_short_excerpt() {
        let names = vec!["Sale".to_owned(), "Buyer".to_owned()];
        let body = format!(
            "Your item sold.\n\nSee https://example.com/o?key=abc {}",
            "x ".repeat(400)
        );
        let text = render(&mail(&names, "You made a sale", &body), true);
        assert!(text.starts_with("Rule: Sale, Buyer\nAccount: seller@example.com\n"));
        assert!(text.contains("From: Shop <no-reply@example.com>\nSubject: You made a sale\n"));
        assert!(text.contains("Received: 2023-11-1"));
        let excerpt = text.split("\n\n").nth(1).unwrap();
        assert!(excerpt.starts_with("Your item sold. See [link]"));
        assert_eq!(excerpt.chars().count(), MAX_EXCERPT_CHARS);
        assert!(!text.contains("key=abc"));

        let without = render(&mail(&names, "You made a sale", &body), false);
        assert!(!without.contains("Your item sold"));
        assert_eq!(without_excerpt(&text), without);
    }

    #[test]
    fn junk_mail_is_labelled_on_its_own_line_above_the_excerpt() {
        let names = vec!["Sale".to_owned()];
        let mut matched = mail(&names, "Your item sold", "Ship it today");
        assert!(!render(&matched, true).contains("Junk"));
        matched.in_junk = true;
        let text = render(&matched, true);
        assert!(text.contains("\nFolder: Junk\nFrom: "), "{text}");
        assert!(without_excerpt(&text).contains("Folder: Junk"));
        assert!(text.ends_with("\n\nShip it today"));
    }

    #[test]
    fn one_time_codes_are_masked_in_subject_and_excerpt() {
        let names = vec!["Any".to_owned()];
        let text = render(
            &mail(
                &names,
                "Your verification code is 482913",
                "Use this code: 482 913 to sign in. Your security code is 771204.",
            ),
            true,
        );
        assert!(
            !text.contains("482913") && !text.contains("482 913"),
            "{text}"
        );
        assert!(!text.contains("771204"), "{text}");
        assert!(text.contains(MASK));
    }

    #[test]
    fn truncation_keeps_whole_characters() {
        let long = "👨‍👩‍👧 ngày ".repeat(1_000);
        let names = vec![long.clone()];
        let text = render(&mail(&names, &long, &long), true);
        assert!(text.chars().count() <= MAX_MESSAGE_CHARS);
        for max in 1..12 {
            let cut = truncate("👨‍👩‍👧 abcdef ghijk", max);
            assert!(cut.chars().count() <= max);
            assert!(!cut.trim_end_matches('…').ends_with('\u{200d}'));
        }
        assert_eq!(truncate("abc", 3), "abc");
    }
}
