use chrono::{Duration, Utc};
use outlook_core::{
    ALL_QUERY_OPERATORS, Account, CompletionKind, apply_completion, extract_completion_context,
    fuzzy_match,
};
use outlook_store::{ContactRole, ContactSuggestion, RecentSearch};

use crate::keybindings::NavListState;

pub const MAX_AUTOCOMPLETE_CONTACTS: usize = 8;
pub const MAX_AUTOCOMPLETE_ACCOUNTS: usize = 8;
pub const MAX_AUTOCOMPLETE_FOLDERS: usize = 8;
pub const MAX_AUTOCOMPLETE_RECENTS: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestionKind {
    Sender,
    Recipient,
    Account,
    Folder,
    Operator,
    DatePreset,
    RecentSearch,
}

impl SuggestionKind {
    pub fn section_title(self) -> &'static str {
        match self {
            Self::Sender => "SENDERS",
            Self::Recipient => "RECIPIENTS",
            Self::Account => "ACCOUNTS",
            Self::Folder => "FOLDERS",
            Self::Operator => "QUERY OPERATORS",
            Self::DatePreset => "DATE PRESETS",
            Self::RecentSearch => "RECENT SEARCHES",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutocompleteSuggestion {
    pub kind: SuggestionKind,
    pub label: String,
    pub detail: String,
    pub badge: String,
    pub insert_text: String,
    pub append_space: bool,
    pub replace_full_query: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutocompleteEnterOutcome {
    RunSearch,
    AcceptAndKeepEditing(AutocompleteSuggestion),
    AcceptAndRunSearch(AutocompleteSuggestion),
}

/// Data sources provided to build deterministic autocomplete suggestions.
pub struct AutocompleteInput<'a> {
    pub query: &'a str,
    pub cursor_byte: usize,
    pub accounts: &'a [Account],
    pub senders: &'a [ContactSuggestion],
    pub recipients: &'a [ContactSuggestion],
    pub folders: &'a [String],
    pub recent_searches: &'a [RecentSearch],
}

#[derive(Debug, Clone, Default)]
pub struct AutocompleteState {
    pub open: bool,
    pub nav: NavListState,
    pub suggestions: Vec<AutocompleteSuggestion>,
    pub active_span: (usize, usize),
    pub has_recent_searches: bool,
    pub active_operator: Option<String>,
    pub active_value_prefix: String,
}

impl AutocompleteState {
    pub fn close(&mut self) {
        self.open = false;
        self.nav.reset();
    }

    pub fn refresh(&mut self, input: AutocompleteInput<'_>) {
        let ctx = extract_completion_context(input.query, input.cursor_byte);
        self.active_span = ctx.span;
        self.has_recent_searches = !input.recent_searches.is_empty();
        self.active_operator = None;
        self.active_value_prefix.clear();

        let mut suggestions = Vec::new();
        match ctx.kind {
            CompletionKind::Empty => {
                push_recent_suggestions(&mut suggestions, input.recent_searches, "");
                for spec in ALL_QUERY_OPERATORS {
                    suggestions.push(AutocompleteSuggestion {
                        kind: SuggestionKind::Operator,
                        label: spec.syntax.to_owned(),
                        detail: spec.description.to_owned(),
                        badge: "Operator".to_owned(),
                        insert_text: spec.insert_text.to_owned(),
                        append_space: spec.append_space,
                        replace_full_query: false,
                    });
                }
            }
            CompletionKind::OperatorOrText { prefix } => {
                let lower = prefix.to_ascii_lowercase();
                let mut matched_ops: Vec<(i64, AutocompleteSuggestion)> = ALL_QUERY_OPERATORS
                    .iter()
                    .filter_map(|spec| {
                        let m = fuzzy_match(&lower, spec.syntax)?;
                        Some((
                            m.score,
                            AutocompleteSuggestion {
                                kind: SuggestionKind::Operator,
                                label: spec.syntax.to_owned(),
                                detail: spec.description.to_owned(),
                                badge: "Operator".to_owned(),
                                insert_text: spec.insert_text.to_owned(),
                                append_space: spec.append_space,
                                replace_full_query: false,
                            },
                        ))
                    })
                    .collect();
                matched_ops.sort_by_key(|a| std::cmp::Reverse(a.0));
                suggestions.extend(matched_ops.into_iter().map(|(_, s)| s));

                for contact in input.senders.iter().take(4) {
                    suggestions.push(contact_to_suggestion(
                        contact,
                        "from:",
                        SuggestionKind::Sender,
                    ));
                }

                push_recent_suggestions(&mut suggestions, input.recent_searches, &prefix);
            }
            CompletionKind::OperatorValue {
                operator,
                value_prefix,
            } => {
                self.active_operator = Some(operator.clone());
                self.active_value_prefix = value_prefix.clone();
                match operator.as_str() {
                    "from" => {
                        for c in input.senders.iter().take(MAX_AUTOCOMPLETE_CONTACTS) {
                            suggestions.push(contact_to_suggestion(
                                c,
                                "from:",
                                SuggestionKind::Sender,
                            ));
                        }
                    }
                    "to" => {
                        for c in input.recipients.iter().take(MAX_AUTOCOMPLETE_CONTACTS) {
                            suggestions.push(contact_to_suggestion(
                                c,
                                "to:",
                                SuggestionKind::Recipient,
                            ));
                        }
                    }
                    "account" => {
                        let mut scored: Vec<(i64, &Account)> = input
                            .accounts
                            .iter()
                            .filter_map(|a| {
                                fuzzy_match(&value_prefix, &a.email).map(|m| (m.score, a))
                            })
                            .collect();
                        scored
                            .sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.email.cmp(&b.1.email)));
                        for (_, acct) in scored.into_iter().take(MAX_AUTOCOMPLETE_ACCOUNTS) {
                            suggestions.push(AutocompleteSuggestion {
                                kind: SuggestionKind::Account,
                                label: acct.email.clone(),
                                detail: format!(
                                    "{} · {}",
                                    acct.protocol.label(),
                                    acct.status.label()
                                ),
                                badge: "account:".to_owned(),
                                insert_text: format!("account:{}", acct.email),
                                append_space: true,
                                replace_full_query: false,
                            });
                        }
                    }
                    "folder" => {
                        for name in input.folders.iter().take(MAX_AUTOCOMPLETE_FOLDERS) {
                            let formatted = if name.contains(char::is_whitespace) {
                                format!("folder:\"{name}\"")
                            } else {
                                format!("folder:{name}")
                            };
                            suggestions.push(AutocompleteSuggestion {
                                kind: SuggestionKind::Folder,
                                label: name.clone(),
                                detail: "Filter by mailbox folder".to_owned(),
                                badge: "folder:".to_owned(),
                                insert_text: formatted,
                                append_space: true,
                                replace_full_query: false,
                            });
                        }
                    }
                    "has" => {
                        for (val, desc) in [
                            ("attachment", "Messages with attachments"),
                            ("otp", "OTP or high-priority security messages"),
                        ] {
                            if value_prefix.is_empty()
                                || val.starts_with(&value_prefix.to_ascii_lowercase())
                            {
                                suggestions.push(AutocompleteSuggestion {
                                    kind: SuggestionKind::Operator,
                                    label: format!("has:{val}"),
                                    detail: desc.to_owned(),
                                    badge: "has:".to_owned(),
                                    insert_text: format!("has:{val}"),
                                    append_space: true,
                                    replace_full_query: false,
                                });
                            }
                        }
                    }
                    "is" => {
                        if value_prefix.is_empty()
                            || "unread".starts_with(&value_prefix.to_ascii_lowercase())
                        {
                            suggestions.push(AutocompleteSuggestion {
                                kind: SuggestionKind::Operator,
                                label: "is:unread".to_owned(),
                                detail: "Unread messages only".to_owned(),
                                badge: "is:".to_owned(),
                                insert_text: "is:unread".to_owned(),
                                append_space: true,
                                replace_full_query: false,
                            });
                        }
                    }
                    "before" | "after" => {
                        let today = Utc::now().date_naive();
                        for (days_ago, hint) in
                            [(0, "Today"), (7, "7 days ago"), (30, "30 days ago")]
                        {
                            let d = (today - Duration::days(days_ago))
                                .format("%Y-%m-%d")
                                .to_string();
                            if value_prefix.is_empty() || d.starts_with(&value_prefix) {
                                suggestions.push(AutocompleteSuggestion {
                                    kind: SuggestionKind::DatePreset,
                                    label: format!("{operator}:{d}"),
                                    detail: hint.to_owned(),
                                    badge: format!("{operator}:"),
                                    insert_text: format!("{operator}:{d}"),
                                    append_space: true,
                                    replace_full_query: false,
                                });
                            }
                        }
                    }
                    "subject" => {
                        push_recent_suggestions(
                            &mut suggestions,
                            input.recent_searches,
                            &value_prefix,
                        );
                    }
                    _ => {}
                }
            }
        }

        self.suggestions = suggestions;
        self.nav.reset();
    }

