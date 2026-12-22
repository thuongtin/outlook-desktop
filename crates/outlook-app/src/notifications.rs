use std::collections::{HashSet, VecDeque};

use outlook_core::{AppSettings, NewMessageNotice, OutgoingState, redact_secrets_in_text};

#[cfg(all(not(test), target_os = "macos"))]
mod macos;
#[cfg(all(not(test), target_os = "macos"))]
use macos as platform;
#[cfg(any(test, target_os = "windows"))]
mod serial;

const MAX_INDIVIDUAL: usize = 3;
const RECENT_MESSAGES: usize = 16_384;
pub(crate) const SUPPRESSED: &str = "Native notifications are unavailable in this launch mode.";

#[cfg(any(test, target_os = "macos"))]
const NOTIFICATIONS_OFF: &str = "Notifications are off. Turn on Allow notifications in System Settings > Notifications > Outlook Desktop.";

/// `UNErrorCodeNotificationsNotAllowed`: how macOS reports a refusal.
#[cfg(any(test, target_os = "macos"))]
fn not_allowed(domain: &str, code: isize) -> bool {
    domain == "UNErrorDomain" && code == 1
}

/// What to tell the user about a macOS answer, `None` when there is nothing to
/// report. `error` is the NSError domain and code; `fallback` covers any error
/// that is not a refusal, and only those are logged.
#[cfg(any(test, target_os = "macos"))]
fn macos_failure(
    granted: bool,
    error: Option<(&str, isize)>,
    fallback: &'static str,
) -> Option<&'static str> {
    match error {
        Some((domain, code)) if !not_allowed(domain, code) => {
            tracing::warn!(domain, code, "macOS notification request failed");
            Some(fallback)
        }
        None if granted => None,
        _ => Some(NOTIFICATIONS_OFF),
    }
}

#[derive(Clone, Copy)]
pub(crate) struct NativeNotifications {
    automatic: bool,
    test_button: bool,
}

impl NativeNotifications {
    pub(crate) fn new(fixture: bool, allow_test: bool) -> Self {
        let available = (!fixture || allow_test) && platform::available();
        Self {
            automatic: available && !fixture,
            test_button: available,
        }
    }

    pub(crate) fn authorize(self) {
        if self.automatic {
            platform::authorize(|_| {});
        }
    }

