use crate::model::AccountStatus;
use crate::secret::sanitize_error_message;

/// Base backoff schedule in milliseconds: 30s, 60s, 2m, 5m, 15m, 30m.
const BACKOFF_STEPS_MS: &[i64] = &[30_000, 60_000, 120_000, 300_000, 900_000, 1_800_000];

const MIN_RATE_LIMIT_MS: i64 = 15_000;
const MAX_RATE_LIMIT_MS: i64 = 3_600_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountStateSnapshot {
    pub status: AccountStatus,
    pub previous_status: AccountStatus,
    pub has_refresh_token: bool,
    pub consecutive_errors: u32,
    pub next_retry_at: Option<i64>,
    pub last_error_code: Option<String>,
    pub last_error_message: Option<String>,
}

impl AccountStateSnapshot {
    pub fn imported_with_token() -> Self {
        Self {
            status: AccountStatus::Ok,
            previous_status: AccountStatus::Ok,
            has_refresh_token: true,
            consecutive_errors: 0,
            next_retry_at: None,
            last_error_code: None,
            last_error_message: None,
        }
    }

    pub fn imported_without_token() -> Self {
        Self {
            status: AccountStatus::NotLoggedIn,
            previous_status: AccountStatus::NotLoggedIn,
            has_refresh_token: false,
            consecutive_errors: 0,
            next_retry_at: None,
            last_error_code: None,
            last_error_message: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountEvent {
    StartInteractiveLogin,
    InteractiveLoginSucceeded,
    InteractiveLoginCancelled,
    InteractiveLoginFailed {
        target: AccountStatus,
        code: String,
        message: String,
    },
    CheckSucceeded,
    TokenRefreshed,
    RateLimited {
        retry_after_ms: Option<i64>,
        code: String,
        message: String,
    },
    TokenExpired {
        code: String,
        message: String,
    },
    AccountLocked {
        code: String,
        message: String,
    },
    TransientError {
        code: String,
        message: String,
    },
    ReplacedRefreshToken,
    SignOut,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountTransition {
    pub next: AccountStateSnapshot,
    pub clear_tokens: bool,
}

/// Computes deterministic exponential backoff in milliseconds for a given error count (1-indexed).
/// `jitter_permille` is in `-200..=200` (representing -20% to +20%).
pub fn compute_backoff_ms(consecutive_errors: u32, jitter_permille: i32) -> i64 {
    let idx = consecutive_errors.saturating_sub(1) as usize;
    let base = BACKOFF_STEPS_MS
        .get(idx)
        .copied()
        .unwrap_or(*BACKOFF_STEPS_MS.last().expect("non-empty backoff steps"));
    let clamped_jitter = jitter_permille.clamp(-200, 200) as i64;
    (base + (base * clamped_jitter) / 1000).max(5_000)
}

/// True if the background periodic scheduler is allowed to poll this account at `now_ms`.
pub fn is_auto_poll_eligible(snapshot: &AccountStateSnapshot, enabled: bool, now_ms: i64) -> bool {
    if !enabled || !snapshot.has_refresh_token {
        return false;
    }
    match snapshot.status {
        AccountStatus::Ok => true,
        AccountStatus::RateLimited | AccountStatus::Error => {
            snapshot.next_retry_at.is_none_or(|at| now_ms >= at)
        }
        AccountStatus::NotLoggedIn
        | AccountStatus::LoggingIn
        | AccountStatus::TokenExpired
        | AccountStatus::LockedNeedsVerification => false,
    }
}

/// Pure login and account health state machine transition function.
pub fn apply_transition(
    current: &AccountStateSnapshot,
    event: AccountEvent,
    now_ms: i64,
    jitter_permille: i32,
) -> AccountTransition {
    match event {
        AccountEvent::StartInteractiveLogin => {
            let prev = if current.status == AccountStatus::LoggingIn {
                current.previous_status
            } else {
                current.status
            };
            AccountTransition {
                next: AccountStateSnapshot {
                    status: AccountStatus::LoggingIn,
                    previous_status: prev,
                    has_refresh_token: current.has_refresh_token,
                    consecutive_errors: current.consecutive_errors,
                    next_retry_at: None,
                    last_error_code: None,
                    last_error_message: None,
                },
                clear_tokens: false,
            }
        }
        AccountEvent::InteractiveLoginSucceeded | AccountEvent::ReplacedRefreshToken => {
            AccountTransition {
                next: AccountStateSnapshot {
                    status: AccountStatus::Ok,
                    previous_status: AccountStatus::Ok,
                    has_refresh_token: true,
                    consecutive_errors: 0,
                    next_retry_at: None,
                    last_error_code: None,
                    last_error_message: None,
                },
                clear_tokens: false,
            }
        }
        AccountEvent::InteractiveLoginCancelled => {
            let restored = if current.status == AccountStatus::LoggingIn {
                if current.has_refresh_token {
                    match current.previous_status {
                        AccountStatus::LoggingIn => AccountStatus::Ok,
                        other => other,
                    }
                } else {
                    AccountStatus::NotLoggedIn
                }
            } else {
                current.status
            };
            AccountTransition {
                next: AccountStateSnapshot {
                    status: restored,
                    previous_status: restored,
                    has_refresh_token: current.has_refresh_token,
                    consecutive_errors: current.consecutive_errors,
                    next_retry_at: current.next_retry_at,
                    last_error_code: current.last_error_code.clone(),
                    last_error_message: current.last_error_message.clone(),
                },
                clear_tokens: false,
            }
        }
        AccountEvent::InteractiveLoginFailed {
            target,
            code,
            message,
        } => {
            let next_status = match target {
                AccountStatus::LockedNeedsVerification => AccountStatus::LockedNeedsVerification,
                AccountStatus::RateLimited => AccountStatus::RateLimited,
                AccountStatus::TokenExpired => AccountStatus::TokenExpired,
                _ if !current.has_refresh_token => AccountStatus::Error,
                _ => AccountStatus::Error,
            };
            let errors = current.consecutive_errors.saturating_add(1);
            let retry_at = if matches!(
                next_status,
                AccountStatus::Error | AccountStatus::RateLimited
            ) && current.has_refresh_token
            {
                Some(now_ms.saturating_add(compute_backoff_ms(errors, jitter_permille)))
            } else {
                None
            };
            AccountTransition {
                next: AccountStateSnapshot {
                    status: next_status,
                    previous_status: next_status,
                    has_refresh_token: current.has_refresh_token,
                    consecutive_errors: errors,
                    next_retry_at: retry_at,
                    last_error_code: Some(sanitize_error_message(&code, 64)),
                    last_error_message: Some(sanitize_error_message(&message, 240)),
                },
                clear_tokens: false,
            }
        }
        AccountEvent::CheckSucceeded | AccountEvent::TokenRefreshed => AccountTransition {
            next: AccountStateSnapshot {
                status: AccountStatus::Ok,
                previous_status: AccountStatus::Ok,
                has_refresh_token: true,
                consecutive_errors: 0,
                next_retry_at: None,
                last_error_code: None,
                last_error_message: None,
            },
            clear_tokens: false,
        },
        AccountEvent::RateLimited {
            retry_after_ms,
            code,
            message,
        } => {
            let errors = current.consecutive_errors.saturating_add(1);
            let wait_ms = retry_after_ms
                .unwrap_or_else(|| compute_backoff_ms(errors, jitter_permille))
                .clamp(MIN_RATE_LIMIT_MS, MAX_RATE_LIMIT_MS);
            AccountTransition {
                next: AccountStateSnapshot {
                    status: AccountStatus::RateLimited,
                    previous_status: AccountStatus::RateLimited,
                    has_refresh_token: current.has_refresh_token,
                    consecutive_errors: errors,
                    next_retry_at: Some(now_ms.saturating_add(wait_ms)),
                    last_error_code: Some(sanitize_error_message(&code, 64)),
                    last_error_message: Some(sanitize_error_message(&message, 240)),
                },
                clear_tokens: false,
            }
        }
        AccountEvent::TokenExpired { code, message } => AccountTransition {
            next: AccountStateSnapshot {
                status: AccountStatus::TokenExpired,
                previous_status: AccountStatus::TokenExpired,
                has_refresh_token: current.has_refresh_token,
                consecutive_errors: current.consecutive_errors.saturating_add(1),
                next_retry_at: None,
                last_error_code: Some(sanitize_error_message(&code, 64)),
                last_error_message: Some(sanitize_error_message(&message, 240)),
            },
            clear_tokens: false,
        },
        AccountEvent::AccountLocked { code, message } => AccountTransition {
            next: AccountStateSnapshot {
                status: AccountStatus::LockedNeedsVerification,
                previous_status: AccountStatus::LockedNeedsVerification,
                has_refresh_token: current.has_refresh_token,
                consecutive_errors: current.consecutive_errors.saturating_add(1),
                next_retry_at: None,
                last_error_code: Some(sanitize_error_message(&code, 64)),
                last_error_message: Some(sanitize_error_message(&message, 240)),
            },
            clear_tokens: false,
        },
        AccountEvent::TransientError { code, message } => {
            let errors = current.consecutive_errors.saturating_add(1);
            let delay = compute_backoff_ms(errors, jitter_permille);
            AccountTransition {
                next: AccountStateSnapshot {
                    status: AccountStatus::Error,
                    previous_status: AccountStatus::Error,
                    has_refresh_token: current.has_refresh_token,
                    consecutive_errors: errors,
                    next_retry_at: Some(now_ms.saturating_add(delay)),
                    last_error_code: Some(sanitize_error_message(&code, 64)),
                    last_error_message: Some(sanitize_error_message(&message, 240)),
                },
                clear_tokens: false,
            }
        }
        AccountEvent::SignOut => AccountTransition {
            next: AccountStateSnapshot::imported_without_token(),
            clear_tokens: true,
        },
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn non_recoverable_states_are_never_auto_polled() {
        let now = 1_000_000;
        for status in [
            AccountStatus::NotLoggedIn,
            AccountStatus::LoggingIn,
            AccountStatus::TokenExpired,
            AccountStatus::LockedNeedsVerification,
        ] {
            let snap = AccountStateSnapshot {
                status,
                previous_status: status,
                has_refresh_token: true,
                consecutive_errors: 0,
                next_retry_at: None,
                last_error_code: None,
                last_error_message: None,
            };
            assert!(!is_auto_poll_eligible(&snap, true, now));
        }
    }

    #[test]
    fn rate_limit_and_error_respect_next_retry_at() {
        let s = AccountStateSnapshot::imported_with_token();
        let t = apply_transition(
            &s,
            AccountEvent::RateLimited {
                retry_after_ms: Some(45_000),
                code: "graph_429".into(),
                message: "Throttled".into(),
            },
            10_000,
            0,
        );
        assert_eq!(t.next.status, AccountStatus::RateLimited);
        assert_eq!(t.next.next_retry_at, Some(55_000));
        assert!(!is_auto_poll_eligible(&t.next, true, 54_999));
        assert!(is_auto_poll_eligible(&t.next, true, 55_000));
    }

    #[test]
    fn cancel_login_restores_previous_state() {
        let expired = apply_transition(
            &AccountStateSnapshot::imported_with_token(),
            AccountEvent::TokenExpired {
                code: "invalid_grant".into(),
                message: "expired".into(),
            },
            1_000,
            0,
        )
        .next;
        let logging_in =
            apply_transition(&expired, AccountEvent::StartInteractiveLogin, 2_000, 0).next;
        assert_eq!(logging_in.status, AccountStatus::LoggingIn);
        let cancelled = apply_transition(
            &logging_in,
            AccountEvent::InteractiveLoginCancelled,
            3_000,
            0,
        )
        .next;
        assert_eq!(cancelled.status, AccountStatus::TokenExpired);
    }

    #[test]
    fn sign_out_clears_tokens_and_resets_to_not_logged_in() {
        let s = AccountStateSnapshot::imported_with_token();
        let t = apply_transition(&s, AccountEvent::SignOut, 5_000, 0);
        assert!(t.clear_tokens);
        assert_eq!(t.next.status, AccountStatus::NotLoggedIn);
        assert!(!t.next.has_refresh_token);
        assert!(!is_auto_poll_eligible(&t.next, true, 10_000));
    }

    fn arb_event() -> impl Strategy<Value = AccountEvent> {
        prop_oneof![
            Just(AccountEvent::StartInteractiveLogin),
            Just(AccountEvent::InteractiveLoginSucceeded),
            Just(AccountEvent::InteractiveLoginCancelled),
            Just(AccountEvent::CheckSucceeded),
            Just(AccountEvent::TokenRefreshed),
            Just(AccountEvent::ReplacedRefreshToken),
            Just(AccountEvent::SignOut),
            (prop::option::of(0i64..120_000i64)).prop_map(|retry_after_ms| {
                AccountEvent::RateLimited {
                    retry_after_ms,
                    code: "429".into(),
                    message: "Bearer secret_token_1234567890".into(),
                }
            }),
            Just(AccountEvent::TokenExpired {
                code: "invalid_grant".into(),
                message: "M.C501_BAY_123456789012345678901234567890".into(),
            }),
            Just(AccountEvent::AccountLocked {
                code: "AADSTS50053".into(),
                message: "locked".into(),
            }),
            Just(AccountEvent::TransientError {
                code: "timeout".into(),
                message: "timed out".into(),
            }),
        ]
    }

    proptest! {
        #[test]
        fn state_machine_invariants_hold_under_all_event_permutations(
            start_with_token in any::<bool>(),
            events in prop::collection::vec((arb_event(), 1i64..60_000i64, -200i32..=200i32), 1..40)
        ) {
            let mut snap = if start_with_token {
                AccountStateSnapshot::imported_with_token()
            } else {
                AccountStateSnapshot::imported_without_token()
            };
            let mut now = 1_000_000i64;
            for (ev, delta, jitter) in events {
                now = now.saturating_add(delta);
                let is_signout = matches!(ev, AccountEvent::SignOut);
                let is_rate_limit = matches!(ev, AccountEvent::RateLimited { .. });
                let transition = apply_transition(&snap, ev, now, jitter);
                snap = transition.next;

                // Secrets must never survive in stored error messages.
                if let Some(msg) = &snap.last_error_message {
                    prop_assert!(!msg.contains("secret_token_1234567890"));
                    prop_assert!(!msg.contains("M.C501_BAY_1234567890"));
                }
                if is_signout {
                    prop_assert!(transition.clear_tokens);
                    prop_assert_eq!(snap.status, AccountStatus::NotLoggedIn);
                    prop_assert!(!snap.has_refresh_token);
                }
                if is_rate_limit {
                    prop_assert_eq!(snap.status, AccountStatus::RateLimited);
                    prop_assert!(snap.next_retry_at.is_some_and(|at| at >= now + MIN_RATE_LIMIT_MS));
                }
                if matches!(
                    snap.status,
                    AccountStatus::NotLoggedIn
                        | AccountStatus::LoggingIn
                        | AccountStatus::TokenExpired
                        | AccountStatus::LockedNeedsVerification
                ) {
                    prop_assert!(!is_auto_poll_eligible(&snap, true, now + 10_000_000));
                }
                if snap.status == AccountStatus::Ok {
                    prop_assert_eq!(snap.consecutive_errors, 0);
                    prop_assert!(snap.next_retry_at.is_none());
                    prop_assert!(snap.has_refresh_token);
                }
            }
        }
    }
}
