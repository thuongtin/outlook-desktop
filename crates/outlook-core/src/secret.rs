use std::fmt;
use std::sync::LazyLock;

use regex::Regex;
use zeroize::{Zeroize, ZeroizeOnDrop};

/// Wrapper around sensitive credential material that zeroizes memory on drop
/// and never reveals its value through Debug or Display formatting.
#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct SecretString(String);

impl SecretString {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }
}

impl From<String> for SecretString {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl From<&str> for SecretString {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl fmt::Display for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

static BEARER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(Bearer\s+)[A-Za-z0-9._~+/=-]{8,}").expect("valid regex"));
static MS_TOKEN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"M\.C[A-Za-z0-9._~+/=!$-]{20,}").expect("valid regex"));
static KV_SECRET_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)((?:refresh_token|access_token|client_secret|password|authorization)["']?\s*[:=]\s*["']?)([^\s&"',;]+)"#,
    )
    .expect("valid regex")
});

/// Defensively scrubs Microsoft refresh tokens, Bearer headers, and secret
/// query/form values before a diagnostic string is stored or logged.
pub fn redact_secrets_in_text(input: &str) -> String {
    let step1 = BEARER_RE.replace_all(input, "${1}[REDACTED]");
    let step2 = MS_TOKEN_RE.replace_all(&step1, "[REDACTED_TOKEN]");
    let step3 = KV_SECRET_RE.replace_all(&step2, "${1}[REDACTED]");
    step3.into_owned()
}

/// Normalizes whitespace and strips control characters, capping length after redaction.
pub fn sanitize_error_message(input: &str, max_chars: usize) -> String {
    let redacted = redact_secrets_in_text(input);
    let collapsed = redacted
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>();
    let compact = collapsed.split_whitespace().collect::<Vec<_>>().join(" ");
    compact.chars().take(max_chars).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_string_redacts_debug_and_display() {
        let s = SecretString::new("M.C501_BAY_super_secret_token_value_12345678901234567890");
        assert_eq!(format!("{s}"), "[REDACTED]");
        assert_eq!(format!("{s:?}"), "[REDACTED]");
        assert!(!format!("{s:?}").contains("super_secret"));
        assert_eq!(
            s.expose(),
            "M.C501_BAY_super_secret_token_value_12345678901234567890"
        );
    }

    #[test]
    fn redact_secrets_scrubs_tokens_and_headers() {
        let raw = "HTTP 401 Authorization: Bearer eyJhbGciOiJSUzI1NiJ9.abc.def refresh_token=M.C501_BAY_123456789012345678901234567890";
        let clean = redact_secrets_in_text(raw);
        assert!(!clean.contains("eyJhbGci"));
        assert!(!clean.contains("M.C501_BAY"));
        assert!(clean.contains("[REDACTED]"));
    }

    #[test]
    fn sanitize_error_message_truncates_and_redacts() {
        let msg = "error\npassword=mySecret123\tM.C502_SN2_abcdefghijklmnopqrstuvwxyz0123456789";
        let out = sanitize_error_message(msg, 40);
        assert!(out.chars().count() <= 40);
        assert!(!out.contains("mySecret123"));
        assert!(!out.contains('\n'));
    }
}
