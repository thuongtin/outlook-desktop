//! The reply panel: which draft is open, when it is saved and what each button does.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::*;
use gpui_kit::*;
use outlook_core::{
    Account, OutgoingState, ProtocolKind, ReplyMode, SendCapability, THUNDERBIRD_CLIENT_ID,
    send_capability,
};
use outlook_store::{DraftContent, OutgoingMessage};

use crate::bridge::{LoginClient, LoginOptions};
use crate::bridge_send::SendAction;
use crate::feedback::error_toast;
use crate::state::{NavTab, OutlookAppView};

const AUTOSAVE_DELAY: Duration = Duration::from_millis(400);
const SAVE_FAILED: &str = "Could not save the draft.";
const TEXT_KEPT: &str = "Could not save the draft. Your text is kept while the app stays open.";
const CHANGED_ELSEWHERE: &str =
    "This draft was changed in another window. Sending again uses the text shown here.";

/// The inline confirmation row currently shown, if any.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposeConfirm {
    Discard,
    SendAgain,
    /// The account was added with a client id this app does not know.
    SignInClient(Option<ProtocolKind>),
}

pub struct ComposeSession {
    pub message_id: i64,
    pub row: OutgoingMessage,
    pub input: Entity<TextareaState>,
    pub quote_expanded: bool,
    pub confirm: Option<ComposeConfirm>,
    /// A send or status check is running for this draft.
    pub busy: bool,
    pub notice: Option<String>,
    dirty: bool,
    save_generation: u64,
    _subscription: Subscription,
}

impl ComposeSession {
    /// After the stored row was reloaded: the next send must save the text on screen first.
    fn keep_visible_text(&mut self, cx: &App) {
        let visible = self.input.read(cx).value();
        if differs_from_screen(self.row.state, &self.row.content.body_text, &visible) {
            self.dirty = true;
            self.notice = Some(CHANGED_ELSEWHERE.to_owned());
        }
    }

    pub fn body_is_blank(&self, cx: &App) -> bool {
        self.input.read(cx).value().trim().is_empty()
    }
}

#[derive(Default)]
pub struct ComposeState {
    pub session: Option<ComposeSession>,
    /// Drafts being prepared, with the latest mode asked for each message.
    preparing: HashMap<i64, ReplyMode>,
    /// Text of drafts that were left while the store refused to save them.
    unsaved: HashMap<i64, String>,
    /// Accounts signed in again since their last send attempt.
    pub signed_in: HashSet<i64>,
    /// Messages whose draft the user closed; it stays closed until Reply.
    dismissed: HashSet<i64>,
    visible: Option<i64>,
}

impl ComposeState {
    /// Records the mode asked for. Returns `true` if a preparation must be started.
    fn request(&mut self, message_id: i64, mode: ReplyMode) -> bool {
        self.preparing.insert(message_id, mode).is_none()
    }
}

/// Whether an editable stored reply no longer holds the text the user is looking at.
fn differs_from_screen(state: OutgoingState, stored: &str, visible: &str) -> bool {
    state.is_editable() && stored != visible
}

fn outcome_message(state: OutgoingState) -> &'static str {
    match state {
        OutgoingState::Sent => "Accepted by Microsoft",
        OutgoingState::Failed => "The reply was not sent. Open the message to see why.",
        OutgoingState::Unknown => "The reply may or may not have been sent. Open the message.",
        OutgoingState::Sending => "The reply is still being sent.",
        OutgoingState::Draft => "The reply is still a draft.",
    }
}

impl OutlookAppView {
    pub fn compose_account(&self) -> Option<&Account> {
        let row = &self.compose.session.as_ref()?.row;
        self.accounts.iter().find(|a| a.id == row.account_id)
    }

    pub fn compose_capability(&self) -> SendCapability {
        self.compose_account()
            .map_or(SendCapability::Unknown, |account| {
                send_capability(account.protocol, &account.granted_scope)
            })
    }

