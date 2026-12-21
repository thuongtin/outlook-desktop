use std::collections::HashSet;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;

use crate::model::THUNDERBIRD_CLIENT_ID;
use crate::secret::SecretString;

const MAX_LINE_CHARS: usize = 8_192;
const MAX_EMAIL_CHARS: usize = 320;
const MIN_REFRESH_TOKEN_CHARS: usize = 41;
const MAX_REFRESH_TOKEN_CHARS: usize = 4_091;

static EMAIL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[a-z0-9._%+-]+@[a-z0-9-]+(?:\.[a-z0-9-]+)+$").expect("valid email regex")
});
static UUID_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$")
        .expect("valid uuid regex")
});

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportLineFormat {
    WorkerFiveField,
    TokenFourField,
    TokenThreeFieldWithPassword,
    TokenThreeFieldWithClientId,
    TokenTwoField,
    EmailAndPassword,
    EmailOnly,
}

impl ImportLineFormat {
    pub fn label(self) -> &'static str {
        match self {
            Self::WorkerFiveField => "5-field (Worker outlook.txt)",
            Self::TokenFourField => "4-field (token + client_id)",
            Self::TokenThreeFieldWithPassword => "3-field (email|pass|token)",
            Self::TokenThreeFieldWithClientId => "3-field (email|token|client_id)",
            Self::TokenTwoField => "2-field (email|token)",
            Self::EmailAndPassword => "2-field (email|password)",
            Self::EmailOnly => "1-field (email only)",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ParsedImportAccount {
    pub line: usize,
    pub email: String,
    pub refresh_token: Option<SecretString>,
    pub password: Option<SecretString>,
    pub client_id: String,
    pub format: ImportLineFormat,
}

/// Zero-secret parse error: reports only line number and reason, never raw line contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportParseError {
    pub line: usize,
    pub reason: String,
}

#[derive(Debug, Clone)]
pub struct ImportParseResult {
    pub accounts: Vec<ParsedImportAccount>,
    pub errors: Vec<ImportParseError>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ImportParseOptions {
    pub allow_custom_client_id: bool,
    pub keep_passwords: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportMaskedSummary {
    pub total_lines: usize,
    pub non_empty_lines: usize,
    pub total_bytes: usize,
    pub contains_secrets: bool,
    pub masked_samples: Vec<String>,
}

fn looks_like_refresh_token(s: &str) -> bool {
    s.starts_with("M.C")
}

fn is_valid_refresh_token(s: &str) -> bool {
    let len = s.len();
    looks_like_refresh_token(s)
        && (MIN_REFRESH_TOKEN_CHARS..=MAX_REFRESH_TOKEN_CHARS).contains(&len)
        && !s.chars().any(|c| c.is_whitespace() || c == '|')
}

fn validate_client_id(raw: &str, allow_custom: bool) -> Result<String, &'static str> {
    let id = raw.trim().to_ascii_lowercase();
    if id == THUNDERBIRD_CLIENT_ID {
        return Ok(id);
    }
    if allow_custom && UUID_RE.is_match(&id) {
        return Ok(id);
    }
    Err("unsupported client_id (expected Thunderbird public client)")
}

fn maybe_password(raw: &str, keep: bool) -> Option<SecretString> {
    let trimmed = raw.trim();
    if keep && !trimmed.is_empty() {
        Some(SecretString::new(trimmed))
    } else {
        None
    }
}

fn split_import_fields(line: &str) -> ([&str; 6], usize) {
    let mut parts = [""; 6];
    let mut count = 0usize;
    if line.contains('|') {
        for part in line.split('|') {
            if count < parts.len() {
                parts[count] = part;
                count += 1;
            } else {
                // Record overflow without allocating a Vec per line.
                count = parts.len() + 1;
                break;
            }
        }
    } else if let Some((left, right)) = line.split_once(':') {
        parts[0] = left;
        parts[1] = right;
        count = 2;
    } else {
        parts[0] = line;
        count = 1;
    }
    (parts, count)
}

fn mask_token_field(token: &str) -> String {
    format!("[token hidden, {} chars]", token.len())
}

fn format_uuid_short(id: &str) -> String {
    let trimmed = id.trim();
    if trimmed.len() >= 12 {
        format!("{}...{}", &trimmed[..8], &trimmed[trimmed.len() - 4..])
    } else {
        trimmed.to_owned()
    }
}

/// Produces a redacted single-line preview for screen-safe display.
/// Shows valid emails clearly while hiding passwords, refresh tokens, and malformed lines.
pub fn mask_import_line(raw_line: &str) -> String {
    let line = raw_line.trim_end_matches('\r').trim();
    if line.is_empty() {
        return String::new();
    }
    if line.starts_with('#') {
        return "(comment line)".to_owned();
    }
    if line.len() > MAX_LINE_CHARS {
        return format!("(line redacted, {} chars)", line.len());
    }

    let (parts, count) = split_import_fields(line);
    let email = parts[0].trim().to_ascii_lowercase();
    if email.len() > MAX_EMAIL_CHARS || !EMAIL_RE.is_match(&email) {
        return "(invalid line redacted)".to_owned();
    }

    match count {
        1 => email,
        2 => {
            let second = parts[1].trim();
            if looks_like_refresh_token(second) {
                format!("{email} | {}", mask_token_field(second))
            } else {
                format!("{email} | ********")
            }
        }
        3 => {
            let second = parts[1].trim();
            let third = parts[2].trim();
            if looks_like_refresh_token(second) {
                let third_lower = third.to_ascii_lowercase();
                let cid = if UUID_RE.is_match(&third_lower) {
                    format_uuid_short(&third_lower)
                } else {
                    "[client_id]".to_owned()
                };
                format!("{email} | {} | {cid}", mask_token_field(second))
            } else if looks_like_refresh_token(third) {
                format!("{email} | ******** | {}", mask_token_field(third))
            } else {
                format!("{email} | ******** | [redacted]")
            }
        }
        4 | 5 => {
            let token = parts[2].trim();
            let token_display = if looks_like_refresh_token(token) {
                mask_token_field(token)
            } else {
                "[invalid token]".to_owned()
            };
            let cid_lower = parts[3].trim().to_ascii_lowercase();
            let cid_display = if UUID_RE.is_match(&cid_lower) {
                format_uuid_short(&cid_lower)
            } else {
                "[client_id]".to_owned()
            };
            if count == 5 {
                let alias = parts[4].trim();
                let alias_display =
                    if !alias.is_empty() && alias.len() <= 32 && !looks_like_refresh_token(alias) {
                        alias
                    } else {
                        "[alias]"
                    };
                format!("{email} | ******** | {token_display} | {cid_display} | {alias_display}")
            } else {
                format!("{email} | ******** | {token_display} | {cid_display}")
            }
        }
        _ => format!("{email} | [redacted fields]"),
    }
}

/// Summarizes raw import text without exposing any secrets, collecting up to `max_samples`
/// redacted lines for compact UI display.
pub fn summarize_import_input(raw: &str, max_samples: usize) -> ImportMaskedSummary {
    let stripped = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let mut summary = ImportMaskedSummary {
        total_bytes: raw.len(),
        masked_samples: Vec::with_capacity(max_samples.min(16)),
        ..Default::default()
    };

    for raw_line in stripped.lines() {
        summary.total_lines += 1;
        let line = raw_line.trim_end_matches('\r').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        summary.non_empty_lines += 1;
        if !summary.contains_secrets
            && (line.contains('|') || line.contains(':') || line.contains("M.C"))
        {
            summary.contains_secrets = true;
        }
        if summary.masked_samples.len() < max_samples {
            summary.masked_samples.push(mask_import_line(line));
        }
    }

    summary
}

/// Parses bulk Outlook account text supporting both with-token (`outlook.txt` and variants)
/// and without-token (`email`, `email|password`, `email:password`) lines.
pub fn parse_import_text(text: &str, options: ImportParseOptions) -> ImportParseResult {
    let stripped = text.strip_prefix('\u{feff}').unwrap_or(text);
    // Estimate line count to avoid repeated Vec/HashSet reallocations on 1k-5k line pastes.
    let estimated_lines = stripped.as_bytes().iter().filter(|&&b| b == b'\n').count() + 1;
    let initial_cap = estimated_lines.min(16_384);
    let mut accounts = Vec::with_capacity(initial_cap);
    let mut errors = Vec::new();
    let mut seen = HashSet::with_capacity(initial_cap);

    for (idx, raw_line) in stripped.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if line.len() > MAX_LINE_CHARS {
            errors.push(ImportParseError {
                line: line_no,
                reason: "line too long".into(),
            });
            continue;
        }

        let parsed = parse_single_line(line_no, line, options);
        match parsed {
            Ok(acct) => {
                if !seen.insert(acct.email.clone()) {
                    errors.push(ImportParseError {
                        line: line_no,
                        reason: "duplicate email in import batch".into(),
                    });
                    continue;
                }
                accounts.push(acct);
            }
            Err(reason) => {
                errors.push(ImportParseError {
                    line: line_no,
                    reason: reason.into(),
                });
            }
        }
    }

