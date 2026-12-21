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

/// Parses bulk Outlook account text supporting both with-token (`outlook.txt` and variants)
/// and without-token (`email`, `email|password`, `email:password`) lines.
pub fn parse_import_text(text: &str, options: ImportParseOptions) -> ImportParseResult {
    let mut accounts = Vec::new();
    let mut errors = Vec::new();
    let mut seen = HashSet::new();

    let stripped = text.strip_prefix('\u{feff}').unwrap_or(text);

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
    let parts: Vec<&str> = if line.contains('|') {
        line.split('|').collect()
    } else if let Some((left, right)) = line.split_once(':') {
        vec![left, right]
    } else {
        vec![line]
    };

    let email = parts[0].trim().to_ascii_lowercase();
    if email.len() > MAX_EMAIL_CHARS || !EMAIL_RE.is_match(&email) {
        return Err("invalid email");
    }

    match parts.len() {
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
                format: if parts.len() == 5 {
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
        }
    }
}
