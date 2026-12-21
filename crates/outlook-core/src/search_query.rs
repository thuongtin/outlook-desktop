use chrono::{NaiveDate, TimeZone, Utc};
use serde::{Deserialize, Serialize};

/// Canonical date filter (`YYYY-MM-DD`) used by `before:` and `after:` search operators.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct DateBound {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

impl DateBound {
    pub fn from_ymd(year: i32, month: u32, day: u32) -> Option<Self> {
        if !(1970..=9999).contains(&year) {
            return None;
        }
        NaiveDate::from_ymd_opt(year, month, day)?;
        Some(Self { year, month, day })
    }

    /// Parses `YYYY-MM-DD` or `YYYY/MM/DD` into a validated `DateBound`.
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let sep = if trimmed.contains('-') {
            '-'
        } else if trimmed.contains('/') {
            '/'
        } else {
            return None;
        };
        let mut parts = trimmed.split(sep);
        let y_str = parts.next()?;
        let m_str = parts.next()?;
        let d_str = parts.next()?;
        if parts.next().is_some() {
            return None;
        }
        if y_str.len() != 4
            || m_str.is_empty()
            || m_str.len() > 2
            || d_str.is_empty()
            || d_str.len() > 2
        {
            return None;
        }
        let year = y_str.parse::<i32>().ok()?;
        let month = m_str.parse::<u32>().ok()?;
        let day = d_str.parse::<u32>().ok()?;
        Self::from_ymd(year, month, day)
    }

    pub fn format(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// UTC epoch milliseconds for `00:00:00.000` on this calendar day.
    pub fn start_of_day_utc_ms(self) -> i64 {
        let Some(date) = NaiveDate::from_ymd_opt(self.year, self.month, self.day) else {
            return 0;
        };
        let Some(dt) = date.and_hms_opt(0, 0, 0) else {
            return 0;
        };
        Utc.from_utc_datetime(&dt).timestamp_millis()
    }
}

/// Supported search query operators.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QueryOperatorKind {
    From,
    To,
    Subject,
    HasAttachment,
    IsUnread,
    HasOtp,
    Account,
    Folder,
    Before,
    After,
}

/// Metadata for an operator suggestion in the autocomplete dropdown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueryOperatorSpec {
    pub kind: QueryOperatorKind,
    pub syntax: &'static str,
    pub insert_text: &'static str,
    pub description: &'static str,
    pub append_space: bool,
}

pub const ALL_QUERY_OPERATORS: &[QueryOperatorSpec] = &[
    QueryOperatorSpec {
        kind: QueryOperatorKind::From,
        syntax: "from:",
        insert_text: "from:",
        description: "Filter by sender email or name",
        append_space: false,
    },
    QueryOperatorSpec {
        kind: QueryOperatorKind::To,
        syntax: "to:",
        insert_text: "to:",
        description: "Filter by recipient email or name",
        append_space: false,
    },
    QueryOperatorSpec {
        kind: QueryOperatorKind::Subject,
        syntax: "subject:",
        insert_text: "subject:",
        description: "Filter by subject keywords",
        append_space: false,
    },
    QueryOperatorSpec {
        kind: QueryOperatorKind::HasAttachment,
        syntax: "has:attachment",
        insert_text: "has:attachment",
        description: "Messages with attachments",
        append_space: true,
    },
    QueryOperatorSpec {
        kind: QueryOperatorKind::IsUnread,
        syntax: "is:unread",
        insert_text: "is:unread",
        description: "Unread messages only",
        append_space: true,
    },
    QueryOperatorSpec {
        kind: QueryOperatorKind::HasOtp,
        syntax: "has:otp",
        insert_text: "has:otp",
        description: "OTP or high-priority security messages",
        append_space: true,
    },
    QueryOperatorSpec {
        kind: QueryOperatorKind::Account,
        syntax: "account:",
        insert_text: "account:",
        description: "Filter by synced Outlook mailbox",
        append_space: false,
    },
    QueryOperatorSpec {
        kind: QueryOperatorKind::Folder,
        syntax: "folder:",
        insert_text: "folder:",
        description: "Filter by folder (inbox, junk, sent...)",
        append_space: false,
    },
    QueryOperatorSpec {
        kind: QueryOperatorKind::Before,
        syntax: "before:",
        insert_text: "before:",
        description: "Received before YYYY-MM-DD",
        append_space: false,
    },
    QueryOperatorSpec {
        kind: QueryOperatorKind::After,
        syntax: "after:",
        insert_text: "after:",
        description: "Received on or after YYYY-MM-DD",
        append_space: false,
    },
];