    /// Asked when MCP sending is on, whatever the new-mail setting says: a reply
    /// sent by a client must be able to announce itself.
    pub(crate) fn authorize_replies(
        self,
        report: impl Fn(Result<(), &'static str>) + Send + Sync + 'static,
    ) {
        if self.test_button {
            platform::authorize(report);
        }
    }

    pub(crate) fn check(
        self,
        notices: &[NewMessageNotice],
        settings: &AppSettings,
        policy: &mut NotificationPolicy,
    ) {
        if self.automatic {
            for notice in policy.plan(notices, settings) {
                platform::send(notice, settings.notify_sound, false, |_| {});
            }
        }
    }

    /// A reply that left on an MCP client's request. Shown whatever the new-mail
    /// notification settings say: the user did not press Send themselves.
    pub(crate) fn mcp_reply(self, state: OutgoingState) {
        // `test_button` is set whenever this launch may post notifications at all.
        if self.test_button {
            platform::send(mcp_notice(state), true, false, |_| {});
        }
    }

    pub(crate) fn send_test(
        self,
        sound: bool,
        report: impl Fn(Result<(), &'static str>) + Send + Sync + 'static,
    ) {
        if !self.test_button {
            report(Err(SUPPRESSED));
            return;
        }
        platform::send(
            Notice {
                title: "Outlook Desktop".into(),
                body: "This is a test notification.".into(),
            },
            sound,
            true,
            report,
        );
    }
}

#[derive(PartialEq, Eq)]
struct Notice {
    title: String,
    body: String,
}

/// No recipient, subject or text: notifications can be read on a lock screen.
fn mcp_notice(state: OutgoingState) -> Notice {
    Notice {
        title: "Outlook Desktop: Reply sent through MCP".into(),
        body: if state == OutgoingState::Sent {
            "An AI client sent a reply. Check it in the app.".into()
        } else {
            "An AI client tried to send a reply and the result is unknown. Check it in the app."
                .into()
        },
    }
}

type MessageKey = (i64, String);

#[derive(Default)]
pub(crate) struct NotificationPolicy {
    recent: HashSet<MessageKey>,
    order: VecDeque<MessageKey>,
}

impl NotificationPolicy {
    fn plan(&mut self, items: &[NewMessageNotice], settings: &AppSettings) -> Vec<Notice> {
        let mut candidates = Vec::new();
        // The store only emits new remote IDs. This window additionally suppresses event
        // replays and alternate remote IDs with the same Internet Message-ID.
        let mut event_keys = HashSet::new();
        for item in items {
            if !event_keys.insert((item.account_id, item.message_key.as_str())) {
                continue;
            }
            if !self
                .recent
                .insert((item.account_id, item.message_key.clone()))
            {
                continue;
            }
            self.order
                .push_back((item.account_id, item.message_key.clone()));
            if self.order.len() > RECENT_MESSAGES
                && let Some(expired) = self.order.pop_front()
            {
                self.recent.remove(&expired);
            }
            let otp = item.otp_code.as_deref().filter(|code| valid_code(code));
            if settings.notifications_enabled
                && (!settings.notify_otp_only || otp.is_some() || item.high_priority)
            {
                candidates.push((item, otp));
            }
        }
        candidates.sort_by_key(|(item, code)| (code.is_none(), !item.high_priority));
        if candidates.len() > MAX_INDIVIDUAL {
            let accounts: HashSet<_> = candidates.iter().map(|(item, _)| item.account_id).collect();
            let otp_count = candidates.iter().filter(|(_, code)| code.is_some()).count();
            let total = candidates.len();
            let mailboxes = accounts.len();
            let message_label = "messages";
            let account_label = if mailboxes == 1 {
                "account"
            } else {
                "accounts"
            };
            return vec![Notice {
                title: if otp_count == 0 {
                    "Outlook Desktop: New mail".into()
                } else {
                    "Outlook Desktop: Verification codes".into()
                },
                body: format!(
                    "{total} new {message_label} across {mailboxes} {account_label} ({otp_count} OTP)"
                ),
            }];
        }
        candidates
            .into_iter()
            .map(|(item, otp)| {
                let source = match sender_domain(&item.sender_email) {
                    Some(domain) => format!("Mailbox #{} · From {domain}", item.account_id),
                    None => format!("Mailbox #{}", item.account_id),
                };
                match otp {
                    Some(code) => Notice {
                        title: "Outlook Desktop: Verification code".into(),
                        body: format!("{code} · {source}"),
                    },
                    None => Notice {
                        title: if item.high_priority {
                            "Outlook Desktop: Security message".into()
                        } else {
                            "Outlook Desktop: New mail".into()
                        },
                        body: source,
                    },
                }
            })
            .collect()
    }
}

fn valid_code(code: &str) -> bool {
    (4..=10).contains(&code.len())
        && code
            .bytes()
            .all(|b| b.is_ascii_digit() || b.is_ascii_uppercase())
        && code.bytes().any(|b| b.is_ascii_digit())
}

fn sender_domain(address: &str) -> Option<&str> {
    // Avoid exposing names, local parts, and arbitrary mail header text on the lock screen.
    if redact_secrets_in_text(address) != address || address.chars().any(char::is_whitespace) {
        return None;
    }
    let (local, domain) = address.split_once('@')?;
    (!local.is_empty()
        && domain.len() <= 80
        && domain.contains('.')
        && domain.split('.').all(|part| {
            !part.is_empty()
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphabetic() || b == b'-' || b.is_ascii_digit())
        }))
    .then_some(domain)
}

#[cfg(all(not(test), target_os = "windows"))]
mod platform {
    use super::Notice;
    use super::serial::{Job, SerialQueue};
    use std::sync::Arc;
    use tauri_winrt_notification::{Sound, Toast};

    /// `Toast::show` is a blocking COM call that pumps window messages. On the
    /// UI thread that redraws the window while GPUI still holds the app, so
    /// every toast is shown from here.
    static TOASTS: SerialQueue = SerialQueue::new(spawn_toast_thread);

    fn spawn_toast_thread(work: Job) -> std::io::Result<()> {
        std::thread::Builder::new()
            .name("windows-toast".into())
            .spawn(work)
            .map(drop)
    }

    pub(super) fn available() -> bool {
        true
    }