    pub fn move_down(&mut self) {
        self.nav.move_down(self.suggestions.len());
    }

    pub fn move_up(&mut self) {
        self.nav.step_up(self.suggestions.len());
    }

    pub fn selected(&self) -> Option<&AutocompleteSuggestion> {
        let idx = self.nav.current(self.suggestions.len())?;
        self.suggestions.get(idx)
    }

    /// Returns the direct child index inside the rendered suggestion list (accounting for section
    /// headers) corresponding to the currently highlighted suggestion, for `ScrollHandle::scroll_to_item`.
    pub fn selected_scroll_child_index(&self) -> Option<usize> {
        let target_idx = self.nav.current(self.suggestions.len())?;
        let mut child_ix = 0usize;
        let mut last_kind: Option<SuggestionKind> = None;
        for (idx, item) in self.suggestions.iter().enumerate() {
            if last_kind != Some(item.kind) {
                last_kind = Some(item.kind);
                child_ix += 1;
            }
            if idx == target_idx {
                return Some(child_ix);
            }
            child_ix += 1;
        }
        None
    }

    /// Accepts the currently highlighted suggestion (Tab key or click).
    pub fn accept_current(
        &self,
        current_input: &str,
    ) -> Option<(String, usize, AutocompleteSuggestion)> {
        let suggestion = self.selected()?.clone();
        let (updated, cursor) = apply_suggestion(current_input, self.active_span, &suggestion);
        Some((updated, cursor, suggestion))
    }

