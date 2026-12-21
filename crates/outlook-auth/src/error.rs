use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use outlook_core::secret::sanitize_error_message;
use outlook_core::{AccountStatus, ProtocolKind};
use outlook_store::StoreError;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum AuthError {
    #[error("account {0} has no stored refresh token")]
    NoRefreshToken(i64),
    #[error("account {0} not found")]
    AccountNotFound(i64),
    #[error("oauth error ({code}): {message}")]
    OAuth {
        status: AccountStatus,
        code: String,
        message: String,
        retry_after_ms: Option<i64>,
    },
    #[error("login cancelled")]
    Cancelled,
    #[error("login timed out")]
    TimedOut,
    #[error("csrf state mismatch in loopback callback")]
    StateMismatch,
    #[error("network error: {0}")]
    Network(String),
    #[error("store error: {0}")]
    Store(#[from] StoreError),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

impl AuthError {
    pub fn account_status(&self) -> AccountStatus {
        match self {
            Self::NoRefreshToken(_) => AccountStatus::NotLoggedIn,
            Self::OAuth { status, .. } => *status,
            Self::Cancelled | Self::TimedOut | Self::StateMismatch => AccountStatus::Error,
            Self::Network(_) | Self::Store(_) | Self::Io(_) | Self::AccountNotFound(_) => {
                AccountStatus::Error
            }
        }
    }

    pub fn code(&self) -> String {
        match self {
            Self::NoRefreshToken(_) => "no_refresh_token".into(),
            Self::AccountNotFound(_) => "account_not_found".into(),
            Self::OAuth { code, .. } => code.clone(),
            Self::Cancelled => "login_cancelled".into(),
            Self::TimedOut => "login_timeout".into(),
            Self::StateMismatch => "state_mismatch".into(),
            Self::Network(_) => "network_error".into(),
            Self::Store(_) => "store_error".into(),
            Self::Io(_) => "io_error".into(),
        }
    }
}

/// Maps Microsoft Entra ID OAuth2 error + error_description + HTTP status to the
/// desktop login state machine (`TokenExpired`, `LockedNeedsVerification`, `RateLimited`, `Error`).
pub fn classify_oauth_error(
    http_status: u16,
    error_code: &str,
    description: &str,
    error_codes: &[i64],
) -> AccountStatus {
    let code_lc = error_code.trim().to_ascii_lowercase();
    let desc_lc = description.to_ascii_lowercase();

    if http_status == 429
        || code_lc == "temporarily_unavailable"
        || desc_lc.contains("too many requests")
        || desc_lc.contains("throttl")
    {
        return AccountStatus::RateLimited;
    }

    // Account lock, disablement, MFA/verification challenge, or conditional access block.
    const LOCKED_AADSTS: &[i64] = &[50053, 50057, 50076, 50079, 53003, 530032, 50055];
    if error_codes.iter().any(|c| LOCKED_AADSTS.contains(c))
        || LOCKED_AADSTS
            .iter()
            .any(|c| desc_lc.contains(&format!("aadsts{c}")))
        || desc_lc.contains("account is locked")
        || desc_lc.contains("account has been disabled")
        || desc_lc.contains("abuse")
    {
        return AccountStatus::LockedNeedsVerification;
    }

    // Expired/revoked refresh token or consent/interaction required.
    const EXPIRED_CODES: &[&str] = &[
        "invalid_grant",
        "interaction_required",
        "consent_required",
        "login_required",
        "access_denied",
    ];
    if EXPIRED_CODES.contains(&code_lc.as_str())
        || desc_lc.contains("aadsts70008")
        || desc_lc.contains("aadsts70000")
        || desc_lc.contains("aadsts50173")
    {
        return AccountStatus::TokenExpired;
    }

    AccountStatus::Error
}

/// Extracts a clean, non-secret one-line description from a Microsoft OAuth error JSON body.
pub fn clean_oauth_description(raw: Option<&str>, fallback: &str) -> String {
    let first_line = raw
        .and_then(|s| s.lines().next())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback);
    sanitize_error_message(first_line, 240)
}

/// Detects whether a refreshed access token targets Microsoft Graph or Exchange IMAP XOAUTH2
/// by inspecting the returned `scope` string first, then falling back to the JWT `aud` claim.
pub fn detect_protocol_from_token(scope: &str, access_token: &str) -> Option<ProtocolKind> {
    let scope_lc = scope.to_ascii_lowercase();
    if scope_lc.contains("imap.accessasuser.all") || scope_lc.contains("outlook.office.com") {
        return Some(ProtocolKind::Imap);
    }
    if scope_lc.contains("mail.read")
        || scope_lc.contains("mailboxfolder")
        || scope_lc.contains("graph.microsoft.com")
    {
        return Some(ProtocolKind::Graph);
    }

    // Fallback: inspect unverified JWT payload `aud` claim (header.payload.sig).
    let payload_b64 = access_token.split('.').nth(1)?;
    let bytes = URL_SAFE_NO_PAD.decode(payload_b64).ok()?;
    let json: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let aud = json.get("aud")?.as_str()?.to_ascii_lowercase();
    if aud.contains("outlook.office") || aud == "https://outlook.office365.com" {
        Some(ProtocolKind::Imap)
    } else if aud.contains("graph.microsoft.com") || aud == "00000003-0000-0000-c000-000000000000" {
        Some(ProtocolKind::Graph)
    } else {
        None
    }
}

/// Extracts all candidate mailbox email claims from an OAuth2 JWT payload
/// (`preferred_username`, `upn`, `unique_name`, `email`) in lowercase without duplicates.
pub fn extract_jwt_emails(token: &str) -> Vec<String> {
    let Some(payload_b64) = token.split('.').nth(1) else {
        return Vec::new();
    };
    let Ok(bytes) = URL_SAFE_NO_PAD.decode(payload_b64) else {
        return Vec::new();
    };
    let Ok(json) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for key in ["preferred_username", "upn", "unique_name", "email"] {
        if let Some(val) = json.get(key).and_then(|v| v.as_str()) {
            let trimmed = val.trim().to_ascii_lowercase();
            if trimmed.contains('@') && !out.contains(&trimmed) {
                out.push(trimmed);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_microsoft_aadsts_errors_accurately() {
        assert_eq!(
            classify_oauth_error(400, "invalid_grant", "AADSTS700082: expired", &[700082]),
            AccountStatus::TokenExpired
        );
        assert_eq!(
            classify_oauth_error(
                400,
                "invalid_grant",
                "AADSTS50053: account locked",
                &[50053]
            ),
            AccountStatus::LockedNeedsVerification
        );
        assert_eq!(
            classify_oauth_error(400, "interaction_required", "AADSTS50076: MFA", &[50076]),
            AccountStatus::LockedNeedsVerification
        );
        assert_eq!(
            classify_oauth_error(429, "temporarily_unavailable", "Too Many Requests", &[]),
            AccountStatus::RateLimited
        );
        assert_eq!(
            classify_oauth_error(503, "server_error", "Service unavailable", &[]),
            AccountStatus::Error
        );
    }

    #[test]
    fn detects_protocol_from_scope_and_jwt_aud() {
        assert_eq!(
            detect_protocol_from_token(
                "https://outlook.office.com/IMAP.AccessAsUser.All",
                "opaque"
            ),
            Some(ProtocolKind::Imap)
        );
        assert_eq!(
            detect_protocol_from_token("Mail.ReadWrite User.Read", "opaque"),
            Some(ProtocolKind::Graph)
        );

        let payload = URL_SAFE_NO_PAD.encode(
            r#"{"aud":"00000003-0000-0000-c000-000000000000","preferred_username":"Alice@Outlook.com"}"#
                .as_bytes(),
        );
        let fake_jwt = format!("eyJhbGciOiJSUzI1NiJ9.{payload}.sig");
        assert_eq!(
            detect_protocol_from_token("", &fake_jwt),
            Some(ProtocolKind::Graph)
        );
        assert_eq!(
            extract_jwt_emails(&fake_jwt),
            vec!["alice@outlook.com".to_owned()]
        );
    }
}
