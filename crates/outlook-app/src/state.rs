use std::path::PathBuf;

use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::table::TableState;
use gpui_kit::component::*;
use gpui_kit::*;
use outlook_auth::DeviceCodeChallenge;
use outlook_core::{
    Account, AccountStatus, AppSettings, Folder, MessageDetail, MessageSummary, SearchQuery,
};

use crate::autocomplete::AutocompleteState;
use crate::bridge::{BackendHandle, UiNotification};
use crate::compose_state::ComposeState;
use crate::feedback::{CopyFeedback, error_toast};
use crate::import_state::ImportModalState;
use crate::keybindings::{
    CTX_APP, CheckCurrentAccount, CopyAllMessage, DismissOverlay, FocusSearchOrFilter, OpenReply,
    ToggleCommandPalette,
};
use crate::palette::{CommandPaletteState, PaletteMode};
use crate::views;
use crate::views::accounts_table::AccountsTableDelegate;
use crate::views::telegram_settings::TelegramForm;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NavTab {
    #[default]
    Accounts,
    Mailbox,
    Search,
    Rules,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BodyViewMode {
    #[default]
    Rich,
    Plain,
    Headers,
}

#[derive(Debug, Clone, Default)]
pub struct LaunchOptions {
    pub db_path: Option<PathBuf>,
    pub use_test_vault: bool,
    pub demo_seed: bool,
    /// Telegram state to show with demo data: configured, rejected or unknown.
    pub demo_telegram: Option<String>,
    /// Which made-up rules screen to open, for screenshots.
    pub demo_rules: Option<String>,
    /// `light` or `dark`; follows the system when unset.
    pub theme: Option<String>,
    /// Initial window size and settings scroll, for screenshots.
    pub window_size: Option<(f32, f32)>,
    pub scroll_y: Option<f32>,
    pub allow_test_notification: bool,
    pub open_import_modal: bool,
    pub open_palette: bool,
    pub palette_mail_search: bool,
    pub palette_query: Option<String>,
    pub search_query: Option<String>,
    pub open_autocomplete: bool,
    pub initial_tab: NavTab,
}

#[derive(Debug, Clone)]
pub enum ActiveLoginBanner {
    Browser {
        account_id: i64,
        email: String,
        authorize_url: String,
    },
    DeviceCode {
        account_id: i64,
        email: String,
        challenge: DeviceCodeChallenge,
    },
}

pub struct OutlookAppView {
    pub backend: BackendHandle,
    pub focus_handle: FocusHandle,
    pub active_tab: NavTab,
    pub accounts: Vec<Account>,
    pub accounts_table: Entity<TableState<AccountsTableDelegate>>,
    pub status_filter: Option<AccountStatus>,
    pub account_filter_input: Entity<InputState>,
    pub quick_add_email_input: Entity<InputState>,
    pub show_quick_add: bool,
    _subscriptions: Vec<Subscription>,

    // Quick command palette state (Cmd+K / Ctrl+K)
    pub palette_input: Entity<InputState>,
    pub palette: CommandPaletteState,
    pub palette_scroll: ScrollHandle,
    pub palette_mail_scroll: ScrollHandle,
    pub palette_debounce_gen: u64,
    pub palette_synced_query: String,
    pub palette_synced_cursor: usize,
    pub palette_synced_mode: PaletteMode,

    pub(crate) file_dialog: crate::file_dialog::FileDialogGate,

    // Import modal state
    pub import_modal: ImportModalState,
    pub import_input: Entity<TextareaState>,

    // Mailbox state
    pub selected_account_id: Option<i64>,
    pub mailbox_picker_open: bool,
    pub mailbox_account_search_input: Entity<InputState>,
    pub folders: Vec<Folder>,
    pub selected_folder_id: Option<i64>,
    pub mailbox_all_folders: bool,
    pub messages: Vec<MessageSummary>,
    pub selected_message_id: Option<i64>,
    pub selected_detail: Option<MessageDetail>,
    pub mailbox_otp_only: bool,
    pub body_view_mode: BodyViewMode,

    // Search state
    pub search_input: Entity<InputState>,
    pub telegram: TelegramForm,
    pub settings_scroll: ScrollHandle,
    pub rules: crate::rules_state::RulesState,
    pub search_autocomplete: AutocompleteState,
    pub search_ac_scroll: ScrollHandle,
    pub search_debounce_gen: u64,
    pub search_ac_debounce_gen: u64,
    pub search_ac_synced_query: String,
    pub search_ac_synced_cursor: usize,
    pub search_last_ms: Option<u64>,
    pub search_account_id: Option<i64>,
    pub search_otp_only: bool,
    pub search_unread_only: bool,
    pub search_has_attachments: bool,
    pub search_results: Vec<MessageSummary>,
    pub server_search_hits: Vec<MessageSummary>,
    pub search_server_ids: std::collections::HashSet<i64>,
    pub search_generation: u64,
    pub server_search_query: Option<String>,
    pub search_selected_id: Option<i64>,
    pub search_running_server: bool,

    // Settings state
    pub settings: AppSettings,

    // Scheduler / Auth live status
    pub active_threads: usize,
    pub max_threads: usize,
    pub in_flight_accounts: usize,
    pub active_login: Option<ActiveLoginBanner>,
    pub status_banner: Option<String>,

    pub compose: ComposeState,
    pub copy_feedback: CopyFeedback,
}

impl OutlookAppView {
    pub fn new(
        backend: BackendHandle,
        opts: LaunchOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let account_filter_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter accounts by email..."));
        let quick_add_email_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("user@outlook.com"));
        let import_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(5)
                .soft_wrap(false)
                .placeholder(
                    "email|password|refresh_token|client_id|alias  OR  email|password  OR  email",
                )
        });
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(
                "Search mail or use from:, to:, subject:, has:otp, is:unread, before:, after:...",
            )
        });
        let palette_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(
                "Jump to account, folder, screen, action — or type / to search mail...",
            )
        });
        let mailbox_account_search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search accounts (10,000+ supported)...")
        });
        let focus_handle = cx.focus_handle();
        let telegram = TelegramForm::new(&backend, window, cx);

        let settings = backend.load_settings();
        let accounts = backend.list_accounts();
        let weak_self = cx.weak_entity();
        let accounts_for_table = accounts.clone();
        let backend_for_table = backend.clone();
        let accounts_table = cx.new(|cx| {
            TableState::new(
                AccountsTableDelegate::new(accounts_for_table, backend_for_table, weak_self),
                window,
                cx,
            )
            .multiple(true)
            .sortable(true)
            .col_resizable(true)
            .col_movable(false)
        });
        let selection_events = accounts_table.read(cx).selection_events().clone();
        let subscriptions = vec![
            cx.observe(&account_filter_input, |this, _, cx| {
                this.sync_accounts_table(cx);
            }),
            cx.subscribe(&selection_events, |_, _, _, cx| {
                cx.notify();
            }),
            cx.subscribe_in(
                &search_input,
                window,
                |this, input, event: &InputEvent, window, cx| {
                    this.on_search_input_event(input, event, window, cx);
                },
            ),
            cx.subscribe_in(
                &palette_input,
                window,
                |this, input, event: &InputEvent, window, cx| {
                    this.on_palette_input_event(input, event, window, cx);
                },
            ),
            cx.subscribe_in(
                &import_input,
                window,
                |this, input, event: &InputEvent, window, cx| {
                    this.on_import_input_event(input, event, window, cx);
                },
            ),
        ];
        let selected_account_id = accounts.first().map(|a| a.id);
        let folders = selected_account_id
            .map(|id| backend.list_folders(id))
            .unwrap_or_default();
        let selected_folder_id = resolve_selected_folder(&folders, None, false);
        let messages = backend.list_messages(selected_account_id, selected_folder_id, false, 100);
        let selected_message_id = messages.first().map(|m| m.id);
        let selected_detail = selected_message_id.and_then(|mid| backend.get_message_detail(mid));
        if let Some(mid) = selected_message_id
            && !opts.demo_seed
            && selected_detail
                .as_ref()
                .is_none_or(|d| !d.summary.has_cached_body)
        {
            backend.trigger_load_message_body(mid, false);
        }
        let search_results = backend.search_local(&SearchQuery {
            limit: 100,
            ..Default::default()
        });
        let search_selected_id = search_results.first().map(|m| m.id);

        if let Some(mut rx) = backend.take_receiver() {
            cx.spawn_in(window, async move |this, cx| {
                while let Some(note) = rx.recv().await {
                    let _ = this.update_in(cx, |view, window, cx| {
                        view.handle_notification(note, window, cx);
                    });
                }
            })
            .detach();
        }

        let mut view = Self {
            max_threads: settings.max_concurrent_threads,
            backend,
            focus_handle,
            active_tab: opts.initial_tab,
            accounts,
            accounts_table,
            status_filter: None,
            account_filter_input,
            quick_add_email_input,
            show_quick_add: false,
            file_dialog: Default::default(),
            _subscriptions: subscriptions,
            palette_input,
            palette: CommandPaletteState::default(),
            palette_scroll: ScrollHandle::new(),
            palette_mail_scroll: ScrollHandle::new(),
            palette_debounce_gen: 0,
            palette_synced_query: String::new(),
            palette_synced_cursor: 0,
            palette_synced_mode: PaletteMode::All,
            import_modal: ImportModalState::new(opts.open_import_modal),
            import_input,
            selected_account_id,
            mailbox_picker_open: false,
            mailbox_account_search_input,
            folders,
            selected_folder_id,
            mailbox_all_folders: false,
            messages,
            selected_message_id,
            selected_detail,
            mailbox_otp_only: false,
            body_view_mode: BodyViewMode::Rich,
            search_input,
            telegram,
            rules: {
                let rules = crate::rules_state::RulesState::default();
                if let Some(y) = opts.scroll_y {
                    rules.scroll.set_offset(point(px(0.), px(-y)));
                }
                rules
            },
            settings_scroll: {
                let handle = ScrollHandle::new();
                if let Some(y) = opts.scroll_y {
                    handle.set_offset(point(px(0.), px(-y)));
                }
                handle
            },
            search_autocomplete: AutocompleteState::default(),
            search_ac_scroll: ScrollHandle::new(),
            search_debounce_gen: 0,
            search_ac_debounce_gen: 0,
            search_ac_synced_query: String::new(),
            search_ac_synced_cursor: 0,
            search_last_ms: None,
            search_account_id: None,
            search_otp_only: false,
            search_unread_only: false,
            search_has_attachments: false,
            search_results,
            server_search_hits: Vec::new(),
            search_server_ids: std::collections::HashSet::new(),
            search_generation: 0,
            server_search_query: None,
            search_selected_id,
            search_running_server: false,
            settings,
            active_threads: 0,
            in_flight_accounts: 0,
            active_login: None,
            status_banner: None,
            compose: ComposeState::default(),
            copy_feedback: CopyFeedback::default(),
        };
        view.start_rules_refresh(cx);
        // A reply being typed must survive closing the window or quitting.
        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            let _ = weak.update(cx, |view, cx| view.save_compose(cx));
            true
        });
        cx.on_app_quit(|view, cx| {
            view.save_compose(cx);
            async {}
        })
        .detach();
        if opts.demo_seed
            && let Some(state) = &opts.demo_rules
        {
            view.rules_launch(state, window, cx);
            // Opening a sub-screen scrolls to the top; keep the requested offset.
            if let Some(y) = opts.scroll_y {
                view.rules.scroll.set_offset(point(px(0.), px(-y)));
            }
        }
        if opts.demo_seed && opts.open_import_modal {
            view.import_modal.seed_demo_preview(
                "alex.chen@outlook.com|demo|M.C501_BAY_demo_0123456789abcdefghijklmnopqrstuvwxyz|9e5f94bc-e8a4-4e73-b8be-63364c29d753|r1\n\
                 new.user@hotmail.com\n\
                 bad-line|pw|M.Cshort|9e5f94bc-e8a4-4e73-b8be-63364c29d753|r2",
            );
        }
        if let Some(sq) = opts.search_query.clone() {
            view.search_input.update(cx, |inp, cx| {
                inp.replace_all(sq, window, cx);
            });
            view.run_timed_local_search(cx);
        }
        if opts.open_autocomplete {
            view.active_tab = NavTab::Search;
            view.search_autocomplete.open = true;
            view.refresh_search_autocomplete(cx);
            view.search_input
                .update(cx, |inp, cx| inp.focus(window, cx));
        }
        if opts.open_palette {
            let mode = if opts.palette_mail_search {
                PaletteMode::SearchMail
            } else {
                PaletteMode::All
            };
            view.palette.open_with_mode(mode);
            if let Some(pq) = opts.palette_query.clone() {
                view.palette_input.update(cx, |inp, cx| {
                    inp.replace_all(pq, window, cx);
                });
            }
            view.refresh_palette_items(cx);
            view.palette_input
                .update(cx, |inp, cx| inp.focus(window, cx));
        } else if !opts.open_autocomplete {
            view.focus_handle.focus(window, cx);
        }
        view
    }

    pub fn refresh_from_store(&mut self, cx: &mut Context<Self>) {
        self.accounts = self.backend.list_accounts();
        let live_ids: std::collections::HashSet<i64> = self.accounts.iter().map(|a| a.id).collect();
        if self
            .selected_account_id
            .is_some_and(|id| !live_ids.contains(&id))
        {
            self.selected_account_id = None;
            self.selected_folder_id = None;
            self.mailbox_all_folders = false;
        }
        if self
            .selected_detail
            .as_ref()
            .is_some_and(|d| !live_ids.contains(&d.summary.account_id))
        {
            self.selected_message_id = None;
            self.selected_detail = None;
        }
        // Evict cached server-search hits belonging to accounts that were deleted.
        self.server_search_hits
            .retain(|m| live_ids.contains(&m.account_id));
        self.search_server_ids = self.server_search_hits.iter().map(|m| m.id).collect();
        self.sync_accounts_table(cx);
        self.refresh_mailbox_data();
        self.refresh_local_search(cx);
        cx.notify();
    }

    pub fn set_status_filter(&mut self, filter: Option<AccountStatus>, cx: &mut Context<Self>) {
        self.status_filter = filter;
        self.sync_accounts_table(cx);
        cx.notify();
    }

    pub fn sync_accounts_table(&mut self, cx: &mut Context<Self>) {
        let filter_text = self
            .account_filter_input
            .read(cx)
            .value()
            .trim()
            .to_ascii_lowercase();
        let status_filter = self.status_filter;
        let filtered: Vec<Account> = self
            .accounts
            .iter()
            .filter(|a| status_filter.is_none_or(|st| a.status == st))
            .filter(|a| {
                filter_text.is_empty() || a.email.to_ascii_lowercase().contains(&filter_text)
            })
            .cloned()
            .collect();
        self.accounts_table.update(cx, |table, cx| {
            table.delegate_mut().set_rows(filtered);
            table.refresh(cx);
        });
    }

    pub fn selected_account_ids(&self, cx: &App) -> Vec<i64> {
        let table = self.accounts_table.read(cx);
        let rows = table.selected_rows(cx);
        let delegate = table.delegate();
        rows.into_iter()
            .filter_map(|ix| delegate.account_id_at(ix))
            .collect()
    }

    pub fn refresh_mailbox_data(&mut self) {
        self.folders = self
            .selected_account_id
            .map(|id| self.backend.list_folders(id))
            .unwrap_or_default();
        self.selected_folder_id = if self.selected_account_id.is_some() {
            resolve_selected_folder(
                &self.folders,
                self.selected_folder_id,
                self.mailbox_all_folders,
            )
        } else {
            None
        };
        self.messages = if self.selected_account_id.is_some() {
            self.backend.list_messages(
                self.selected_account_id,
                self.selected_folder_id,
                self.mailbox_otp_only,
                150,
            )
        } else {
            self.backend
                .list_unified_inbox_messages(self.mailbox_otp_only, 150)
        };
        if let Some(mid) = self.selected_message_id
            && !self.messages.iter().any(|m| m.id == mid)
        {
            // Distinguish older search-opened messages that are outside the 150-row cap
            // from messages whose DB record was deleted or left the active scope.
            let still_valid = self.backend.get_message_detail(mid).is_some_and(|d| {
                self.selected_account_id
                    .is_none_or(|aid| d.summary.account_id == aid)
                    && self
                        .selected_folder_id
                        .is_none_or(|fid| d.summary.folder_id == fid)
            });
            if !still_valid {
                self.selected_message_id = None;
                self.selected_detail = None;
            }
        }
    }

    pub fn refresh_local_search(&mut self, cx: &App) {
        let q = self.search_input.read(cx).value().to_string();
        let normalized_q = q.trim().to_owned();
        if self.server_search_query.as_deref() != Some(normalized_q.as_str()) {
            self.server_search_hits.clear();
            self.search_server_ids.clear();
            self.server_search_query = None;
        }
        let search_query = SearchQuery {
            text: q,
            account_id: self.search_account_id,
            folder_id: None,
            otp_only: self.search_otp_only,
            unread_only: self.search_unread_only,
            has_attachments: self.search_has_attachments,
            limit: 150,
            include_server: false,
        };
        let mut merged = self.backend.search_local(&search_query);
        let mut seen: std::collections::HashSet<i64> = merged.iter().map(|m| m.id).collect();
        let candidate_ids: Vec<i64> = self
            .server_search_hits
            .iter()
            .filter(|h| !seen.contains(&h.id))
            .map(|h| h.id)
            .collect();
        if !candidate_ids.is_empty() {
            let allowed = self
                .backend
                .filter_message_ids_matching_query(&candidate_ids, &search_query);
            for hit in &self.server_search_hits {
                if allowed.contains(&hit.id) && seen.insert(hit.id) {
                    merged.push(hit.clone());
                }
            }
        }
        merged.sort_by_key(|m| std::cmp::Reverse(m.received_at));
        self.search_results = merged;
        if self
            .search_selected_id
            .is_none_or(|id| !self.search_results.iter().any(|m| m.id == id))
        {
            self.search_selected_id = self.search_results.first().map(|m| m.id);
        }
    }

    pub fn open_mailbox_for_account(&mut self, account_id: i64, cx: &mut Context<Self>) {
        self.select_mailbox_scope(Some(account_id), cx);
        self.active_tab = NavTab::Mailbox;
        cx.notify();
    }

    pub fn select_mailbox_scope(&mut self, account_id: Option<i64>, cx: &mut Context<Self>) {
        self.selected_account_id = account_id;
        self.mailbox_picker_open = false;
        self.mailbox_all_folders = false;
        self.selected_folder_id = None;
        self.selected_message_id = None;
        self.selected_detail = None;
        self.refresh_mailbox_data();
        if let Some(first) = self.messages.first() {
            let mid = first.id;
            self.selected_message_id = Some(mid);
            self.backend.trigger_load_message_body(mid, false);
        }
        cx.notify();
    }

    pub fn open_search_result_in_mailbox(
        &mut self,
        account_id: i64,
        folder_id: i64,
        message_id: i64,
        cx: &mut Context<Self>,
    ) {
        self.selected_account_id = Some(account_id);
        self.mailbox_picker_open = false;
        let folders = self.backend.list_folders(account_id);
        if folders.iter().any(|f| f.id == folder_id) {
            self.selected_folder_id = Some(folder_id);
            self.mailbox_all_folders = false;
        } else {
            self.selected_folder_id = None;
            self.mailbox_all_folders = true;
        }
        self.refresh_mailbox_data();
        self.selected_message_id = Some(message_id);
        self.selected_detail = None;
        self.backend.trigger_load_message_body(message_id, false);
        self.active_tab = NavTab::Mailbox;
        cx.notify();
    }

    fn handle_notification(
        &mut self,
        note: UiNotification,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match note {
            UiNotification::AccountsChanged => {
                self.refresh_from_store(cx);
            }
            UiNotification::Progress {
                active,
                limit,
                in_flight,
            } => {
                self.active_threads = active;
                self.max_threads = limit;
                self.in_flight_accounts = in_flight;
                cx.notify();
            }
            UiNotification::ToastSuccess(msg) => {
                self.status_banner = Some(msg.clone());
                window.push_notification(Notification::success(msg), cx);
                cx.notify();
            }
            UiNotification::ToastError(msg) => {
                self.status_banner = Some(msg.clone());
                window.push_notification(error_toast(msg), cx);
                cx.notify();
            }
            UiNotification::BrowserLoginStarted {
                account_id,
                email,
                authorize_url,
            } => {
                self.active_login = Some(ActiveLoginBanner::Browser {
                    account_id,
                    email,
                    authorize_url,
                });
                cx.notify();
            }
            UiNotification::DeviceCodeStarted {
                account_id,
                email,
                challenge,
            } => {
                self.active_login = Some(ActiveLoginBanner::DeviceCode {
                    account_id,
                    email,
                    challenge,
                });
                cx.notify();
            }
            UiNotification::LoginFinished {
                account_id,
                ok,
                message,
            } => {
                if self.active_login.as_ref().is_some_and(|b| match b {
                    ActiveLoginBanner::Browser {
                        account_id: aid, ..
                    }
                    | ActiveLoginBanner::DeviceCode {
                        account_id: aid, ..
                    } => *aid == account_id,
                }) {
                    self.active_login = None;
                }
                self.refresh_from_store(cx);
                if ok {
                    self.compose.signed_in.insert(account_id);
                    window.push_notification(Notification::success(message), cx);
                } else {
                    window.push_notification(error_toast(message), cx);
                }
                cx.notify();
            }
            UiNotification::ReplyPrepared { message_id, result } => {
                self.on_reply_prepared(message_id, result, window, cx);
            }
            UiNotification::ReplyFinished {
                outgoing_id,
                result,
            } => self.on_reply_finished(outgoing_id, result, window, cx),
            UiNotification::MessageDetailLoaded(detail) => {
                self.rules_body_loaded(detail.summary.id, window, cx);
                if self.selected_message_id == Some(detail.summary.id) {
                    self.selected_detail = Some(*detail);
                    cx.notify();
                }
            }
            UiNotification::ServerSearchCompleted {
                generation,
                query,
                results,
                targeted_accounts,
                failed_accounts,
                first_error,
            } => {
                let current_q = self.search_input.read(cx).value().trim().to_owned();
                if generation != self.search_generation || query.trim() != current_q {
                    return;
                }
                let live_ids: std::collections::HashSet<i64> =
                    self.accounts.iter().map(|a| a.id).collect();
                let live_results: Vec<MessageSummary> = results
                    .into_iter()
                    .filter(|r| live_ids.contains(&r.account_id))
                    .collect();
                self.search_running_server = false;
                self.server_search_query = Some(query.trim().to_owned());
                self.search_server_ids = live_results.iter().map(|r| r.id).collect();
                self.server_search_hits = live_results.clone();
                self.refresh_local_search(cx);
                if targeted_accounts == 0 {
                    window.push_notification(
                        Notification::warning("No signed-in accounts available for server search"),
                        cx,
                    );
                } else if failed_accounts > 0 && live_results.is_empty() {
                    let detail = first_error.unwrap_or_else(|| "Unknown error".into());
                    window.push_notification(
                        error_toast(format!(
                            "Server search failed for {failed_accounts}/{targeted_accounts} account(s): {detail}"
                        )),
                        cx,
                    );
                } else if failed_accounts > 0 {
                    let detail = first_error.unwrap_or_else(|| "Unknown error".into());
                    window.push_notification(
                        Notification::warning(format!(
                            "Merged {} server hits, but {failed_accounts}/{targeted_accounts} account(s) failed: {detail}",
                            live_results.len()
                        )),
                        cx,
                    );
                } else {
                    window.push_notification(
                        Notification::success(format!(
                            "Server search merged {} matching messages",
                            live_results.len()
                        )),
                        cx,
                    );
                }
                cx.notify();
            }
        }
    }
}