/// Structured representation of a user search query with operators and free-text terms.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedSearchQuery {
    pub from: Vec<String>,
    pub to: Vec<String>,
    pub subject: Vec<String>,
    pub account: Vec<String>,
    pub folder: Vec<String>,
    pub has_attachment: bool,
    pub is_unread: bool,
    pub has_otp: bool,
    pub before: Option<DateBound>,
    pub after: Option<DateBound>,
    pub free_text: Vec<String>,
}

impl ParsedSearchQuery {
    pub fn is_empty(&self) -> bool {
        self.from.is_empty()
            && self.to.is_empty()
            && self.subject.is_empty()
            && self.account.is_empty()
            && self.folder.is_empty()
            && !self.has_attachment
            && !self.is_unread
            && !self.has_otp
            && self.before.is_none()
            && self.after.is_none()
            && self.free_text.is_empty()
    }

    pub fn has_operators(&self) -> bool {
        !self.from.is_empty()
            || !self.to.is_empty()
            || !self.subject.is_empty()
            || !self.account.is_empty()
            || !self.folder.is_empty()
            || self.has_attachment
            || self.is_unread
            || self.has_otp
            || self.before.is_some()
            || self.after.is_some()
    }

    /// Joins free-text terms for FTS5 or server search.
    pub fn free_text_joined(&self) -> String {
        self.free_text.join(" ")
    }