    /// Accepts a specific suggestion index (mouse click).
    pub fn accept_at(
        &self,
        index: usize,
        current_input: &str,
    ) -> Option<(String, usize, AutocompleteSuggestion)> {
        let suggestion = self.suggestions.get(index)?.clone();
        let (updated, cursor) = apply_suggestion(current_input, self.active_span, &suggestion);
        Some((updated, cursor, suggestion))
    }

    /// Decides what `Enter` should do based on whether the user explicitly highlighted a dropdown item.
    pub fn decide_enter(&self) -> AutocompleteEnterOutcome {
        if self.open
            && self.nav.explicit_selection
            && let Some(sel) = self.selected().cloned()
        {
            if sel.replace_full_query {
                return AutocompleteEnterOutcome::AcceptAndRunSearch(sel);
            }
            return AutocompleteEnterOutcome::AcceptAndKeepEditing(sel);
        }
        AutocompleteEnterOutcome::RunSearch
    }
}

/// Determines which contact role & prefix to query from SQLite for the active cursor context.
pub fn needed_contact_lookup(query: &str, cursor_byte: usize) -> (Option<ContactRole>, String) {
    let ctx = extract_completion_context(query, cursor_byte);
    match ctx.kind {
        CompletionKind::OperatorValue {
            operator,
            value_prefix,
        } => match operator.as_str() {
            "from" => (Some(ContactRole::Sender), value_prefix),
            "to" => (Some(ContactRole::Recipient), value_prefix),
            _ => (None, String::new()),
        },
        CompletionKind::OperatorOrText { prefix } if prefix.len() >= 2 => {
            (Some(ContactRole::Sender), prefix)
        }
        _ => (None, String::new()),
    }
}

pub fn apply_suggestion(
    input: &str,
    span: (usize, usize),
    suggestion: &AutocompleteSuggestion,
) -> (String, usize) {
    if suggestion.replace_full_query {
        let text = suggestion.insert_text.clone();
        let len = text.len();
        return (text, len);
    }
    apply_completion(
        input,
        span,
        &suggestion.insert_text,
        suggestion.append_space,
    )
}

