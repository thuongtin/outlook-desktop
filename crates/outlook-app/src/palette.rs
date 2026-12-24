use std::collections::HashMap;

use outlook_core::{Account, AccountStatus, Folder, fuzzy_match, has_query_operators};
use outlook_store::{ContactSuggestion, PaletteRecent, RecentSearch};

use crate::autocomplete::{AutocompleteInput, AutocompleteState};
use crate::keybindings::{NavListState, primary_mod_label};
use crate::state::NavTab;

pub const MAX_PALETTE_ACCOUNTS: usize = 30;
pub const MAX_PALETTE_RECENTS: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PaletteMode {
    #[default]
    All,
    SearchMail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteSection {
    Recent,
    Accounts,
    Folders,
    Screens,
    Actions,
    SearchMail,
}

impl PaletteSection {
    pub fn label(self, total_account_matches: usize, total_accounts: usize) -> String {
        match self {
            Self::Recent => "RECENT".to_owned(),
            Self::Accounts => {
                if total_account_matches > MAX_PALETTE_ACCOUNTS {
                    format!(
                        "ACCOUNTS (SHOWING {MAX_PALETTE_ACCOUNTS} OF {total_account_matches} / {total_accounts})"
                    )
                } else {
                    format!("ACCOUNTS ({total_account_matches} OF {total_accounts})")
                }
            }
            Self::Folders => "FOLDERS".to_owned(),
            Self::Screens => "SCREENS".to_owned(),
            Self::Actions => "ACTIONS".to_owned(),
            Self::SearchMail => "SEARCH MAIL".to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteCommand {
    JumpScreen(NavTab),
    JumpUnifiedInbox,
    JumpAccount(i64),
    JumpFolder { account_id: i64, folder_id: i64 },
    ActionCheckAll,
    ActionCheckCurrentAccount(i64),
    ActionImportList,
    ActionAddSignIn,
    EnterMailSearchMode,
    RunMailSearch(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteItem {
    pub key: String,
    pub section: PaletteSection,
    pub title: String,
    pub subtitle: String,
    pub badge: Option<String>,
    pub shortcut: Option<String>,
    pub status_dot: Option<AccountStatus>,
    pub icon: &'static str,
    pub command: PaletteCommand,
    pub score: i64,
}

pub struct PaletteBuildInput<'a> {
    pub query: &'a str,
    pub cursor_byte: usize,
    pub accounts: &'a [Account],
    pub selected_account_id: Option<i64>,
    pub current_folders: &'a [Folder],
    pub palette_recents: &'a [PaletteRecent],
    pub senders: &'a [ContactSuggestion],
    pub recipients: &'a [ContactSuggestion],
    pub folder_names: &'a [String],
    pub recent_searches: &'a [RecentSearch],
}

#[derive(Debug, Clone, Default)]
pub struct CommandPaletteState {
    pub open: bool,
    pub mode: PaletteMode,
    pub nav: NavListState,
    pub items: Vec<PaletteItem>,
    pub total_account_matches: usize,
    pub mail_autocomplete: AutocompleteState,
}

impl CommandPaletteState {
    pub fn open_with_mode(&mut self, mode: PaletteMode) {
        self.open = true;
        self.mode = mode;
        self.nav.reset();
        self.mail_autocomplete.open = mode == PaletteMode::SearchMail;
        self.mail_autocomplete.nav.reset();
    }

    pub fn close(&mut self) {
        self.open = false;
        self.mode = PaletteMode::All;
        self.nav.reset();
        self.mail_autocomplete.close();
    }

    pub fn set_mode(&mut self, mode: PaletteMode) {
        self.mode = mode;
        self.nav.reset();
        self.mail_autocomplete.open = mode == PaletteMode::SearchMail;
        self.mail_autocomplete.nav.reset();
    }

    pub fn refresh(&mut self, input: PaletteBuildInput<'_>) {
        // Leading `/` switches transparently into mail-search suggestions inside the palette.
        let effective_mail_query = if self.mode == PaletteMode::SearchMail {
            Some((input.query, input.cursor_byte))
        } else if let Some(stripped) = input.query.strip_prefix('/') {
            let shifted_cursor = input.cursor_byte.saturating_sub(1);
            Some((stripped, shifted_cursor))
        } else {
            None
        };

        if let Some((mail_q, mail_cursor)) = effective_mail_query {
            self.mail_autocomplete.open = true;
            self.mail_autocomplete.refresh(AutocompleteInput {
                query: mail_q,
                cursor_byte: mail_cursor,
                accounts: input.accounts,
                senders: input.senders,
                recipients: input.recipients,
                folders: input.folder_names,
                recent_searches: input.recent_searches,
            });
            self.items.clear();
            self.total_account_matches = 0;
            self.nav.reset();
            return;
        }

        self.mail_autocomplete.close();

        let recent_rank: HashMap<&str, usize> = input
            .palette_recents
            .iter()
            .enumerate()
            .map(|(idx, r)| (r.item_key.as_str(), idx))
            .collect();

        let trimmed = input.query.trim();
        let mut base_items = build_static_items(
            input.accounts,
            input.selected_account_id,
            input.current_folders,
        );

        if trimmed.is_empty() {
            // Build RECENT section first (top items from persisted recents), then Screens, Actions, Folders, Accounts.
            let mut by_key: HashMap<String, PaletteItem> = HashMap::new();
            for item in &base_items {
                by_key.insert(item.key.clone(), item.clone());
            }
            for acct in input.accounts {
                let key = format!("account:{}", acct.id);
                if recent_rank.contains_key(key.as_str()) {
                    by_key.insert(key, account_to_palette_item(acct, 0));
                }
            }

            let mut out = Vec::new();
            let mut recent_keys = std::collections::HashSet::new();
            for rec in input.palette_recents.iter().take(MAX_PALETTE_RECENTS) {
                if let Some(mut item) = by_key.get(&rec.item_key).cloned() {
                    item.section = PaletteSection::Recent;
                    recent_keys.insert(item.key.clone());
                    out.push(item);
                }
            }

            for item in base_items.drain(..) {
                if !recent_keys.contains(&item.key) {
                    out.push(item);
                }
            }

            self.total_account_matches = input.accounts.len();
            for acct in input.accounts.iter().take(MAX_PALETTE_ACCOUNTS.min(12)) {
                let key = format!("account:{}", acct.id);
                if !recent_keys.contains(&key) {
                    out.push(account_to_palette_item(acct, 0));
                }
            }

            self.items = out;
            self.nav.clamp(self.items.len());
            return;
        }

        // Non-empty query: fuzzy rank screens, actions, folders, and 10k+ accounts.
        let mut matched_non_accounts: Vec<PaletteItem> = Vec::new();
        for mut item in base_items {
            let best_score = score_palette_item(trimmed, &item);
            if let Some(mut score) = best_score {
                if let Some(&rank) = recent_rank.get(item.key.as_str()) {
                    score += 120 - (rank as i64 * 8).min(80);
                }
                item.score = score;
                matched_non_accounts.push(item);
            }
        }
        matched_non_accounts
            .sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.title.cmp(&b.title)));

        // Fast fuzzy scan across 10k+ accounts with capped top-K result list.
        let mut matched_accounts: Vec<(i64, usize)> = Vec::new();
        for (idx, acct) in input.accounts.iter().enumerate() {
            if let Some(m) = fuzzy_match(trimmed, &acct.email) {
                let mut score = m.score;
                let key = format!("account:{}", acct.id);
                if let Some(&rank) = recent_rank.get(key.as_str()) {
                    score += 140 - (rank as i64 * 8).min(80);
                }
                if acct.unread_count > 0 {
                    score += 10;
                }
                matched_accounts.push((score, idx));
            }
        }
        self.total_account_matches = matched_accounts.len();
        if matched_accounts.len() > MAX_PALETTE_ACCOUNTS {
            matched_accounts.select_nth_unstable_by(MAX_PALETTE_ACCOUNTS, |a, b| b.0.cmp(&a.0));
            matched_accounts.truncate(MAX_PALETTE_ACCOUNTS);
        }
        matched_accounts.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| input.accounts[a.1].email.cmp(&input.accounts[b.1].email))
        });

        let search_mail_item = PaletteItem {
            key: format!("search_mail:{trimmed}"),
            section: PaletteSection::SearchMail,
            title: format!("Search mail for \"{trimmed}\""),
            subtitle: "Search all mail on this computer, with operators".to_owned(),
            badge: Some("Enter".to_owned()),
            shortcut: None,
            status_dot: None,
            icon: "icons/search.svg",
            command: PaletteCommand::RunMailSearch(trimmed.to_owned()),
            score: 0,
        };

        let mut out = Vec::new();
        // If the user typed query operators like `from:github` or `has:otp`, promote Mail Search to #1!
        if has_query_operators(trimmed) {
            out.push(search_mail_item);
            for item in matched_non_accounts {
                out.push(item);
            }
            for (score, idx) in matched_accounts {
                out.push(account_to_palette_item(&input.accounts[idx], score));
            }
        } else {
            // Put highest-ranked accounts & commands in clean grouped order.
            for (score, idx) in matched_accounts {
                out.push(account_to_palette_item(&input.accounts[idx], score));
            }
            for item in matched_non_accounts {
                out.push(item);
            }
            out.push(search_mail_item);
        }

        self.items = out;
        self.nav.reset();
    }

    pub fn is_mail_search_active(&self, raw_query: &str) -> bool {
        self.mode == PaletteMode::SearchMail || raw_query.starts_with('/')
    }

    pub fn step_down(&mut self, raw_query: &str) {
        if self.is_mail_search_active(raw_query) {
            self.mail_autocomplete.move_down();
        } else {
            self.nav.step_down(self.items.len());
        }
    }

    pub fn step_up(&mut self, raw_query: &str) {
        if self.is_mail_search_active(raw_query) {
            self.mail_autocomplete.move_up();
        } else {
            self.nav.step_up(self.items.len());
        }
    }

    pub fn selected_item(&self) -> Option<&PaletteItem> {
        let idx = self.nav.current(self.items.len())?;
        self.items.get(idx)
    }

    /// Returns the direct child index inside the rendered palette list (accounting for section
    /// header elements) corresponding to the currently highlighted item, for `ScrollHandle::scroll_to_item`.
    pub fn selected_scroll_child_index(&self) -> Option<usize> {
        let target_idx = self.nav.current(self.items.len())?;
        let mut child_ix = 0usize;
        let mut last_section: Option<PaletteSection> = None;
        for (idx, item) in self.items.iter().enumerate() {
            if last_section != Some(item.section) {
                last_section = Some(item.section);
                child_ix += 1;
            }
            if idx == target_idx {
                return Some(child_ix);
            }
            child_ix += 1;
        }
        None
    }
}