    /// Builds a text query suitable for remote Graph/IMAP server search.
    ///
    /// When free-text terms are present, returns only those terms so IMAP `UID SEARCH TEXT`
    /// does not demand a contiguous phrase combining unrelated header values; structured filters
    /// (`from:`, `to:`, `subject:`, `folder:`, etc.) are applied after merging via SQLite.
    /// When no free-text terms exist, falls back to a single header filter value (`subject:`,
    /// then `from:`, then `to:`), or returns `None` for pure boolean/date/account/folder queries.
    pub fn server_search_terms(&self) -> Option<String> {
        let free: Vec<&str> = self
            .free_text
            .iter()
            .map(String::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if !free.is_empty() {
            return Some(free.join(" "));
        }
        self.subject
            .iter()
            .chain(self.from.iter())
            .chain(self.to.iter())
            .map(String::as_str)
            .map(str::trim)
            .find(|s| !s.is_empty())
            .map(str::to_owned)
    }

    /// Canonical lossless rendering that round-trips through [`parse_search_query`].
    pub fn render(&self) -> String {
        let mut parts = Vec::new();
        for v in &self.from {
            if !v.is_empty() {
                parts.push(format!("from:{}", format_operator_value(v)));
            }
        }
        for v in &self.to {
            if !v.is_empty() {
                parts.push(format!("to:{}", format_operator_value(v)));
            }
        }
        for v in &self.subject {
            if !v.is_empty() {
                parts.push(format!("subject:{}", format_operator_value(v)));
            }
        }
        if self.has_attachment {
            parts.push("has:attachment".to_owned());
        }
        if self.is_unread {
            parts.push("is:unread".to_owned());
        }
        if self.has_otp {
            parts.push("has:otp".to_owned());
        }
        for v in &self.account {
            if !v.is_empty() {
                parts.push(format!("account:{}", format_operator_value(v)));
            }
        }
        for v in &self.folder {
            if !v.is_empty() {
                parts.push(format!("folder:{}", format_operator_value(v)));
            }
        }
        if let Some(d) = self.before {
            parts.push(format!("before:{}", d.format()));
        }
        if let Some(d) = self.after {
            parts.push(format!("after:{}", d.format()));
        }
        for term in &self.free_text {
            if !term.is_empty() {
                parts.push(format_free_text_token(term));
            }
        }
        parts.join(" ")
    }
}

fn needs_quoting(val: &str, quote_colon: bool) -> bool {
    val.is_empty()
        || val
            .chars()
            .any(|c| c.is_whitespace() || c == '"' || c == '\\' || (quote_colon && c == ':'))
}

fn escape_quoted(val: &str) -> String {
    let mut out = String::with_capacity(val.len() + 2);
    out.push('"');
    for c in val.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

fn format_operator_value(val: &str) -> String {
    if needs_quoting(val, false) {
        escape_quoted(val)
    } else {
        val.to_owned()
    }
}

fn format_free_text_token(val: &str) -> String {
    if needs_quoting(val, true) {
        escape_quoted(val)
    } else {
        val.to_owned()
    }
}

#[derive(Debug, Clone)]
enum RawToken {
    Quoted(String),
    Operator { key: String, value: String },
    Word(String),
}

fn tokenize_query(input: &str) -> Vec<RawToken> {
    let mut tokens = Vec::new();
    let mut chars = input.char_indices().peekable();

    while let Some(&(_, ch)) = chars.peek() {
        if ch.is_whitespace() {
            chars.next();
            continue;
        }
        if ch == '"' {
            let text = read_quoted_string(&mut chars);
            if !text.is_empty() {
                tokens.push(RawToken::Quoted(text));
            }
            continue;
        }

        // Read unquoted segment until whitespace, quote, or colon.
        let mut head = String::new();
        let mut saw_colon = false;
        while let Some(&(_, c)) = chars.peek() {
            if c.is_whitespace() {
                break;
            }
            if c == ':' && !head.is_empty() && is_known_operator_key(&head) {
                chars.next();
                saw_colon = true;
                break;
            }
            if c == '"' {
                // Quote inside an unquoted word: read quoted piece and append.
                let inner = read_quoted_string(&mut chars);
                head.push_str(&inner);
                continue;
            }
            head.push(c);
            chars.next();
        }

        if saw_colon {
            let value = match chars.peek().copied() {
                Some((_, '"')) => read_quoted_string(&mut chars),
                _ => {
                    let mut val = String::new();
                    while let Some(&(_, c)) = chars.peek() {
                        if c.is_whitespace() {
                            break;
                        }
                        if c == '"' {
                            val.push_str(&read_quoted_string(&mut chars));
                            continue;
                        }
                        val.push(c);
                        chars.next();
                    }
                    val
                }
            };
            tokens.push(RawToken::Operator {
                key: head.to_ascii_lowercase(),
                value,
            });
        } else if !head.is_empty() {
            tokens.push(RawToken::Word(head));
        }
    }

    tokens
}

fn read_quoted_string(chars: &mut std::iter::Peekable<std::str::CharIndices<'_>>) -> String {
    // Consume opening quote if present.
    if let Some(&(_, '"')) = chars.peek() {
        chars.next();
    }
    let mut out = String::new();
    while let Some((_, c)) = chars.next() {
        match c {
            '\\' => {
                if let Some((_, escaped)) = chars.next() {
                    out.push(escaped);
                } else {
                    out.push('\\');
                }
            }
            '"' => break,
            other => out.push(other),
        }
    }
    out
}

fn is_known_operator_key(raw: &str) -> bool {
    matches!(
        raw.to_ascii_lowercase().as_str(),
        "from" | "to" | "subject" | "has" | "is" | "account" | "folder" | "before" | "after"
    )
}

/// Parses any user query string into a structured [`ParsedSearchQuery`]. Never panics.
pub fn parse_search_query(input: &str) -> ParsedSearchQuery {
    let mut parsed = ParsedSearchQuery::default();
    for tok in tokenize_query(input) {
        match tok {
            RawToken::Quoted(s) => {
                if !s.is_empty() {
                    parsed.free_text.push(s);
                }
            }
            RawToken::Word(w) => {
                if !w.is_empty() {
                    parsed.free_text.push(w);
                }
            }
            RawToken::Operator { key, value } => {
                if value.is_empty() {
                    // Trailing unfinished operator like `from:` while user is typing.
                    continue;
                }
                match key.as_str() {
                    "from" => parsed.from.push(value),
                    "to" => parsed.to.push(value),
                    "subject" => parsed.subject.push(value),
                    "account" => parsed.account.push(value),
                    "folder" => parsed.folder.push(value),
                    "has" => match value.to_ascii_lowercase().as_str() {
                        "attachment" | "attachments" => parsed.has_attachment = true,
                        "otp" => parsed.has_otp = true,
                        _ => parsed.free_text.push(format!("{key}:{value}")),
                    },
                    "is" => match value.to_ascii_lowercase().as_str() {
                        "unread" => parsed.is_unread = true,
                        _ => parsed.free_text.push(format!("{key}:{value}")),
                    },
                    "before" => {
                        if let Some(d) = DateBound::parse(&value) {
                            parsed.before = Some(d);
                        } else {
                            parsed.free_text.push(format!("{key}:{value}"));
                        }
                    }
                    "after" => {
                        if let Some(d) = DateBound::parse(&value) {
                            parsed.after = Some(d);
                        } else {
                            parsed.free_text.push(format!("{key}:{value}"));
                        }
                    }
                    _ => parsed.free_text.push(format!("{key}:{value}")),
                }
            }
        }
    }
    parsed
}

/// Returns true if the raw input looks like it contains a search operator (even incomplete like `from:`).
pub fn has_query_operators(input: &str) -> bool {
    let lower = input.to_ascii_lowercase();
    [
        "from:", "to:", "subject:", "has:", "is:", "account:", "folder:", "before:", "after:",
    ]
    .iter()
    .any(|op| lower.contains(op))
}

/// What kind of autocomplete suggestion applies at the current cursor position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompletionKind {
    Empty,
    OperatorOrText {
        prefix: String,
    },
    OperatorValue {
        operator: String,
        value_prefix: String,
    },
}

/// Active token metadata around the user's caret for autocomplete replacement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionContext {
    pub span: (usize, usize),
    pub kind: CompletionKind,
}

