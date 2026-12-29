use std::time::Duration;

use gpui_kit::component::input::{InputEvent, InputState, Position};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::*;
use gpui_kit::*;
use outlook_store::ContactRole;

use crate::autocomplete::{
    AutocompleteEnterOutcome, AutocompleteInput, MAX_AUTOCOMPLETE_CONTACTS,
    MAX_AUTOCOMPLETE_FOLDERS, MAX_AUTOCOMPLETE_RECENTS, needed_contact_lookup,
};
use crate::feedback::Copied;
use crate::palette::{PaletteBuildInput, PaletteCommand, PaletteMode};
use crate::state::{NavTab, OutlookAppView};
use crate::views::selectable_text::full_copy_text;

const SEARCH_DEBOUNCE_MS: u64 = 160;
const AUTOCOMPLETE_DEBOUNCE_MS: u64 = 80;

impl OutlookAppView {
    pub fn open_command_palette(
        &mut self,
        mode: PaletteMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search_autocomplete.close();
        self.mailbox_picker_open = false;
        self.palette.open_with_mode(mode);
        self.palette_input.update(cx, |inp, cx| {
            inp.set_value("", window, cx);
            inp.focus(window, cx);
        });
        self.refresh_palette_items(cx);
        cx.notify();
    }

    pub fn close_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.palette.open {
            return;
        }
        self.palette.close();
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    pub fn toggle_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.open {
            self.close_command_palette(window, cx);
        } else {
            self.open_command_palette(PaletteMode::All, window, cx);
        }
    }

    pub fn set_palette_mode(
        &mut self,
        mode: PaletteMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.palette.mode != PaletteMode::SearchMail {
            let current = self.palette_input.read(cx).value().to_string();
            if let Some(stripped) = current.strip_prefix('/') {
                let s = stripped.to_owned();
                let len = s.len();
                set_input_text_and_cursor(&self.palette_input, s, len, window, cx);
            }
        }
        self.palette.set_mode(mode);
        self.palette_input
            .update(cx, |inp, cx| inp.focus(window, cx));
        self.refresh_palette_items(cx);
        cx.notify();
    }

    pub fn refresh_palette_items(&mut self, cx: &mut Context<Self>) {
        let query = self.palette_input.read(cx).value().to_string();
        let cursor_byte = self.palette_input.read(cx).cursor();
        self.palette_debounce_gen = self.palette_debounce_gen.wrapping_add(1);
        self.palette_synced_query = query.clone();
        self.palette_synced_cursor = cursor_byte;
        self.palette_synced_mode = self.palette.mode;
        let palette_recents = self.backend.list_palette_recents(12);

        let (senders, recipients, folder_names, recent_searches) =
            if self.palette.is_mail_search_active(&query) {
                let (mail_q, mail_cur) = if self.palette.mode == PaletteMode::SearchMail {
                    (query.as_str(), cursor_byte)
                } else {
                    (
                        query.strip_prefix('/').unwrap_or(query.as_str()),
                        cursor_byte.saturating_sub(1),
                    )
                };
                self.load_autocomplete_sources(mail_q, mail_cur, self.selected_account_id)
            } else {
                (Vec::new(), Vec::new(), Vec::new(), Vec::new())
            };

        self.palette.refresh(PaletteBuildInput {
            query: &query,
            cursor_byte,
            accounts: &self.accounts,
            selected_account_id: self.selected_account_id,
            current_folders: &self.folders,
            palette_recents: &palette_recents,
            senders: &senders,
            recipients: &recipients,
            folder_names: &folder_names,
            recent_searches: &recent_searches,
        });
        self.scroll_palette_selection_into_view(&query);
    }

    pub fn ensure_palette_synced(&mut self, cx: &mut Context<Self>) {
        let current = self.palette_input.read(cx).value().to_string();
        let cursor = self.palette_input.read(cx).cursor();
        if self.palette_synced_query != current
            || self.palette_synced_cursor != cursor
            || self.palette_synced_mode != self.palette.mode
        {
            self.refresh_palette_items(cx);
        }
    }

    pub fn scroll_palette_selection_into_view(&self, raw_query: &str) {
        if self.palette.is_mail_search_active(raw_query) {
            if let Some(child_ix) = self.palette.mail_autocomplete.selected_scroll_child_index() {
                self.palette_mail_scroll.scroll_to_item(child_ix);
            }
        } else if let Some(child_ix) = self.palette.selected_scroll_child_index() {
            self.palette_scroll.scroll_to_item(child_ix);
        }
    }

    pub fn step_palette_up(&mut self, cx: &mut Context<Self>) {
        self.ensure_palette_synced(cx);
        let q = self.palette_input.read(cx).value().to_string();
        self.palette.step_up(&q);
        self.scroll_palette_selection_into_view(&q);
        cx.notify();
    }

    pub fn step_palette_down(&mut self, cx: &mut Context<Self>) {
        self.ensure_palette_synced(cx);
        let q = self.palette_input.read(cx).value().to_string();
        self.palette.step_down(&q);
        self.scroll_palette_selection_into_view(&q);
        cx.notify();
    }

    pub fn on_palette_input_event(
        &mut self,
        _input: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.palette.open {
            return;
        }
        match event {
            InputEvent::Change => {
                self.palette_debounce_gen = self.palette_debounce_gen.wrapping_add(1);
                let debounce_gen = self.palette_debounce_gen;
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(AUTOCOMPLETE_DEBOUNCE_MS))
                        .await;
                    let _ = this.update_in(cx, |view, _, cx| {
                        if view.palette.open && view.palette_debounce_gen == debounce_gen {
                            view.refresh_palette_items(cx);
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            InputEvent::PressEnter { .. } => {
                self.confirm_palette_enter(window, cx);
            }
            _ => {}
        }
    }

    pub fn accept_palette_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_palette_synced(cx);
        let raw = self.palette_input.read(cx).value().to_string();
        if !self.palette.is_mail_search_active(&raw) {
            return;
        }
        let has_slash_prefix = self.palette.mode != PaletteMode::SearchMail && raw.starts_with('/');
        let inner = if has_slash_prefix { &raw[1..] } else { &raw };
        if let Some((updated, new_cursor, _)) = self.palette.mail_autocomplete.accept_current(inner)
        {
            let final_text = if has_slash_prefix {
                format!("/{updated}")
            } else {
                updated
            };
            let final_cursor = new_cursor + usize::from(has_slash_prefix);
            set_input_text_and_cursor(&self.palette_input, final_text, final_cursor, window, cx);
            self.refresh_palette_items(cx);
            cx.notify();
        }
    }

    pub fn accept_palette_autocomplete_index(
        &mut self,
        idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let raw = self.palette_input.read(cx).value().to_string();
        let has_slash_prefix = self.palette.mode != PaletteMode::SearchMail && raw.starts_with('/');
        let inner = if has_slash_prefix { &raw[1..] } else { &raw };
        if let Some((updated, new_cursor, suggestion)) =
            self.palette.mail_autocomplete.accept_at(idx, inner)
        {
            if suggestion.replace_full_query {
                self.close_command_palette(window, cx);
                self.run_mail_search_query(updated, true, window, cx);
            } else {
                let final_text = if has_slash_prefix {
                    format!("/{updated}")
                } else {
                    updated
                };
                let final_cursor = new_cursor + usize::from(has_slash_prefix);
                set_input_text_and_cursor(
                    &self.palette_input,
                    final_text,
                    final_cursor,
                    window,
                    cx,
                );
                self.refresh_palette_items(cx);
                cx.notify();
            }
        }
    }

    pub fn confirm_palette_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_palette_synced(cx);
        let raw = self.palette_input.read(cx).value().to_string();
        if self.palette.is_mail_search_active(&raw) {
            let has_slash_prefix =
                self.palette.mode != PaletteMode::SearchMail && raw.starts_with('/');
            let inner = if has_slash_prefix { &raw[1..] } else { &raw };
            match self.palette.mail_autocomplete.decide_enter() {
                AutocompleteEnterOutcome::AcceptAndKeepEditing(_) => {
                    self.accept_palette_tab(window, cx);
                }
                AutocompleteEnterOutcome::AcceptAndRunSearch(sel) => {
                    self.close_command_palette(window, cx);
                    self.run_mail_search_query(sel.insert_text, true, window, cx);
                }
                AutocompleteEnterOutcome::RunSearch => {
                    let query = inner.trim().to_owned();
                    self.close_command_palette(window, cx);
                    self.run_mail_search_query(query, true, window, cx);
                }
            }
            return;
        }

        if let Some(item) = self.palette.selected_item().cloned() {
            self.execute_palette_command(item.key, item.command, window, cx);
        } else if !raw.trim().is_empty() {
            let q = raw.trim().to_owned();
            self.close_command_palette(window, cx);
            self.run_mail_search_query(q, true, window, cx);
        }
    }

    pub fn execute_palette_item_at(
        &mut self,
        idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(item) = self.palette.items.get(idx).cloned() {
            self.execute_palette_command(item.key, item.command, window, cx);
        }
    }

    fn execute_palette_command(
        &mut self,
        key: String,
        cmd: PaletteCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(
            cmd,
            PaletteCommand::EnterMailSearchMode | PaletteCommand::RunMailSearch(_)
        ) {
            self.backend.record_palette_recent(&key);
        }

        match cmd {
            PaletteCommand::EnterMailSearchMode => {
                self.set_palette_mode(PaletteMode::SearchMail, window, cx);
                return;
            }
            PaletteCommand::RunMailSearch(q) => {
                self.close_command_palette(window, cx);
                self.run_mail_search_query(q, true, window, cx);
                return;
            }
            PaletteCommand::JumpScreen(tab) => {
                self.close_command_palette(window, cx);
                self.active_tab = tab;
                if tab == NavTab::Search {
                    self.refresh_local_search(cx);
                    self.search_input
                        .update(cx, |inp, cx| inp.focus(window, cx));
                } else if tab == NavTab::Mailbox {
                    self.refresh_mailbox_data();
                }
            }
            PaletteCommand::JumpUnifiedInbox => {
                self.close_command_palette(window, cx);
                self.select_mailbox_scope(None, cx);
                self.active_tab = NavTab::Mailbox;
            }
            PaletteCommand::JumpAccount(aid) => {
                self.close_command_palette(window, cx);
                self.open_mailbox_for_account(aid, cx);
            }
            PaletteCommand::JumpFolder {
                account_id,
                folder_id,
            } => {
                self.close_command_palette(window, cx);
                self.selected_account_id = Some(account_id);
                self.mailbox_all_folders = false;
                self.selected_folder_id = Some(folder_id);
                self.selected_message_id = None;
                self.selected_detail = None;
                self.refresh_mailbox_data();
                self.backend.trigger_sync_folder(account_id, folder_id);
                self.active_tab = NavTab::Mailbox;
            }
            PaletteCommand::ActionCheckAll => {
                self.close_command_palette(window, cx);
                self.backend.trigger_check_all();
                window
                    .push_notification(Notification::info("Checking all eligible accounts..."), cx);
            }
            PaletteCommand::ActionCheckCurrentAccount(aid) => {
                self.close_command_palette(window, cx);
                self.backend.trigger_check_account(aid);
                window.push_notification(Notification::info("Checking current account..."), cx);
            }
            PaletteCommand::ActionImportList => {
                self.close_command_palette(window, cx);
                self.open_import_modal(window, cx);
            }
            PaletteCommand::ActionAddSignIn => {
                self.close_command_palette(window, cx);
                self.active_tab = NavTab::Accounts;
                self.show_quick_add = true;
                self.quick_add_email_input
                    .update(cx, |inp, cx| inp.focus(window, cx));
            }
        }
        cx.notify();
    }

    pub fn run_mail_search_query(
        &mut self,
        query: String,
        record_recent: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_tab = NavTab::Search;
        self.search_autocomplete.close();
        self.reset_server_search();

        let len = query.len();
        set_input_text_and_cursor(&self.search_input, query.clone(), len, window, cx);
        if record_recent && !query.trim().is_empty() {
            self.backend.record_recent_search(query.trim());
        }
        self.refresh_local_search(cx);
        cx.notify();
    }

    pub fn on_search_input_event(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Focus => {
                self.search_autocomplete.open = true;
                self.refresh_search_autocomplete(cx);
                cx.notify();
            }
            InputEvent::Blur => {
                self.search_autocomplete.close();
                cx.notify();
            }
            InputEvent::Change => {
                // A programmatic replace followed by Enter or a scope change
                // already dispatched this query before GPUI delivers Change.
                if self.search_requested.as_deref() == Some(input.read(cx).value().as_ref()) {
                    return;
                }
                self.search_requested = None;
                self.search_autocomplete.open = true;
                self.reset_server_search();
                self.search_pending = true;
                self.search_failed = false;
                self.search_selected_id = None;
                self.search_results.clear();
                self.search_debounce_gen = self.search_debounce_gen.wrapping_add(1);
                self.search_ac_debounce_gen = self.search_ac_debounce_gen.wrapping_add(1);
                let debounce_gen = self.search_debounce_gen;
                let ac_debounce_gen = self.search_ac_debounce_gen;

                // Debounce autocomplete contact/operator suggestions (80ms)
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(AUTOCOMPLETE_DEBOUNCE_MS))
                        .await;
                    let _ = this.update_in(cx, |view, _, cx| {
                        if view.search_ac_debounce_gen == ac_debounce_gen
                            && view.search_autocomplete.open
                        {
                            view.refresh_search_autocomplete(cx);
                            cx.notify();
                        }
                    });
                })
                .detach();

                // Debounce search-as-you-type FTS5 execution (160ms)
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(SEARCH_DEBOUNCE_MS))
                        .await;
                    let _ = this.update_in(cx, |view, _, cx| {
                        if view.search_debounce_gen == debounce_gen {
                            view.refresh_local_search(cx);
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            InputEvent::PressEnter { .. } => {
                self.confirm_search_autocomplete_enter(window, cx);
            }
        }
    }

    pub fn refresh_search_autocomplete(&mut self, cx: &mut Context<Self>) {
        let query = self.search_input.read(cx).value().to_string();
        let cursor_byte = self.search_input.read(cx).cursor();
        self.search_ac_debounce_gen = self.search_ac_debounce_gen.wrapping_add(1);
        self.search_ac_synced_query = query.clone();
        self.search_ac_synced_cursor = cursor_byte;
        let (senders, recipients, folders, recents) =
            self.load_autocomplete_sources(&query, cursor_byte, self.search_account_id);
        self.search_autocomplete.refresh(AutocompleteInput {
            query: &query,
            cursor_byte,
            accounts: &self.accounts,
            senders: &senders,
            recipients: &recipients,
            folders: &folders,
            recent_searches: &recents,
        });
        if let Some(child_ix) = self.search_autocomplete.selected_scroll_child_index() {
            self.search_ac_scroll.scroll_to_item(child_ix);
        }
    }

    pub fn ensure_search_autocomplete_synced(&mut self, cx: &mut Context<Self>) {
        let current = self.search_input.read(cx).value().to_string();
        let cursor = self.search_input.read(cx).cursor();
        if self.search_ac_synced_query != current || self.search_ac_synced_cursor != cursor {
            self.refresh_search_autocomplete(cx);
        }
    }

    pub fn step_search_autocomplete_up(&mut self, cx: &mut Context<Self>) {
        self.ensure_search_autocomplete_synced(cx);
        self.search_autocomplete.move_up();
        if let Some(child_ix) = self.search_autocomplete.selected_scroll_child_index() {
            self.search_ac_scroll.scroll_to_item(child_ix);
        }
        cx.notify();
    }

    pub fn step_search_autocomplete_down(&mut self, cx: &mut Context<Self>) {
        self.ensure_search_autocomplete_synced(cx);
        self.search_autocomplete.move_down();
        if let Some(child_ix) = self.search_autocomplete.selected_scroll_child_index() {
            self.search_ac_scroll.scroll_to_item(child_ix);
        }
        cx.notify();
    }

    pub fn accept_search_autocomplete_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_search_autocomplete_synced(cx);
        let current = self.search_input.read(cx).value().to_string();
        if let Some((updated, new_cursor, suggestion)) =
            self.search_autocomplete.accept_current(&current)
        {
            set_input_text_and_cursor(&self.search_input, updated.clone(), new_cursor, window, cx);
            if suggestion.replace_full_query {
                self.search_autocomplete.close();
                self.backend.record_recent_search(updated.trim());
                self.refresh_local_search(cx);
            } else {
                self.search_autocomplete.open = true;
                self.refresh_search_autocomplete(cx);
                self.refresh_local_search(cx);
            }
            cx.notify();
        }
    }

    pub fn accept_search_autocomplete_index(
        &mut self,
        idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self.search_input.read(cx).value().to_string();
        if let Some((updated, new_cursor, suggestion)) =
            self.search_autocomplete.accept_at(idx, &current)
        {
            set_input_text_and_cursor(&self.search_input, updated.clone(), new_cursor, window, cx);
            if suggestion.replace_full_query {
                self.search_autocomplete.close();
                self.backend.record_recent_search(updated.trim());
                self.refresh_local_search(cx);
            } else {
                self.search_autocomplete.open = true;
                self.refresh_search_autocomplete(cx);
                self.refresh_local_search(cx);
            }
            cx.notify();
        }
    }

    pub fn confirm_search_autocomplete_enter(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.search_autocomplete.open {
            self.ensure_search_autocomplete_synced(cx);
        }
        match self.search_autocomplete.decide_enter() {
            AutocompleteEnterOutcome::AcceptAndKeepEditing(_) => {
                self.accept_search_autocomplete_tab(window, cx);
            }
            AutocompleteEnterOutcome::AcceptAndRunSearch(sel) => {
                self.run_mail_search_query(sel.insert_text, true, window, cx);
            }
            AutocompleteEnterOutcome::RunSearch => {
                let q = self.search_input.read(cx).value().to_string();
                self.search_autocomplete.close();
                if !q.trim().is_empty() {
                    self.backend.record_recent_search(q.trim());
                }
                self.search_generation = self.search_generation.wrapping_add(1);
                self.search_running_server = false;
                self.refresh_local_search(cx);
                cx.notify();
            }
        }
    }

    pub fn clear_recent_searches(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.backend.clear_recent_searches();
        if self.search_autocomplete.open {
            self.refresh_search_autocomplete(cx);
        }
        if self.palette.open {
            self.refresh_palette_items(cx);
        }
        window.push_notification(Notification::info("Recent searches cleared"), cx);
        cx.notify();
    }

    /// `Cmd+F` (`Ctrl+F` on Windows/Linux): focus current screen's filter or search input.
    pub fn focus_search_or_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.open {
            self.palette_input
                .update(cx, |inp, cx| inp.focus(window, cx));
            return;
        }
        match self.active_tab {
            NavTab::Accounts => {
                self.account_filter_input
                    .update(cx, |inp, cx| inp.focus(window, cx));
            }
            NavTab::Mailbox => {
                self.mailbox_picker_open = f32::from(window.viewport_size().width)
                    < crate::views::account_column::COLUMN_FROM;
                self.mailbox_account_search_input
                    .update(cx, |inp, cx| inp.focus(window, cx));
                cx.notify();
            }
            NavTab::Search => {
                self.search_autocomplete.open = true;
                self.refresh_search_autocomplete(cx);
                self.search_input
                    .update(cx, |inp, cx| inp.focus(window, cx));
                cx.notify();
            }
            NavTab::Settings | NavTab::Rules => {
                self.active_tab = NavTab::Search;
                self.refresh_local_search(cx);
                self.search_autocomplete.open = true;
                self.refresh_search_autocomplete(cx);
                self.search_input
                    .update(cx, |inp, cx| inp.focus(window, cx));
                cx.notify();
            }
        }
    }

    /// `Cmd+R` (`Ctrl+R` on Windows/Linux): check current account (or all eligible if none focused).
    pub fn check_current_account_shortcut(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.open {
            self.close_command_palette(window, cx);
        }
        let target_account_id = match self.active_tab {
            NavTab::Accounts => {
                let ids = self.selected_account_ids(cx);
                if ids.len() == 1 { Some(ids[0]) } else { None }
            }
            _ => self.selected_account_id,
        };

        if let Some(aid) = target_account_id {
            self.backend.trigger_check_account(aid);
            window.push_notification(Notification::info("Checking current account..."), cx);
        } else {
            self.backend.trigger_check_all();
            window.push_notification(Notification::info("Checking all eligible accounts..."), cx);
        }
    }

    /// Cmd/Ctrl+Shift+C and the "Copy all" button: copy the whole open message
    /// in the current view mode. Does nothing while the content is not loaded.
    pub fn copy_all_message(&mut self, cx: &mut Context<Self>) {
        if self.active_tab != NavTab::Mailbox || self.palette.open || self.import_modal.open {
            return;
        }
        let Some(text) = self
            .selected_detail
            .as_ref()
            .filter(|d| Some(d.summary.id) == self.selected_message_id)
            .and_then(|d| full_copy_text(d, self.body_view_mode))
        else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        if let Some(id) = self.selected_message_id {
            self.flash_copied(Copied::Message(id), cx);
        }
    }

    /// The button may be scrolled out of view, so the shortcut also toasts.
    pub fn copy_all_from_shortcut(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.copy_feedback.generation();
        self.copy_all_message(cx);
        if self.copy_feedback.generation() != before {
            window.push_notification(Notification::success("Message copied to clipboard"), cx);
        }
    }

    /// `Esc`: close top-most open popup/overlay cleanly.
    pub fn dismiss_top_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_delete.is_some() {
            self.cancel_delete(window, cx);
        } else if self.row_menu.take().is_some() {
            // Reached only when the menu does not hold the focus itself.
            self.accounts_focus.focus(window, cx);
            cx.notify();
        } else if self.palette.open {
            self.close_command_palette(window, cx);
        } else if self.search_autocomplete.open {
            self.search_autocomplete.close();
            cx.notify();
        } else if self.import_modal.open {
            self.close_import_modal(window, cx);
        } else if self.leave_account_filter(window, cx) {
        } else if self.mailbox_picker_open {
            self.mailbox_picker_open = false;
            cx.notify();
        } else if self.active_tab == NavTab::Mailbox
            && self.compact_reader
            && f32::from(window.viewport_size().width) < 780.
            && self.compose.session.is_none()
        {
            self.compact_reader = false;
            self.focus_handle.focus(window, cx);
            cx.notify();
        } else if self.show_quick_add {
            self.show_quick_add = false;
            cx.notify();
        } else if self.active_tab == NavTab::Accounts && self.account_selection.len() > 0 {
            self.account_selection.clear();
            cx.notify();
        } else {
            self.close_compose(window, cx);
        }
    }

    /// `Esc` in a focused account filter: clears the text, then leaves the input.
    fn leave_account_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (input, rest) = match self.active_tab {
            NavTab::Accounts => (&self.account_filter_input, &self.accounts_focus),
            NavTab::Mailbox => (&self.mailbox_account_search_input, &self.focus_handle),
            _ => return false,
        };
        if !input.focus_handle(cx).is_focused(window) {
            return false;
        }
        if input.read(cx).value().is_empty() {
            rest.clone().focus(window, cx);
        } else {
            input
                .clone()
                .update(cx, |input, cx| input.set_value("", window, cx));
            if self.active_tab == NavTab::Accounts {
                self.sync_account_selection(cx);
            }
        }
        cx.notify();
        true
    }

    fn load_autocomplete_sources(
        &self,
        query: &str,
        cursor_byte: usize,
        account_id: Option<i64>,
    ) -> (
        Vec<outlook_store::ContactSuggestion>,
        Vec<outlook_store::ContactSuggestion>,
        Vec<String>,
        Vec<outlook_store::RecentSearch>,
    ) {
        let (role_opt, contact_prefix) = needed_contact_lookup(query, cursor_byte);
        let senders = match role_opt {
            Some(ContactRole::Sender) => self.backend.suggest_contacts(
                ContactRole::Sender,
                &contact_prefix,
                MAX_AUTOCOMPLETE_CONTACTS,
            ),
            _ => Vec::new(),
        };
        let recipients = match role_opt {
            Some(ContactRole::Recipient) => self.backend.suggest_contacts(
                ContactRole::Recipient,
                &contact_prefix,
                MAX_AUTOCOMPLETE_CONTACTS,
            ),
            _ => Vec::new(),
        };

        let ctx = outlook_core::extract_completion_context(query, cursor_byte);
        let folders = match &ctx.kind {
            outlook_core::CompletionKind::OperatorValue {
                operator,
                value_prefix,
            } if operator == "folder" => self.backend.suggest_folder_names(
                account_id,
                value_prefix,
                MAX_AUTOCOMPLETE_FOLDERS,
            ),
            _ => Vec::new(),
        };

        let recents = self
            .backend
            .list_recent_searches("", MAX_AUTOCOMPLETE_RECENTS);
        (senders, recipients, folders, recents)
    }
}

fn set_input_text_and_cursor(
    input: &Entity<InputState>,
    text: String,
    cursor_byte: usize,
    window: &mut Window,
    cx: &mut Context<OutlookAppView>,
) {
    let clamped = cursor_byte.min(text.len());
    let utf16_col = text[..clamped].encode_utf16().count() as u32;
    input.update(cx, |inp, cx| {
        inp.replace_all(text, window, cx);
        inp.set_cursor_position(Position::new(0, utf16_col), window, cx);
    });
}