impl Render for OutlookAppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_compose(window, cx);
        let theme = cx.theme();
        let bg = theme.background;
        let border = theme.border;
        let muted_fg = theme.muted_foreground;

        let main_pane = match self.active_tab {
            NavTab::Accounts => views::accounts::render_accounts_view(self, window, cx),
            NavTab::Mailbox => views::mailbox::render_mailbox_view(self, window, cx),
            NavTab::Search => views::search::render_search_view(self, window, cx),
            NavTab::Rules => views::rules::render_rules_view(self, window, cx),
            NavTab::Settings => views::settings::render_settings_view(self, window, cx),
        };

        let status_left = self.status_banner.clone().unwrap_or_else(|| {
            if self.settings.check_interval_minutes > 0 {
                format!(
                    "Thunderbird OAuth2 (9e5f94bc...d753) | Auto-check every {}m",
                    self.settings.check_interval_minutes
                )
            } else {
                "Thunderbird OAuth2 (9e5f94bc...d753) | Auto-check paused".into()
            }
        });
        let status_right = format!(
            "Threads: {} / {} active | Accounts: {}",
            self.active_threads,
            self.max_threads,
            self.accounts.len()
        );

        let mut root = div()
            .id("outlook-app-root")
            .key_context(CTX_APP)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &ToggleCommandPalette, window, cx| {
                this.toggle_command_palette(window, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusSearchOrFilter, window, cx| {
                this.focus_search_or_filter(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CheckCurrentAccount, window, cx| {
                this.check_current_account_shortcut(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CopyAllMessage, window, cx| {
                this.copy_all_from_shortcut(window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenReply, window, cx| {
                this.reply_shortcut(window, cx);
            }))
            .on_action(cx.listener(|this, _: &DismissOverlay, window, cx| {
                this.dismiss_top_overlay(window, cx);
            }))
            .v_flex()
            .size_full()
            .bg(bg)
            .relative()
            .child(
                div()
                    .h_flex()
                    .items_stretch()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(views::sidebar::render_sidebar(self, cx))
                    .child(
                        div()
                            .v_flex()
                            .flex_1()
                            .h_full()
                            .min_w_0()
                            .min_h_0()
                            .overflow_hidden()
                            .child(main_pane),
                    ),
            )
            .child(
                div()
                    .h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_between()
                    .h(px(28.))
                    .px_4()
                    .bg(bg)
                    .border_t_1()
                    .border_color(border)
                    .text_xs()
                    .text_color(muted_fg)
                    .child(status_left)
                    .child(status_right),
            );

        if self.import_modal.open {
            root = root.child(views::import_modal::render_import_modal(self, window, cx));
        }

        if self.palette.open {
            root = root.child(views::command_palette::render_command_palette(
                self, window, cx,
            ));
        }

        root
    }
}

pub(crate) fn resolve_selected_folder(
    folders: &[Folder],
    current: Option<i64>,
    unrestricted: bool,
) -> Option<i64> {
    if unrestricted {
        return None;
    }
    if let Some(fid) = current
        && folders.iter().any(|f| f.id == fid)
    {
        return Some(fid);
    }
    folders
        .iter()
        .find(|f| f.well_known_role.as_deref() == Some("inbox"))
        .or_else(|| {
            folders
                .iter()
                .find(|f| f.display_name.eq_ignore_ascii_case("inbox"))
        })
        .or_else(|| folders.first())
        .map(|f| f.id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_folder(id: i64, name: &str, role: Option<&str>) -> Folder {
        Folder {
            id,
            account_id: 1,
            remote_id: name.to_ascii_lowercase(),
            display_name: name.to_owned(),
            well_known_role: role.map(str::to_owned),
            unread_count: 0,
            total_count: 0,
            imap_uidvalidity: None,
            imap_last_uid: None,
            updated_at: 0,
        }
    }

    #[::core::prelude::v1::test]
    fn resolve_selected_folder_prefers_inbox_when_entering_account_scope() {
        let folders = vec![
            mk_folder(10, "Junk Email", Some("junk")),
            mk_folder(11, "Sent Items", Some("sent")),
            mk_folder(12, "Inbox", Some("inbox")),
        ];
        assert_eq!(resolve_selected_folder(&folders, None, false), Some(12));
        // Preserves explicit user-selected non-inbox folder while it exists.
        assert_eq!(resolve_selected_folder(&folders, Some(10), false), Some(10));
        // Repairs deleted/stale folder id back to Inbox.
        assert_eq!(
            resolve_selected_folder(&folders, Some(999), false),
            Some(12)
        );
        // Preserves unrestricted scope when explicitly requested for search fallback.
        assert_eq!(resolve_selected_folder(&folders, None, true), None);
    }

    #[::core::prelude::v1::test]
    fn resolve_selected_folder_handles_empty_and_localized_folders() {
        assert_eq!(resolve_selected_folder(&[], None, false), None);
        let localized = vec![
            mk_folder(20, "Courrier indesirable", Some("junk")),
            mk_folder(21, "Boite de reception", Some("inbox")),
        ];
        assert_eq!(resolve_selected_folder(&localized, None, false), Some(21));
    }
}