    /// Follows the message on screen: saves the draft being left and reopens the
    /// unsent one of the message being shown.
    pub fn sync_compose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let visible = (self.active_tab == NavTab::Mailbox)
            .then_some(self.selected_message_id)
            .flatten();
        if visible == self.compose.visible {
            return;
        }
        self.compose.visible = visible;
        if self
            .compose
            .session
            .as_ref()
            .is_some_and(|s| Some(s.message_id) != visible)
        {
            self.drop_compose(window, cx);
        }
        if let Some(message_id) = visible
            && self.compose.session.is_none()
            && !self.compose.dismissed.contains(&message_id)
            && let Some(row) = self.backend.replies().unsent_for(message_id)
        {
            self.open_compose(message_id, row, window, cx);
        }
    }

    fn open_compose(
        &mut self,
        message_id: i64,
        row: OutgoingMessage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let read_only = !row.state.is_editable();
        let unsaved = self
            .compose
            .unsaved
            .remove(&message_id)
            .filter(|_| !read_only);
        let dirty = unsaved.is_some();
        let notice = dirty.then(|| SAVE_FAILED.to_owned());
        let body = unsaved.unwrap_or_else(|| row.content.body_text.clone());
        let input = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx)
                .rows(8)
                .soft_wrap(true)
                .placeholder("Write your reply...");
            state.set_value(body, window, cx);
            state.set_readonly(read_only, cx);
            state
        });
        let subscription = cx.subscribe_in(
            &input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => this.schedule_autosave(window, cx),
                InputEvent::PressEnter {
                    secondary: true, ..
                } => this.send_reply(cx),
                _ => {}
            },
        );
        self.compose.session = Some(ComposeSession {
            message_id,
            row,
            input,
            quote_expanded: false,
            confirm: None,
            busy: false,
            notice,
            dirty,
            save_generation: 0,
            _subscription: subscription,
        });
        cx.notify();
    }

    fn drop_compose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let saved = self.save_compose(cx);
        if let Some(session) = self.compose.session.take() {
            if !saved {
                let text = session.input.read(cx).value().to_string();
                self.compose.unsaved.insert(session.message_id, text);
                window.push_notification(Notification::warning(TEXT_KEPT), cx);
            }
            if session.input.focus_handle(cx).is_focused(window) {
                self.focus_handle.focus(window, cx);
            }
        }
        cx.notify();
    }

    fn focus_compose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = &self.compose.session
            && self.active_tab == NavTab::Mailbox
            && self.selected_message_id == Some(session.message_id)
        {
            // Only an explicit reply reveals the reader. Merely selecting a
            // message with a saved draft must leave the compact list visible.
            self.compact_reader = true;
            self.mailbox_picker_open = false;
            if self.selected_detail.is_none() {
                self.selected_detail = self.backend.get_message_detail(session.message_id);
            }
            session
                .input
                .update(cx, |input, cx| input.focus(window, cx));
        }
    }

    fn schedule_autosave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.compose.session.as_mut() else {
            return;
        };
        session.dirty = true;
        session.save_generation += 1;
        let generation = session.save_generation;
        let id = session.row.id;
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(AUTOSAVE_DELAY).await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.autosave(id, generation, window, cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn autosave(&mut self, id: i64, generation: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &self.compose.session else {
            return;
        };
        if session.row.id != id || session.save_generation != generation {
            return;
        }
        // Text still being composed by an input method is not the user's text yet.
        if session.input.read(cx).is_composing() {
            self.schedule_autosave(window, cx);
            return;
        }
        self.save_compose(cx);
        cx.notify();
    }

    /// Writes what is on screen to the store. Returns `false` if it could not.
    pub fn save_compose(&mut self, cx: &mut Context<Self>) -> bool {
        let replies = self.backend.replies();
        let Some(session) = self.compose.session.as_mut() else {
            return true;
        };
        if !session.dirty || !session.row.state.is_editable() {
            return true;
        }
        let content = DraftContent {
            body_text: session.input.read(cx).value().to_string(),
            ..session.row.content.clone()
        };
        match replies.save(session.row.id, session.row.revision, &content) {
            Some(revision) => {
                session.row.revision = revision;
                session.row.content = content;
                session.dirty = false;
                session.notice = None;
                true
            }
            None => {
                // Another window may have saved this draft: take its revision, keep our text.
                let newer = replies
                    .get(session.row.id)
                    .filter(|row| row.revision != session.row.revision && row.state.is_editable());
                session.notice = Some(match newer {
                    Some(row) => {
                        session.row = row;
                        CHANGED_ELSEWHERE.to_owned()
                    }
                    None => SAVE_FAILED.to_owned(),
                });
                false
            }
        }
    }

    /// Reply and Reply all: opens the draft of the selected message.
    pub fn start_reply(&mut self, mode: ReplyMode, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_tab != NavTab::Mailbox || self.palette.open || self.import_modal.open {
            return;
        }
        let Some(message_id) = self.selected_message_id else {
            return;
        };
        self.sync_compose(window, cx);
        self.compose.dismissed.remove(&message_id);
        let replies = self.backend.replies();
        if let Some(session) = &self.compose.session
            && session.row.state != OutgoingState::Sent
        {
            let id = session.row.id;
            if session.row.state.is_editable()
                && session.row.content.mode != mode
                && self.save_compose(cx)
            {
                match self.backend.replies().set_mode(id, mode) {
                    Ok(row) => {
                        if let Some(session) = self.compose.session.as_mut() {
                            session.row = row;
                            session.keep_visible_text(cx);
                        }
                    }
                    Err(err) => window.push_notification(Notification::warning(err), cx),
                }
            }
            self.focus_compose(window, cx);
            cx.notify();
            return;
        }
        self.compose.session = None;
        if let Some(row) = replies.unsent_for(message_id)
            && row.content.mode == mode
        {
            self.open_compose(message_id, row, window, cx);
            self.focus_compose(window, cx);
        } else if self.compose.request(message_id, mode) {
            self.backend.prepare_reply(message_id, mode);
            cx.notify();
        }
    }

    /// Cmd/Ctrl+Shift+R: an open draft keeps its mode.
    pub fn reply_shortcut(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = self
            .compose
            .session
            .as_ref()
            .filter(|s| s.row.state != OutgoingState::Sent)
            .map_or(ReplyMode::Reply, |s| s.row.content.mode);
        self.start_reply(mode, window, cx);
    }

    pub fn on_reply_prepared(
        &mut self,
        message_id: i64,
        result: Result<i64, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let wanted = self.compose.preparing.remove(&message_id);
        match result {
            Ok(id) => {
                if self.compose.visible == Some(message_id)
                    && self.compose.session.is_none()
                    && let Some(mut row) = self.backend.replies().get(id)
                {
                    // Reply and Reply all may have been switched while preparing.
                    if let Some(mode) = wanted
                        && row.state.is_editable()
                        && row.content.mode != mode
                    {
                        match self.backend.replies().set_mode(id, mode) {
                            Ok(changed) => row = changed,
                            Err(err) => {
                                window.push_notification(Notification::warning(err), cx);
                                return;
                            }
                        }
                    }
                    self.open_compose(message_id, row, window, cx);
                    self.focus_compose(window, cx);
                }
            }
            Err(err) => window.push_notification(error_toast(err), cx),
        }
        cx.notify();
    }

    pub fn send_reply(&mut self, cx: &mut Context<Self>) {
        self.run_reply(SendAction::Send, cx);
    }

    pub fn run_reply(&mut self, action: SendAction, cx: &mut Context<Self>) {
        if !self.backend.replies().can_send() {
            return;
        }
        let Some(session) = &self.compose.session else {
            return;
        };
        if session.busy {
            return;
        }
        if action == SendAction::Send
            && (!session.row.state.is_editable()
                || session.input.read(cx).is_composing()
                || session.body_is_blank(cx)
                // What gets sent is the stored revision, so it must be the text on screen.
                || !self.save_compose(cx))
        {
            return;
        }
        let Some(session) = self.compose.session.as_mut() else {
            return;
        };
        session.busy = true;
        session.confirm = None;
        session.notice = None;
        if action != SendAction::CheckStatus {
            session.row.state = OutgoingState::Sending;
        }
        session
            .input
            .update(cx, |input, cx| input.set_readonly(true, cx));
        self.compose.signed_in.remove(&session.row.account_id);
        self.backend
            .run_reply(action, session.row.id, session.row.revision);
        cx.notify();
    }

    pub fn on_reply_finished(
        &mut self,
        outgoing_id: i64,
        result: Result<OutgoingState, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let row = self.backend.replies().get(outgoing_id);
        let open = self
            .compose
            .session
            .as_mut()
            .filter(|s| s.row.id == outgoing_id);
        match (open, row) {
            (Some(session), Some(row)) => {
                session.busy = false;
                let read_only = !row.state.is_editable();
                session.row = row;
                session
                    .input
                    .update(cx, |input, cx| input.set_readonly(read_only, cx));
                match result {
                    Ok(OutgoingState::Sent) => {
                        window.push_notification(Notification::success("Accepted by Microsoft"), cx)
                    }
                    Ok(_) => {}
                    Err(err) => session.notice = Some(err),
                }
                session.keep_visible_text(cx);
            }
            _ => {
                let note = match result {
                    Ok(OutgoingState::Sent) => {
                        Notification::success(outcome_message(OutgoingState::Sent))
                    }
                    Ok(state) => error_toast(outcome_message(state)),
                    Err(err) => error_toast(err),
                };
                window.push_notification(note, cx);
            }
        }
        cx.notify();
    }

    /// `Esc`: hides the panel and keeps the draft. Returns `false` if none was open.
    pub fn close_compose(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(session) = &self.compose.session else {
            return false;
        };
        self.compose.dismissed.insert(session.message_id);
        self.drop_compose(window, cx);
        self.focus_handle.focus(window, cx);
        true
    }

    pub fn set_compose_confirm(&mut self, confirm: Option<ComposeConfirm>, cx: &mut Context<Self>) {
        if let Some(session) = self.compose.session.as_mut() {
            session.confirm = confirm;
            cx.notify();
        }
    }

    pub fn toggle_compose_quote(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = self.compose.session.as_mut() {
            session.quote_expanded = !session.quote_expanded;
            cx.notify();
        }
    }

    pub fn discard_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &self.compose.session else {
            return;
        };
        if !self.backend.replies().discard(session.row.id) {
            window.push_notification(Notification::warning("Could not discard the draft."), cx);
            return;
        }
        self.compose.session = None;
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    pub fn mark_reply_sent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let replies = self.backend.replies();
        let Some(session) = self.compose.session.as_mut() else {
            return;
        };
        if replies.mark_sent(session.row.id)
            && let Some(row) = replies.get(session.row.id)
        {
            session.row = row;
        } else {
            window.push_notification(Notification::warning("Could not update the reply."), cx);
        }
        cx.notify();
    }

    /// Selects the Sent folder of the account the reply belongs to.
    pub fn open_sent_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(account_id) = self.compose.session.as_ref().map(|s| s.row.account_id) else {
            return;
        };
        let sent = self
            .backend
            .list_folders(account_id)
            .into_iter()
            .find(|f| matches!(f.well_known_role.as_deref(), Some("sent" | "sentitems")));
        let Some(folder) = sent else {
            window.push_notification(
                Notification::warning("The Sent folder has not been loaded. Check it in Outlook."),
                cx,
            );
            return;
        };
        self.select_mailbox_scope(Some(account_id), cx);
        self.selected_folder_id = Some(folder.id);
        self.selected_message_id = None;
        self.selected_detail = None;
        self.refresh_mailbox_data();
        self.backend.trigger_sync_folder(account_id, folder.id);
        cx.notify();
    }

    /// The "Sign in again" and "Sign in with Graph" buttons.
    pub fn sign_in_for_reply(
        &mut self,
        protocol: Option<ProtocolKind>,
        client: Option<LoginClient>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(account) = self.compose_account() else {
            return;
        };
        let account_id = account.id;
        let unknown_client =
            !account.client_id.is_empty() && account.client_id != THUNDERBIRD_CLIENT_ID;
        if self.backend.replies().is_offline() {
            window.push_notification(Notification::warning("Demo mode: sign-in disabled"), cx);
            return;
        }
        let client = match client {
            Some(client) => client,
            None if unknown_client => {
                self.set_compose_confirm(Some(ComposeConfirm::SignInClient(protocol)), cx);
                return;
            }
            None => LoginClient::Stored,
        };
        self.set_compose_confirm(None, cx);
        self.save_compose(cx);
        self.backend
            .start_browser_login_with(account_id, LoginOptions { client, protocol });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn the_last_mode_asked_while_preparing_wins() {
        let mut state = ComposeState::default();
        assert!(state.request(1, ReplyMode::ReplyAll));
        assert!(!state.request(1, ReplyMode::Reply));
        assert_eq!(state.preparing.remove(&1), Some(ReplyMode::Reply));
    }

    #[::core::prelude::v1::test]
    fn an_editable_reply_reloaded_with_other_text_differs_from_the_screen() {
        use OutgoingState::{Draft, Sent};
        assert!(differs_from_screen(Draft, "theirs", "mine"));
        assert!(!differs_from_screen(Draft, "mine", "mine"));
        assert!(!differs_from_screen(Sent, "theirs", "mine"));
    }
}