fn score_palette_item(query: &str, item: &PaletteItem) -> Option<i64> {
    let title_score = fuzzy_match(query, &item.title).map(|m| m.score + 60);
    let sub_score = fuzzy_match(query, &item.subtitle).map(|m| m.score);
    match (title_score, sub_score) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn build_static_items(
    accounts: &[Account],
    selected_account_id: Option<i64>,
    current_folders: &[Folder],
) -> Vec<PaletteItem> {
    let mut items = vec![
        PaletteItem {
            key: "screen:accounts".to_owned(),
            section: PaletteSection::Screens,
            title: "Go to Accounts".to_owned(),
            subtitle: "Manage Outlook accounts, login status and bulk actions".to_owned(),
            badge: Some("Screen".to_owned()),
            shortcut: None,
            status_dot: None,
            icon: "icons/users.svg",
            command: PaletteCommand::JumpScreen(NavTab::Accounts),
            score: 0,
        },
        PaletteItem {
            key: "screen:mailbox".to_owned(),
            section: PaletteSection::Screens,
            title: "Go to Mailbox".to_owned(),
            subtitle: "Read synced messages and copy OTP codes".to_owned(),
            badge: Some("Screen".to_owned()),
            shortcut: None,
            status_dot: None,
            icon: "icons/mail.svg",
            command: PaletteCommand::JumpScreen(NavTab::Mailbox),
            score: 0,
        },
        PaletteItem {
            key: "screen:unified_inbox".to_owned(),
            section: PaletteSection::Screens,
            title: "Unified Inbox (All Accounts)".to_owned(),
            subtitle: format!("View inbox messages across all {} accounts", accounts.len()),
            badge: Some("Mailbox".to_owned()),
            shortcut: None,
            status_dot: None,
            icon: "icons/inbox.svg",
            command: PaletteCommand::JumpUnifiedInbox,
            score: 0,
        },
        PaletteItem {
            key: "screen:search".to_owned(),
            section: PaletteSection::Screens,
            title: "Go to Search".to_owned(),
            subtitle: "Search all mail, on this computer or on the server".to_owned(),
            badge: Some("Screen".to_owned()),
            shortcut: Some(primary_mod_label("F")),
            status_dot: None,
            icon: "icons/search.svg",
            command: PaletteCommand::JumpScreen(NavTab::Search),
            score: 0,
        },
        PaletteItem {
            key: "screen:settings".to_owned(),
            section: PaletteSection::Screens,
            title: "Go to Settings".to_owned(),
            subtitle: "Sync interval, max threads, OAuth protocol, and redacted export".to_owned(),
            badge: Some("Screen".to_owned()),
            shortcut: None,
            status_dot: None,
            icon: "icons/settings.svg",
            command: PaletteCommand::JumpScreen(NavTab::Settings),
            score: 0,
        },
        PaletteItem {
            key: "action:search_mail_mode".to_owned(),
            section: PaletteSection::Actions,
            title: "Search Mail with Autocomplete...".to_owned(),
            subtitle: "Switch palette to mail-search mode (from:, has:otp, is:unread...)"
                .to_owned(),
            badge: Some("/".to_owned()),
            shortcut: None,
            status_dot: None,
            icon: "icons/search.svg",
            command: PaletteCommand::EnterMailSearchMode,
            score: 0,
        },
        PaletteItem {
            key: "action:check_all".to_owned(),
            section: PaletteSection::Actions,
            title: "Check All Now".to_owned(),
            subtitle: "Sync all eligible Outlook accounts immediately".to_owned(),
            badge: Some("Action".to_owned()),
            shortcut: None,
            status_dot: None,
            icon: "icons/refresh-cw.svg",
            command: PaletteCommand::ActionCheckAll,
            score: 0,
        },
        PaletteItem {
            key: "action:import_list".to_owned(),
            section: PaletteSection::Actions,
            title: "Import List...".to_owned(),
            subtitle: "Import accounts from outlook.txt or paste lines".to_owned(),
            badge: Some("Action".to_owned()),
            shortcut: None,
            status_dot: None,
            icon: "icons/upload.svg",
            command: PaletteCommand::ActionImportList,
            score: 0,
        },
        PaletteItem {
            key: "action:add_sign_in".to_owned(),
            section: PaletteSection::Actions,
            title: "Add / Sign In".to_owned(),
            subtitle: "Add a single Outlook account via browser PKCE or Device Code".to_owned(),
            badge: Some("Action".to_owned()),
            shortcut: None,
            status_dot: None,
            icon: "icons/user-plus.svg",
            command: PaletteCommand::ActionAddSignIn,
            score: 0,
        },
    ];

    if let Some(aid) = selected_account_id
        && let Some(acct) = accounts.iter().find(|a| a.id == aid)
    {
        items.push(PaletteItem {
            key: format!("action:check_account:{aid}"),
            section: PaletteSection::Actions,
            title: "Check Current Account".to_owned(),
            subtitle: format!("Sync {}", acct.email),
            badge: Some("Action".to_owned()),
            shortcut: Some(primary_mod_label("R")),
            status_dot: Some(acct.status),
            icon: "icons/refresh-cw.svg",
            command: PaletteCommand::ActionCheckCurrentAccount(aid),
            score: 0,
        });

        for folder in current_folders {
            let unread = if folder.unread_count > 0 {
                Some(format!("{} unread", folder.unread_count))
            } else {
                Some("Folder".to_owned())
            };
            items.push(PaletteItem {
                key: format!("folder:{aid}:{}", folder.id),
                section: PaletteSection::Folders,
                title: folder.display_name.clone(),
                subtitle: format!("Folder in {}", acct.email),
                badge: unread,
                shortcut: None,
                status_dot: None,
                icon: "icons/folder.svg",
                command: PaletteCommand::JumpFolder {
                    account_id: aid,
                    folder_id: folder.id,
                },
                score: 0,
            });
        }
    }

    items
}

fn account_to_palette_item(acct: &Account, score: i64) -> PaletteItem {
    let badge = if acct.unread_count > 0 {
        Some(format!("{} unread", acct.unread_count))
    } else {
        Some(acct.protocol.label().to_owned())
    };
    PaletteItem {
        key: format!("account:{}", acct.id),
        section: PaletteSection::Accounts,
        title: acct.email.clone(),
        subtitle: format!(
            "Account · {} · {}",
            acct.protocol.label(),
            acct.status.label()
        ),
        badge,
        shortcut: None,
        status_dot: Some(acct.status),
        icon: "icons/mail.svg",
        command: PaletteCommand::JumpAccount(acct.id),
        score,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use outlook_core::ProtocolKind;

    fn mk_account(id: i64, email: &str, unread: u32) -> Account {
        Account {
            id,
            email: email.into(),
            client_id: "9e5f94bc-e8a4-4e73-b8be-63364c29d753".into(),
            protocol: ProtocolKind::Graph,
            status: AccountStatus::Ok,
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
            unread_count: unread,
            total_count: unread,
            enabled: true,
            created_at: 0,
            updated_at: 0,
        }
    }

    fn mk_folder(id: i64, account_id: i64, name: &str) -> Folder {
        Folder {
            id,
            account_id,
            remote_id: name.to_ascii_lowercase(),
            display_name: name.into(),
            well_known_role: Some(name.to_ascii_lowercase()),
            unread_count: 2,
            total_count: 5,
            imap_uidvalidity: None,
            imap_last_uid: None,
            updated_at: 0,
        }
    }

    #[test]
    fn empty_query_shows_recents_at_top_and_includes_screens_actions_and_folders() {
        let accounts = vec![
            mk_account(1, "alex.chen@outlook.com", 3),
            mk_account(2, "maya.lin@hotmail.com", 0),
        ];
        let folders = vec![mk_folder(10, 1, "Inbox"), mk_folder(11, 1, "Junk Email")];
        let recents = vec![PaletteRecent {
            item_key: "account:2".into(),
            used_count: 4,
            last_used: 999,
        }];

        let mut pal = CommandPaletteState::default();
        pal.open_with_mode(PaletteMode::All);
        pal.refresh(PaletteBuildInput {
            query: "",
            cursor_byte: 0,
            accounts: &accounts,
            selected_account_id: Some(1),
            current_folders: &folders,
            palette_recents: &recents,
            senders: &[],
            recipients: &[],
            folder_names: &[],
            recent_searches: &[],
        });

        assert_eq!(pal.items[0].section, PaletteSection::Recent);
        assert_eq!(pal.items[0].command, PaletteCommand::JumpAccount(2));
        assert!(pal.items.iter().any(|i| i.command
            == PaletteCommand::JumpFolder {
                account_id: 1,
                folder_id: 11
            }));
        assert!(
            pal.items
                .iter()
                .any(|i| i.command == PaletteCommand::ActionCheckCurrentAccount(1))
        );
        assert!(
            pal.items
                .iter()
                .any(|i| i.command == PaletteCommand::ActionCheckAll)
        );
        assert!(
            pal.items
                .iter()
                .any(|i| i.command == PaletteCommand::ActionImportList)
        );
        assert!(
            pal.items
                .iter()
                .any(|i| i.command == PaletteCommand::ActionAddSignIn)
        );
    }

    #[test]
    fn searches_ten_thousand_accounts_with_cap_and_promotes_operator_mail_search() {
        let mut accounts: Vec<Account> = (1..=10_050)
            .map(|i| mk_account(i, &format!("user{i:05}@hotmail.com"), 0))
            .collect();
        accounts.push(mk_account(99_999, "alex.chen@outlook.com", 5));

        let mut pal = CommandPaletteState::default();
        pal.open_with_mode(PaletteMode::All);
        pal.refresh(PaletteBuildInput {
            query: "user",
            cursor_byte: 4,
            accounts: &accounts,
            selected_account_id: None,
            current_folders: &[],
            palette_recents: &[],
            senders: &[],
            recipients: &[],
            folder_names: &[],
            recent_searches: &[],
        });

        assert_eq!(pal.total_account_matches, 10_050);
        let acct_rows = pal
            .items
            .iter()
            .filter(|i| i.section == PaletteSection::Accounts)
            .count();
        assert_eq!(acct_rows, MAX_PALETTE_ACCOUNTS);

        // Operator query promotes Search Mail to index 0
        pal.refresh(PaletteBuildInput {
            query: "from:github has:otp",
            cursor_byte: 19,
            accounts: &accounts,
            selected_account_id: None,
            current_folders: &[],
            palette_recents: &[],
            senders: &[],
            recipients: &[],
            folder_names: &[],
            recent_searches: &[],
        });
        assert_eq!(
            pal.items[0].command,
            PaletteCommand::RunMailSearch("from:github has:otp".into())
        );
    }

    #[test]
    fn palette_keyboard_navigation_and_mail_search_mode() {
        let accounts = vec![mk_account(1, "alex.chen@outlook.com", 1)];
        let mut pal = CommandPaletteState::default();
        pal.open_with_mode(PaletteMode::All);
        pal.refresh(PaletteBuildInput {
            query: "",
            cursor_byte: 0,
            accounts: &accounts,
            selected_account_id: Some(1),
            current_folders: &[],
            palette_recents: &[],
            senders: &[],
            recipients: &[],
            folder_names: &[],
            recent_searches: &[],
        });
        let first_key = pal.selected_item().unwrap().key.clone();
        // Item 0 sits right after the first section header (child index 1).
        assert_eq!(pal.selected_scroll_child_index(), Some(1));
        pal.step_down("");
        assert_ne!(pal.selected_item().unwrap().key, first_key);
        assert!(pal.selected_scroll_child_index().unwrap() >= 2);
        pal.step_up("");
        assert_eq!(pal.selected_item().unwrap().key, first_key);
        assert_eq!(pal.selected_scroll_child_index(), Some(1));

        // Switch to Mail Search mode and verify autocomplete populates
        pal.set_mode(PaletteMode::SearchMail);
        pal.refresh(PaletteBuildInput {
            query: "has:",
            cursor_byte: 4,
            accounts: &accounts,
            selected_account_id: Some(1),
            current_folders: &[],
            palette_recents: &[],
            senders: &[],
            recipients: &[],
            folder_names: &[],
            recent_searches: &[],
        });
        assert!(pal.mail_autocomplete.open);
        assert_eq!(pal.mail_autocomplete.suggestions.len(), 2);
    }
}