    ImportParseResult { accounts, errors }
}

fn parse_single_line(
    line_no: usize,
    line: &str,
    options: ImportParseOptions,
) -> Result<ParsedImportAccount, &'static str> {
    // Primary separator is '|'. If absent, allow ':' for simple `email:password` lines.
    let (parts, part_count) = split_import_fields(line);

    let email = parts[0].trim().to_ascii_lowercase();
    if email.len() > MAX_EMAIL_CHARS || !EMAIL_RE.is_match(&email) {
        return Err("invalid email");
    }

    match part_count {
        1 => Ok(ParsedImportAccount {
            line: line_no,
            email,
            refresh_token: None,
            password: None,
            client_id: THUNDERBIRD_CLIENT_ID.to_owned(),
            format: ImportLineFormat::EmailOnly,
        }),
        2 => {
            let second = parts[1].trim();
            if looks_like_refresh_token(second) {
                if !is_valid_refresh_token(second) {
                    return Err("invalid refresh token format");
                }
                Ok(ParsedImportAccount {
                    line: line_no,
                    email,
                    refresh_token: Some(SecretString::new(second)),
                    password: None,
                    client_id: THUNDERBIRD_CLIENT_ID.to_owned(),
                    format: ImportLineFormat::TokenTwoField,
                })
            } else {
                Ok(ParsedImportAccount {
                    line: line_no,
                    email,
                    refresh_token: None,
                    password: maybe_password(second, options.keep_passwords),
                    client_id: THUNDERBIRD_CLIENT_ID.to_owned(),
                    format: ImportLineFormat::EmailAndPassword,
                })
            }
        }
        3 => {
            let second = parts[1].trim();
            let third = parts[2].trim();
            if looks_like_refresh_token(second) {
                if !is_valid_refresh_token(second) {
                    return Err("invalid refresh token format");
                }
                let client_id = validate_client_id(third, options.allow_custom_client_id)?;
                Ok(ParsedImportAccount {
                    line: line_no,
                    email,
                    refresh_token: Some(SecretString::new(second)),
                    password: None,
                    client_id,
                    format: ImportLineFormat::TokenThreeFieldWithClientId,
                })
            } else {
                if !is_valid_refresh_token(third) {
                    return Err("invalid refresh token format");
                }
                Ok(ParsedImportAccount {
                    line: line_no,
                    email,
                    refresh_token: Some(SecretString::new(third)),
                    password: maybe_password(second, options.keep_passwords),
                    client_id: THUNDERBIRD_CLIENT_ID.to_owned(),
                    format: ImportLineFormat::TokenThreeFieldWithPassword,
                })
            }
        }
        4 | 5 => {
            let password = parts[1];
            let token = parts[2].trim();
            let raw_client_id = parts[3];
            if !is_valid_refresh_token(token) {
                return Err("invalid refresh token format");
            }
            let client_id = validate_client_id(raw_client_id, options.allow_custom_client_id)?;
            Ok(ParsedImportAccount {
                line: line_no,
                email,
                refresh_token: Some(SecretString::new(token)),
                password: maybe_password(password, options.keep_passwords),
                client_id,
                format: if part_count == 5 {
                    ImportLineFormat::WorkerFiveField
                } else {
                    ImportLineFormat::TokenFourField
                },
            })
        }
        _ => Err("too many fields separated by | (expected 1 to 5)"),
    }
}

