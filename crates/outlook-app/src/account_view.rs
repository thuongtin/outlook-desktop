//! What the account lists show, as plain functions: the status filter, the two
//! groups of the Accounts screen, sorting, and the sentence for an error.

use outlook_core::{Account, AccountStatus};

/// Which accounts a list shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatusFilter {
    #[default]
    All,
    /// Everything that is not `Ok`.
    Issues,
    Only(AccountStatus),
}

impl StatusFilter {
    pub fn matches(self, status: AccountStatus) -> bool {
        match self {
            Self::All => true,
            Self::Issues => status != AccountStatus::Ok,
            Self::Only(only) => status == only,
        }
    }

    pub fn count(self, accounts: &[Account]) -> usize {
        accounts.iter().filter(|a| self.matches(a.status)).count()
    }
}

/// Every status, in the order the filter menus list them.
pub const STATUSES: [AccountStatus; 7] = [
    AccountStatus::Ok,
    AccountStatus::NotLoggedIn,
    AccountStatus::LoggingIn,
    AccountStatus::TokenExpired,
    AccountStatus::LockedNeedsVerification,
    AccountStatus::RateLimited,
    AccountStatus::Error,
];

/// The choices of the Issues menu: those with accounts, plus the chosen one.
pub fn issue_choices(accounts: &[Account], chosen: StatusFilter) -> Vec<StatusFilter> {
    let mut choices: Vec<StatusFilter> = std::iter::once(StatusFilter::Issues)
        .chain(
            STATUSES
                .into_iter()
                .filter(|status| *status != AccountStatus::Ok)
                .map(StatusFilter::Only),
        )
        .filter(|choice| *choice == chosen || choice.count(accounts) > 0)
        .collect();
    // With no problem at all the menu still needs one line.
    if choices.is_empty() {
        choices.push(StatusFilter::Issues);
    }
    choices
}

/// The accounts that pass both the status filter and the typed text, which
/// matches any part of the address without regard to case.
pub fn filtered<'a>(accounts: &'a [Account], filter: StatusFilter, text: &str) -> Vec<&'a Account> {
    let needle = text.trim().to_ascii_lowercase();
    accounts
        .iter()
        .filter(|a| filter.matches(a.status))
        .filter(|a| needle.is_empty() || a.email.to_ascii_lowercase().contains(&needle))
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortKey {
    #[default]
    Email,
    Status,
    Protocol,
    Unread,
    Checked,
}

impl SortKey {
    pub const ALL: [Self; 5] = [
        Self::Email,
        Self::Status,
        Self::Protocol,
        Self::Unread,
        Self::Checked,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Email => "Email",
            Self::Status => "Status",
            Self::Protocol => "Protocol",
            Self::Unread => "Unread",
            Self::Checked => "Last checked",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Sort {
    pub key: SortKey,
    pub descending: bool,
}

pub fn sort(rows: &mut [&Account], sort: Sort) {
    rows.sort_by(|a, b| {
        let ord = match sort.key {
            SortKey::Email => a.email.cmp(&b.email),
            SortKey::Status => a.status.label().cmp(b.status.label()),
            SortKey::Protocol => a.protocol.label().cmp(b.protocol.label()),
            SortKey::Unread => a.unread_count.cmp(&b.unread_count),
            SortKey::Checked => a.last_checked_at.cmp(&b.last_checked_at),
        };
        if sort.descending { ord.reverse() } else { ord }
    });
}

/// Splits sorted rows into "Needs you" and "Healthy", keeping their order.
pub fn group<'a>(rows: &[&'a Account]) -> (Vec<&'a Account>, Vec<&'a Account>) {
    rows.iter()
        .copied()
        .partition(|a| a.status != AccountStatus::Ok)
}

/// What the row of an account that needs attention says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reason {
    pub text: String,
    /// The stored error code, shown beside the sentence.
    pub code: Option<String>,
}

/// A plain sentence for a known error code. An unknown code, or a known code
/// under a status it does not explain, shows the stored text as it is.
pub fn reason(account: &Account, now_ms: i64) -> Reason {
    let code = account.last_error_code.clone().filter(|c| !c.is_empty());
    let status = account.status;
    let known = code.as_deref().and_then(|c| sentence(c, status));
    let mut text = match known {
        Some(text) => text.to_owned(),
        None => account
            .last_error_message
            .clone()
            .filter(|m| !m.is_empty())
            .or_else(|| code.clone())
            .unwrap_or_else(|| match status {
                AccountStatus::NotLoggedIn => "No sign-in yet".to_owned(),
                other => other.label().to_owned(),
            }),
    };
    if status == AccountStatus::LoggingIn {
        text = "Signing in".to_owned();
    }
    if let Some(at) = account.next_retry_at.filter(|at| *at > now_ms) {
        text.push_str(&format!(", retries in {}", short_wait(at - now_ms)));
    }
    Reason { text, code }
}