fn contact_to_suggestion(
    c: &ContactSuggestion,
    op_prefix: &str,
    kind: SuggestionKind,
) -> AutocompleteSuggestion {
    let detail = if c.display_name.is_empty() {
        format!(
            "{} {}",
            c.message_count,
            if c.message_count == 1 {
                "message"
            } else {
                "messages"
            }
        )
    } else {
        format!(
            "{} · {} {}",
            c.display_name,
            c.message_count,
            if c.message_count == 1 {
                "message"
            } else {
                "messages"
            }
        )
    };
    AutocompleteSuggestion {
        kind,
        label: c.email.clone(),
        detail,
        badge: op_prefix.to_owned(),
        insert_text: format!("{op_prefix}{}", c.email),
        append_space: true,
        replace_full_query: false,
    }
}

fn push_recent_suggestions(
    out: &mut Vec<AutocompleteSuggestion>,
    recents: &[RecentSearch],
    filter: &str,
) {
    let f = filter.trim().to_ascii_lowercase();
    for r in recents
        .iter()
        .filter(|r| f.is_empty() || r.query.to_ascii_lowercase().contains(&f))
        .take(MAX_AUTOCOMPLETE_RECENTS)
    {
        out.push(AutocompleteSuggestion {
            kind: SuggestionKind::RecentSearch,
            label: r.query.clone(),
            detail: format!("Used {}×", r.used_count),
            badge: "Recent".to_owned(),
            insert_text: r.query.clone(),
            append_space: false,
            replace_full_query: true,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_contact(email: &str, name: &str, role: ContactRole) -> ContactSuggestion {
        ContactSuggestion {
            email: email.into(),
            display_name: name.into(),
            role,
            message_count: 12,
            last_seen_at: 1000,
        }
    }

    #[test]
    fn autocomplete_suggests_operators_and_tab_accepts_token() {
        let mut ac = AutocompleteState {
            open: true,
            ..Default::default()
        };
        let senders = vec![mk_contact(
            "noreply@github.com",
            "GitHub",
            ContactRole::Sender,
        )];
        ac.refresh(AutocompleteInput {
            query: "has:otp from:git",
            cursor_byte: 16,
            accounts: &[],
            senders: &senders,
            recipients: &[],
            folders: &[],
            recent_searches: &[],
        });

        assert_eq!(ac.suggestions.len(), 1);
        assert_eq!(ac.suggestions[0].label, "noreply@github.com");

        // Pressing Enter without arrowing down runs the search directly.
        assert_eq!(ac.decide_enter(), AutocompleteEnterOutcome::RunSearch);

        // Pressing Tab accepts the highlighted suggestion.
        let (updated, cursor, _) = ac.accept_current("has:otp from:git").expect("accept");
        assert_eq!(updated, "has:otp from:noreply@github.com ");
        assert_eq!(cursor, updated.len());

        // Pressing Down marks explicit selection so Enter accepts too.
        ac.move_down();
        assert!(matches!(
            ac.decide_enter(),
            AutocompleteEnterOutcome::AcceptAndKeepEditing(_)
        ));
    }

    #[test]
    fn autocomplete_empty_query_shows_recents_then_all_operators() {
        let mut ac = AutocompleteState {
            open: true,
            ..Default::default()
        };
        let recents = vec![RecentSearch {
            query: "has:otp from:github".into(),
            used_count: 3,
            last_used: 999,
        }];
        ac.refresh(AutocompleteInput {
            query: "",
            cursor_byte: 0,
            accounts: &[],
            senders: &[],
            recipients: &[],
            folders: &[],
            recent_searches: &recents,
        });

        assert_eq!(ac.suggestions[0].kind, SuggestionKind::RecentSearch);
        assert_eq!(ac.suggestions.len(), 1 + ALL_QUERY_OPERATORS.len());
        assert_eq!(ac.selected_scroll_child_index(), Some(1));

        ac.move_down();
        assert!(matches!(
            ac.decide_enter(),
            AutocompleteEnterOutcome::AcceptAndRunSearch(_)
        ));
        ac.move_down();
        // Item 1 is under the second section header (QUERY OPERATORS):
        // child 0 = RECENT header, child 1 = item 0, child 2 = OPERATORS header, child 3 = item 1.
        assert_eq!(ac.selected_scroll_child_index(), Some(3));
    }
}