#[derive(Deserialize)]
struct RotatedTokenFile {
    refresh_token: Option<String>,
}

/// Replaces parsed refresh tokens with rotated tokens from `<tokens_dir>/<email>.json`,
/// matching the Worker CLI's `--tokens-dir` behavior.
pub fn apply_token_overrides(
    accounts: &mut [ParsedImportAccount],
    tokens_dir: &Path,
) -> Result<usize, String> {
    let mut overridden = 0usize;
    for acct in accounts.iter_mut() {
        let path = tokens_dir.join(format!("{}.json", acct.email));
        if !path.exists() {
            continue;
        }
        let raw = std::fs::read_to_string(&path)
            .map_err(|_| format!("line {}: unable to read token override file", acct.line))?;
        let parsed: RotatedTokenFile = serde_json::from_str(&raw)
            .map_err(|_| format!("line {}: invalid JSON in token override file", acct.line))?;
        let token = parsed
            .refresh_token
            .as_deref()
            .map(str::trim)
            .ok_or_else(|| format!("line {}: token override missing refresh_token", acct.line))?;
        if !is_valid_refresh_token(token) {
            return Err(format!(
                "line {}: token override has invalid refresh token format",
                acct.line
            ));
        }
        acct.refresh_token = Some(SecretString::new(token));
        overridden += 1;
    }
    Ok(overridden)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn sample_token(tag: &str) -> String {
        format!("M.C501_BAY_{tag}_0123456789abcdefghijklmnopqrstuvwxyz")
    }

    #[test]
    fn parses_all_supported_with_and_without_token_formats() {
        let tok1 = sample_token("one");
        let tok2 = sample_token("two");
        let tok3 = sample_token("three");
        let tok4 = sample_token("four");
        let tok5 = sample_token("five");

        let input = format!(
            "\u{feff}# comment line\n\
             \n\
             Alice@Outlook.com|secret1|{tok1}|{THUNDERBIRD_CLIENT_ID}|alias1\r\n\
             bob@hotmail.com|secret2|{tok2}|{THUNDERBIRD_CLIENT_ID}\n\
             carol@outlook.com|secret3|{tok3}\n\
             dave@outlook.com|{tok4}|{THUNDERBIRD_CLIENT_ID}\n\
             erin@hotmail.com|{tok5}\n\
             frank@outlook.com|secret6\n\
             grace@hotmail.com:secret7\n\
             heidi@outlook.com\n"
        );

        let res = parse_import_text(&input, ImportParseOptions::default());
        assert!(res.errors.is_empty(), "unexpected errors: {:?}", res.errors);
        assert_eq!(res.accounts.len(), 8);
        assert_eq!(res.accounts[0].email, "alice@outlook.com");
        assert_eq!(res.accounts[0].format, ImportLineFormat::WorkerFiveField);
        assert!(res.accounts[0].password.is_none()); // discarded by default
        assert_eq!(res.accounts[1].format, ImportLineFormat::TokenFourField);
        assert_eq!(
            res.accounts[2].format,
            ImportLineFormat::TokenThreeFieldWithPassword
        );
        assert_eq!(
            res.accounts[3].format,
            ImportLineFormat::TokenThreeFieldWithClientId
        );
        assert_eq!(res.accounts[4].format, ImportLineFormat::TokenTwoField);
        assert_eq!(res.accounts[5].format, ImportLineFormat::EmailAndPassword);
        assert!(res.accounts[5].refresh_token.is_none());
        assert_eq!(res.accounts[6].format, ImportLineFormat::EmailAndPassword);
        assert_eq!(res.accounts[7].format, ImportLineFormat::EmailOnly);
    }

    #[test]
    fn opt_in_keeps_passwords_encrypted_candidate() {
        let res = parse_import_text(
            "frank@outlook.com|PassWord123!",
            ImportParseOptions {
                keep_passwords: true,
                allow_custom_client_id: false,
            },
        );
        assert!(res.errors.is_empty());
        assert_eq!(
            res.accounts[0].password.as_ref().map(SecretString::expose),
            Some("PassWord123!")
        );
    }

    #[test]
    fn errors_never_echo_raw_secrets() {
        let bad_secret = "SuperSecretPass999";
        let input = format!(
            "not-an-email|{bad_secret}|M.Cshort|{THUNDERBIRD_CLIENT_ID}|a\n\
             ok@outlook.com|{bad_secret}|M.Cshort|{THUNDERBIRD_CLIENT_ID}|a\n\
             ok2@outlook.com|{bad_secret}|{}|00000000-0000-0000-0000-000000000000|a\n",
            sample_token("ok2")
        );
        let res = parse_import_text(&input, ImportParseOptions::default());
        assert_eq!(res.errors.len(), 3);
        for err in &res.errors {
            assert!(!err.reason.contains(bad_secret));
            assert!(!err.reason.contains("M.C"));
        }
    }

    #[test]
    fn applies_rotated_token_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let rotated = sample_token("rotated");
        std::fs::write(
            dir.path().join("alice@outlook.com.json"),
            format!(r#"{{"refresh_token":"{rotated}"}}"#),
        )
        .unwrap();

        let mut res = parse_import_text(
            &format!(
                "alice@outlook.com|pw|{}|{THUNDERBIRD_CLIENT_ID}|al",
                sample_token("old")
            ),
            ImportParseOptions::default(),
        );
        let n = apply_token_overrides(&mut res.accounts, dir.path()).unwrap();
        assert_eq!(n, 1);
        assert_eq!(
            res.accounts[0]
                .refresh_token
                .as_ref()
                .map(SecretString::expose),
            Some(rotated.as_str())
        );
    }

    #[test]
    fn mask_import_line_preserves_email_and_hides_secrets() {
        let secret_pass = "VerySecretPass#9988";
        let secret_tok = format!("M.C501_BAY_{}", "aBcDeFg0123456789".repeat(35));
        let line =
            format!("Alice@Outlook.com|{secret_pass}|{secret_tok}|{THUNDERBIRD_CLIENT_ID}|r1");
        let masked = mask_import_line(&line);
        assert!(masked.contains("alice@outlook.com"));
        assert!(!masked.contains(secret_pass));
        assert!(!masked.contains("aBcDeFg0123456789"));
        assert!(masked.contains("********"));
        assert!(masked.contains("token hidden"));

        let bad_line = format!("not-an-email|{secret_pass}|{secret_tok}");
        let bad_masked = mask_import_line(&bad_line);
        assert_eq!(bad_masked, "(invalid line redacted)");
        assert!(!bad_masked.contains(secret_pass));
        assert!(!bad_masked.contains("M.C501"));
    }

    #[test]
    fn summarize_import_input_counts_and_samples_without_leaking() {
        let tok = format!("M.C501_BAY_{}", "Z9x8y7W6v5".repeat(60));
        let raw = format!(
            "# header\n\n\
             user1@outlook.test|PassOne123!|{tok}|{THUNDERBIRD_CLIENT_ID}|a1\n\
             user2@outlook.test|PassTwo456!|{tok}|{THUNDERBIRD_CLIENT_ID}|a2\n\
             user3@outlook.test\n"
        );
        let summary = summarize_import_input(&raw, 2);
        assert_eq!(summary.total_lines, 5);
        assert_eq!(summary.non_empty_lines, 3);
        assert_eq!(summary.total_bytes, raw.len());
        assert!(summary.contains_secrets);
        assert_eq!(summary.masked_samples.len(), 2);
        for sample in &summary.masked_samples {
            assert!(!sample.contains("PassOne123!"));
            assert!(!sample.contains("PassTwo456!"));
            assert!(!sample.contains("Z9x8y7W6v5"));
        }
    }

    #[test]
    fn parses_5000_long_token_lines_within_budget() {
        let mut raw = String::with_capacity(5_004 * 720);
        for i in 0..5_000usize {
            let token_body_len = 400 + (i % 600);
            let mut token = String::with_capacity(16 + token_body_len);
            token.push_str("M.C501_BAY_FAKE_");
            for j in 0..token_body_len {
                let ch = b"abcdefghijklmnopqrstuvwxyz0123456789_-"[(i + j) % 38] as char;
                token.push(ch);
            }
            raw.push_str(&format!(
                "perf.user{i:04}@outlook.test|FakePass!{i:04}|{token}|{THUNDERBIRD_CLIENT_ID}|al{i}\n"
            ));
        }
        raw.push_str("bad-email|pw|M.Cshort|9e5f94bc-e8a4-4e73-b8be-63364c29d753|b1\n");
        raw.push_str("perf.user0000@outlook.test|pw|M.C501_BAY_FAKE_0123456789abcdefghijklmnopqrstuvwxyz|9e5f94bc-e8a4-4e73-b8be-63364c29d753|dup\n");

        let start = std::time::Instant::now();
        let res = parse_import_text(&raw, ImportParseOptions::default());
        let elapsed = start.elapsed();

        assert_eq!(res.accounts.len(), 5_000);
        assert_eq!(res.errors.len(), 2);
        // Generous ceiling covering debug builds on shared CI while catching regressions.
        assert!(
            elapsed < std::time::Duration::from_millis(1_500),
            "parse_import_text(5,000 long lines) took {elapsed:?}"
        );
    }

    proptest! {
        #[test]
        fn parser_never_panics_and_never_leaks_secret_tokens_in_errors(
            raw in ".*",
            keep_passwords in any::<bool>(),
            allow_custom_client_id in any::<bool>(),
        ) {
            let res = parse_import_text(&raw, ImportParseOptions {
                keep_passwords,
                allow_custom_client_id,
            });
            for err in &res.errors {
                prop_assert!(!err.reason.contains("M.C"));
            }
            let summary = summarize_import_input(&raw, 4);
            for sample in &summary.masked_samples {
                prop_assert!(!sample.contains("M.C"));
            }
        }

        #[test]
        fn structured_batch_preserves_exact_data_counts_and_redaction(
            valid_count in 1usize..40,
            bad_count in 0usize..10,
            token_extra_len in 380usize..950,
            keep_passwords in any::<bool>(),
        ) {
            let mut raw = String::new();
            let mut expected_tokens = Vec::with_capacity(valid_count);
            let mut expected_passwords = Vec::with_capacity(valid_count);

            for i in 0..valid_count {
                let email = format!("prop.user{i}@example.test");
                let password = format!("PropSecretPwd_{i}_XYZ");
                let token = format!(
                    "M.C501_PROP_{i:04}_{}",
                    "Q7r8S9t0".repeat(token_extra_len / 8 + 1)
                );
                raw.push_str(&format!(
                    "{email}|{password}|{token}|{THUNDERBIRD_CLIENT_ID}|a{i}\n"
                ));
                expected_tokens.push(token);
                expected_passwords.push(password);
            }
            for b in 0..bad_count {
                raw.push_str(&format!(
                    "invalid-email-{b}|BadSecretPwd_{b}|M.Cshort|{THUNDERBIRD_CLIENT_ID}|bad{b}\n"
                ));
            }

            let res = parse_import_text(
                &raw,
                ImportParseOptions {
                    allow_custom_client_id: false,
                    keep_passwords,
                },
            );
            prop_assert_eq!(res.accounts.len(), valid_count);
            prop_assert_eq!(res.errors.len(), bad_count);

            for (idx, acct) in res.accounts.iter().enumerate() {
                prop_assert_eq!(
                    acct.refresh_token.as_ref().map(SecretString::expose),
                    Some(expected_tokens[idx].as_str())
                );
                if keep_passwords {
                    prop_assert_eq!(
                        acct.password.as_ref().map(SecretString::expose),
                        Some(expected_passwords[idx].as_str())
                    );
                } else {
                    prop_assert!(acct.password.is_none());
                }
            }

            let summary = summarize_import_input(&raw, 5);
            prop_assert_eq!(summary.non_empty_lines, valid_count + bad_count);
            for sample in &summary.masked_samples {
                prop_assert!(!sample.contains("PropSecretPwd_"));
                prop_assert!(!sample.contains("BadSecretPwd_"));
                prop_assert!(!sample.contains("Q7r8S9t0"));
            }
        }
    }
}