    pub(super) fn authorize(_: impl Fn(Result<(), &'static str>)) {}

    pub(super) fn send(
        notice: Notice,
        sound: bool,
        _test: bool,
        report: impl Fn(Result<(), &'static str>) + Send + Sync + 'static,
    ) {
        let report = Arc::new(report);
        let shown = report.clone();
        if let Err(error) = TOASTS.submit(Box::new(move || shown(show(&notice, sound)))) {
            tracing::warn!(%error, "Windows notification thread unavailable");
            report(Err("Windows could not start the notification thread."));
        }
    }

    fn show(notice: &Notice, sound: bool) -> Result<(), &'static str> {
        // The Windows installer must register this AppUserModelID for toast delivery.
        Toast::new("ThuongTin.OutlookDesktop")
            .title(&notice.title)
            .text1(&notice.body)
            .sound(sound.then_some(Sound::Default))
            .show()
            .map_err(|_| "Windows could not submit the toast. Check app registration and system notification settings.")
    }
}

#[cfg(any(test, not(any(target_os = "macos", target_os = "windows"))))]
mod platform {
    use super::{Notice, SUPPRESSED};

    pub(super) fn available() -> bool {
        false
    }

    pub(super) fn authorize(_: impl Fn(Result<(), &'static str>)) {}

    pub(super) fn send(
        _notice: Notice,
        _sound: bool,
        _test: bool,
        report: impl Fn(Result<(), &'static str>),
    ) {
        report(Err(SUPPRESSED));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(account_id: i64, id: &str, otp: Option<&str>, high: bool) -> NewMessageNotice {
        NewMessageNotice {
            account_id,
            message_key: id.into(),
            sender_email: "noreply@example.com".into(),
            otp_code: otp.map(str::to_owned),
            high_priority: high,
        }
    }

    #[test]
    fn verification_codes_precede_security_alerts_and_regular_mail() {
        let notices = NotificationPolicy::default().plan(
            &[
                message(1, "a", None, false),
                message(2, "b", None, true),
                message(2, "c", Some("AB1234"), true),
            ],
            &AppSettings::default(),
        );
        assert_eq!(notices.len(), 3);
        assert_eq!(notices[0].title, "Outlook Desktop: Verification code");
        assert_eq!(notices[0].body, "AB1234 · Mailbox #2 · From example.com");
        assert!(notices[1].title.ends_with("Security message"));
        assert!(notices[2].title.ends_with("New mail"));
    }

    #[test]
    fn burst_counts_unique_messages_accounts_and_codes_after_filtering() {
        let mut items: Vec<_> = (0..5)
            .map(|i| message(i % 2, &i.to_string(), (i < 2).then_some("123456"), i < 4))
            .collect();
        items.push(items[0].clone());
        let settings = AppSettings {
            notify_otp_only: true,
            ..AppSettings::default()
        };
        let mut policy = NotificationPolicy::default();
        let notices = policy.plan(&items, &settings);
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].body, "4 new messages across 2 accounts (2 OTP)");
        assert!(policy.plan(&items, &settings).is_empty());
    }

    #[test]
    fn deduplication_is_per_mailbox_and_message_not_code_value() {
        let a = message(1, "same-id", Some("123456"), true);
        let b = message(2, "same-id", Some("123456"), true);
        let c = message(1, "fresh-id", Some("123456"), true);
        let settings = AppSettings::default();
        let mut policy = NotificationPolicy::default();
        assert_eq!(policy.plan(&[a.clone(), a.clone(), b], &settings).len(), 2);
        assert!(policy.plan(&[a], &settings).is_empty());
        assert_eq!(policy.plan(&[c], &settings).len(), 1);
    }

    #[test]
    fn does_not_render_credentials_or_freeform_sender_headers() {
        for (sender, secret) in [
            (
                "M.C501_BAY_token_0123456789abcdef@example.com",
                "M.C501_BAY_token",
            ),
            ("password=hunter2@example.com", "hunter2"),
            (
                "Bearer eyJmockTokenString@example.com",
                "eyJmockTokenString",
            ),
            ("private-sender@example.com", "private-sender"),
        ] {
            let mut item = message(1, "password=credential", Some("refresh_token=abcdef"), true);
            item.sender_email = sender.into();
            let notices = NotificationPolicy::default().plan(&[item], &AppSettings::default());
            assert_eq!(notices[0].title, "Outlook Desktop: Security message");
            assert!(notices[0].body.contains("Mailbox #1"));
            for forbidden in [secret, "refresh_token", "credential", "abcdef"] {
                assert!(!notices[0].body.contains(forbidden));
            }
        }
    }

    #[test]
    fn disabled_settings_do_not_queue_a_replay() {
        let item = message(1, "a", Some("123456"), true);
        let settings = AppSettings {
            notifications_enabled: false,
            ..AppSettings::default()
        };
        let mut policy = NotificationPolicy::default();
        assert!(
            policy
                .plan(std::slice::from_ref(&item), &settings)
                .is_empty()
        );
        assert!(policy.plan(&[item], &AppSettings::default()).is_empty());
    }

    const OTHER: &str = "generic";

    #[test]
    fn granted_permission_reports_nothing() {
        assert_eq!(macos_failure(true, None, OTHER), None);
    }

    #[test]
    fn refusal_without_an_error_names_the_settings_path() {
        let message = macos_failure(false, None, OTHER);
        assert_eq!(message, Some(NOTIFICATIONS_OFF));
        assert!(NOTIFICATIONS_OFF.contains("System Settings > Notifications > Outlook Desktop"));
    }

    #[test]
    fn not_allowed_error_is_a_refusal() {
        for granted in [false, true] {
            let error = Some(("UNErrorDomain", 1));
            assert_eq!(
                macos_failure(granted, error, OTHER),
                Some(NOTIFICATIONS_OFF)
            );
        }
    }

    #[test]
    fn any_other_error_keeps_the_generic_message() {
        for error in [("UNErrorDomain", 100), ("NSCocoaErrorDomain", 1)] {
            assert_eq!(macos_failure(false, Some(error), OTHER), Some(OTHER));
        }
    }

    #[test]
    fn native_delivery_is_inert_in_tests_even_with_fixture_override() {
        for (fixture, allow_test) in [(false, false), (true, false), (true, true)] {
            let native = NativeNotifications::new(fixture, allow_test);
            assert!(!native.automatic);
            native.send_test(true, |result| assert_eq!(result, Err(SUPPRESSED)));
        }
    }
}