fn sentence(code: &str, status: AccountStatus) -> Option<&'static str> {
    use AccountStatus as S;
    Some(match (code, status) {
        ("AADSTS50053", S::LockedNeedsVerification) => "Account locked: verify with Microsoft",
        ("invalid_grant", S::TokenExpired) => "Sign-in expired",
        ("interaction_required", _) => "Microsoft asks you to sign in again",
        ("no_refresh_token", _) => "No sign-in yet",
        ("network_error", _) => "Network error",
        ("mail_429", _) => "Microsoft is throttling requests",
        ("mail_401", _) => "Mail server rejected the sign-in",
        ("imap_error", _) => "IMAP connection failed",
        ("imap_access_rejected", _) => "Microsoft refused mailbox access over IMAP",
        ("mime_too_large", _) => "A message was too large to download",
        ("login_cancelled", _) => "Sign-in was cancelled",
        ("login_timeout", _) => "Sign-in timed out",
        _ => return None,
    })
}

fn short_wait(ms: i64) -> String {
    let seconds = (ms + 999) / 1000;
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3600 {
        format!("{}m", (seconds + 59) / 60)
    } else {
        format!("{}h", (seconds + 3599) / 3600)
    }
}

/// Whether the main row action is signing in (no usable sign-in) instead of a check.
pub fn needs_sign_in(account: &Account) -> bool {
    !account.has_refresh_token
        || matches!(
            account.status,
            AccountStatus::NotLoggedIn
                | AccountStatus::TokenExpired
                | AccountStatus::LockedNeedsVerification
        )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use outlook_core::ProtocolKind;

    pub(crate) fn account(id: i64, email: &str, status: AccountStatus) -> Account {
        Account {
            id,
            email: email.into(),
            client_id: String::new(),
            protocol: ProtocolKind::Auto,
            status,
            has_refresh_token: true,
            has_stored_password: false,
            granted_scope: String::new(),
            last_error_code: None,
            last_error_message: None,
            last_error_at: None,
            consecutive_errors: 0,
            next_retry_at: None,
            last_checked_at: None,
            last_success_at: None,
            last_refresh_at: None,
            unread_count: 0,
            total_count: 0,
            enabled: true,
            created_at: 0,
            updated_at: 0,
        }
    }

    fn sample() -> Vec<Account> {
        STATUSES
            .iter()
            .enumerate()
            .map(|(i, s)| account(i as i64, &format!("User{i}@example.com"), *s))
            .collect()
    }

    #[::core::prelude::v1::test]
    fn all_is_ok_plus_issues() {
        let accounts = sample();
        let ok = StatusFilter::Only(AccountStatus::Ok).count(&accounts);
        assert_eq!(ok, 1);
        assert_eq!(
            StatusFilter::All.count(&accounts),
            ok + StatusFilter::Issues.count(&accounts)
        );
    }

    #[::core::prelude::v1::test]
    fn filter_combines_status_and_text() {
        let accounts = sample();
        let hit = filtered(&accounts, StatusFilter::Issues, "  user3@ ");
        assert_eq!(hit.len(), 1);
        assert_eq!(hit[0].id, 3);
        assert!(filtered(&accounts, StatusFilter::Issues, "user0").is_empty());
    }

    #[::core::prelude::v1::test]
    fn grouping_keeps_sorted_order() {
        let accounts = sample();
        let mut rows: Vec<&Account> = accounts.iter().collect();
        sort(
            &mut rows,
            Sort {
                key: SortKey::Email,
                descending: true,
            },
        );
        let (needs, healthy) = group(&rows);
        assert_eq!(healthy.iter().map(|a| a.id).collect::<Vec<_>>(), [0]);
        assert_eq!(
            needs.iter().map(|a| a.id).collect::<Vec<_>>(),
            [6, 5, 4, 3, 2, 1]
        );
    }

    #[::core::prelude::v1::test]
    fn known_codes_become_sentences_and_keep_the_code() {
        let mut a = account(1, "a@example.com", AccountStatus::RateLimited);
        a.last_error_code = Some("mail_429".into());
        a.next_retry_at = Some(45_000);
        let r = reason(&a, 0);
        assert_eq!(r.text, "Microsoft is throttling requests, retries in 45s");
        assert_eq!(r.code.as_deref(), Some("mail_429"));
    }

    #[::core::prelude::v1::test]
    fn unknown_or_mismatched_codes_show_the_original_text() {
        let mut a = account(1, "a@example.com", AccountStatus::Error);
        a.last_error_code = Some("surprise_code".into());
        a.last_error_message = Some("The server said something new".into());
        assert_eq!(reason(&a, 0).text, "The server said something new");
        a.last_error_message = None;
        assert_eq!(reason(&a, 0).text, "surprise_code");
        // invalid_grant on a locked account does not mean the sign-in expired.
        a.status = AccountStatus::LockedNeedsVerification;
        a.last_error_code = Some("invalid_grant".into());
        a.last_error_message = Some("AADSTS50053: locked".into());
        assert_eq!(reason(&a, 0).text, "AADSTS50053: locked");
    }

    #[::core::prelude::v1::test]
    fn an_account_without_an_error_still_says_why_it_is_listed() {
        let a = account(1, "a@example.com", AccountStatus::NotLoggedIn);
        assert_eq!(reason(&a, 0).text, "No sign-in yet");
    }

    #[test]
    fn issue_menu_lists_only_what_has_accounts() {
        let none = issue_choices(&[], StatusFilter::All);
        assert_eq!(none, [StatusFilter::Issues]);
        let chosen = StatusFilter::Only(AccountStatus::RateLimited);
        assert_eq!(issue_choices(&[], chosen), [chosen]);
    }
}