fn clamp_char_boundary(s: &str, idx: usize) -> usize {
    let mut pos = idx.min(s.len());
    while pos > 0 && !s.is_char_boundary(pos) {
        pos -= 1;
    }
    pos
}

/// Extracts the active token around `cursor_byte` for search autocomplete.
pub fn extract_completion_context(input: &str, cursor_byte: usize) -> CompletionContext {
    let cursor = clamp_char_boundary(input, cursor_byte);
    if input.is_empty() {
        return CompletionContext {
            span: (0, 0),
            kind: CompletionKind::Empty,
        };
    }

    // Find start of current token scanning backward from cursor (respecting quotes).
    let prefix_slice = &input[..cursor];
    let mut token_start = 0usize;
    let mut in_quotes = false;
    let mut escaped = false;
    for (idx, ch) in prefix_slice.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' && in_quotes {
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
            continue;
        }
        if ch.is_whitespace() && !in_quotes {
            token_start = idx + ch.len_utf8();
        }
    }

    // Find end of current token scanning forward from cursor.
    let mut token_end = cursor;
    let mut fwd_in_quotes = in_quotes;
    let mut fwd_escaped = escaped;
    for (rel_idx, ch) in input[cursor..].char_indices() {
        if fwd_escaped {
            fwd_escaped = false;
            token_end = cursor + rel_idx + ch.len_utf8();
            continue;
        }
        if ch == '\\' && fwd_in_quotes {
            fwd_escaped = true;
            token_end = cursor + rel_idx + ch.len_utf8();
            continue;
        }
        if ch == '"' {
            fwd_in_quotes = !fwd_in_quotes;
            token_end = cursor + rel_idx + ch.len_utf8();
            continue;
        }
        if ch.is_whitespace() && !fwd_in_quotes {
            break;
        }
        token_end = cursor + rel_idx + ch.len_utf8();
    }

    let raw_token = &input[token_start..cursor];
    if raw_token.is_empty() {
        return CompletionContext {
            span: (cursor, cursor),
            kind: CompletionKind::Empty,
        };
    }

    if let Some(colon_pos) = raw_token.find(':') {
        let op = raw_token[..colon_pos].to_ascii_lowercase();
        if is_known_operator_key(&op) {
            let val = raw_token[colon_pos + 1..].trim_start_matches('"');
            return CompletionContext {
                span: (token_start, token_end),
                kind: CompletionKind::OperatorValue {
                    operator: op,
                    value_prefix: val.to_owned(),
                },
            };
        }
    }

    CompletionContext {
        span: (token_start, token_end),
        kind: CompletionKind::OperatorOrText {
            prefix: raw_token.to_owned(),
        },
    }
}

/// Replaces `span` in `input` with `replacement`, returning `(updated_text, new_cursor_byte)`.
pub fn apply_completion(
    input: &str,
    span: (usize, usize),
    replacement: &str,
    append_space: bool,
) -> (String, usize) {
    let start = clamp_char_boundary(input, span.0);
    let end = clamp_char_boundary(input, span.1).max(start);
    let mut out = String::with_capacity(input.len() + replacement.len() + 2);
    out.push_str(&input[..start]);
    out.push_str(replacement);
    let mut new_cursor = out.len();
    let suffix = &input[end..];
    if append_space {
        if !suffix.starts_with(char::is_whitespace) {
            out.push(' ');
            new_cursor = out.len();
        } else if let Some(first_ws) = suffix.chars().next() {
            new_cursor += first_ws.len_utf8();
        }
    }
    out.push_str(suffix);
    (out, new_cursor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn parses_all_ten_operators_and_free_text() {
        let q = parse_search_query(
            r#"from:noreply@github.com to:alex.chen@outlook.com subject:"sudo mode" has:attachment is:unread has:otp account:alex.chen@outlook.com folder:"Sent Items" before:2026-12-31 after:2026-12-01 verification code"#,
        );
        assert_eq!(q.from, vec!["noreply@github.com"]);
        assert_eq!(q.to, vec!["alex.chen@outlook.com"]);
        assert_eq!(q.subject, vec!["sudo mode"]);
        assert!(q.has_attachment);
        assert!(q.is_unread);
        assert!(q.has_otp);
        assert_eq!(q.account, vec!["alex.chen@outlook.com"]);
        assert_eq!(q.folder, vec!["Sent Items"]);
        assert_eq!(q.before, DateBound::from_ymd(2026, 12, 31));
        assert_eq!(q.after, DateBound::from_ymd(2026, 12, 1));
        assert_eq!(q.free_text, vec!["verification", "code"]);

        let rendered = q.render();
        assert_eq!(parse_search_query(&rendered), q);
    }

    #[test]
    fn handles_aliases_case_insensitivity_and_invalid_dates() {
        let q = parse_search_query(
            "FROM:GitHub HAS:ATTACHMENTS IS:UNREAD before:2026/02/30 after:2026/12/05",
        );
        assert_eq!(q.from, vec!["GitHub"]);
        assert!(q.has_attachment);
        assert!(q.is_unread);
        assert_eq!(q.before, None);
        assert_eq!(q.after, DateBound::from_ymd(2026, 12, 5));
        assert_eq!(q.free_text, vec!["before:2026/02/30"]);
        assert_eq!(parse_search_query(&q.render()), q);
    }

    #[test]
    fn server_search_terms_rejects_operator_only_queries() {
        assert_eq!(parse_search_query("has:otp").server_search_terms(), None);
        assert_eq!(
            parse_search_query("is:unread has:attachment after:2026-12-01 folder:Inbox")
                .server_search_terms(),
            None
        );
        assert_eq!(
            parse_search_query("has:otp from:github").server_search_terms(),
            Some("github".to_owned())
        );
        assert_eq!(
            parse_search_query("invoice to:alice@example.com").server_search_terms(),
            Some("invoice".to_owned())
        );
        assert_eq!(
            parse_search_query("subject:receipt from:stripe@example.com").server_search_terms(),
            Some("receipt".to_owned())
        );
    }

    #[test]
    fn extracts_completion_context_and_applies_completion() {
        let ctx = extract_completion_context("has:otp from:git", 16);
        assert_eq!(ctx.span, (8, 16));
        assert_eq!(
            ctx.kind,
            CompletionKind::OperatorValue {
                operator: "from".into(),
                value_prefix: "git".into()
            }
        );

        let (updated, cursor) = apply_completion(
            "has:otp from:git",
            ctx.span,
            "from:noreply@github.com",
            true,
        );
        assert_eq!(updated, "has:otp from:noreply@github.com ");
        assert_eq!(cursor, updated.len());

        let op_ctx = extract_completion_context("has:otp fr", 10);
        assert_eq!(
            op_ctx.kind,
            CompletionKind::OperatorOrText {
                prefix: "fr".into()
            }
        );
        let (updated_op, cur_op) = apply_completion("has:otp fr", op_ctx.span, "from:", false);
        assert_eq!(updated_op, "has:otp from:");
        assert_eq!(cur_op, updated_op.len());
    }

    fn arb_nonempty_token() -> impl Strategy<Value = String> {
        prop::collection::vec(
            prop_oneof![
                Just('a'),
                Just('Z'),
                Just('0'),
                Just('@'),
                Just('.'),
                Just(':'),
                Just(' '),
                Just('"'),
                Just('\\'),
                Just('đ'),
                Just('ế'),
            ],
            1..12,
        )
        .prop_map(|cs| cs.into_iter().collect())
    }

    fn arb_date() -> impl Strategy<Value = Option<DateBound>> {
        prop::option::of(
            (1970i32..=2050, 1u32..=12, 1u32..=28)
                .prop_map(|(y, m, d)| DateBound::from_ymd(y, m, d).expect("valid date")),
        )
    }

    fn arb_parsed_query() -> impl Strategy<Value = ParsedSearchQuery> {
        (
            prop::collection::vec(arb_nonempty_token(), 0..3),
            prop::collection::vec(arb_nonempty_token(), 0..3),
            prop::collection::vec(arb_nonempty_token(), 0..3),
            prop::collection::vec(arb_nonempty_token(), 0..2),
            prop::collection::vec(arb_nonempty_token(), 0..2),
            any::<bool>(),
            any::<bool>(),
            any::<bool>(),
            arb_date(),
            arb_date(),
            prop::collection::vec(arb_nonempty_token(), 0..4),
        )
            .prop_map(
                |(
                    from,
                    to,
                    subject,
                    account,
                    folder,
                    has_attachment,
                    is_unread,
                    has_otp,
                    before,
                    after,
                    free_text,
                )| ParsedSearchQuery {
                    from,
                    to,
                    subject,
                    account,
                    folder,
                    has_attachment,
                    is_unread,
                    has_otp,
                    before,
                    after,
                    free_text,
                },
            )
    }

    proptest! {
        #[test]
        fn arbitrary_input_parses_without_panic_and_round_trips(input in "\\PC*") {
            let parsed = parse_search_query(&input);
            let rendered = parsed.render();
            let reparsed = parse_search_query(&rendered);
            prop_assert_eq!(reparsed, parsed);

            // Completion context extraction must also never panic for any byte index.
            for idx in [0, input.len() / 2, input.len(), input.len().saturating_add(5)] {
                let ctx = extract_completion_context(&input, idx);
                let _ = apply_completion(&input, ctx.span, "from:test@example.com", true);
            }
        }

        #[test]
        fn structured_query_render_then_parse_round_trips(q in arb_parsed_query()) {
            let rendered = q.render();
            let reparsed = parse_search_query(&rendered);
            prop_assert_eq!(reparsed, q);
        }
    }
}
