//! Deleting accounts removes their saved sign-ins, so it always asks first.

use gpui_kit::component::button::*;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::*;
use gpui_kit::*;

use crate::keybindings::{
    CheckCurrentAccount, CopyAllMessage, FocusSearchOrFilter, OpenReply, ToggleCommandPalette,
};
use crate::state::{NavTab, OutlookAppView};
use crate::ui;

/// The accounts the open dialog asks about.
pub struct PendingDelete {
    /// Fixed when the dialog opens, so confirming deletes exactly these.
    pub ids: Vec<i64>,
    /// Named in the question when there is only one account.
    pub email: Option<String>,
    focus: FocusHandle,
}

/// The title and the delete button of the dialog.
fn wording(count: usize, email: Option<&str>) -> (String, String) {
    match email {
        Some(email) => (format!("Delete {email}?"), "Delete account".to_owned()),
        None if count == 1 => (
            "Delete 1 account?".to_owned(),
            "Delete 1 account".to_owned(),
        ),
        None => (
            format!("Delete {count} accounts?"),
            format!("Delete {count} accounts"),
        ),
    }
}

fn warning(count: usize) -> String {
    let machine = if cfg!(target_os = "macos") {
        "Mac"
    } else {
        "PC"
    };
    if count == 1 {
        format!("Its saved sign-in is removed from this {machine}.")
    } else {
        format!("Their saved sign-ins are removed from this {machine}.")
    }
}

impl OutlookAppView {
    pub fn ask_delete_accounts(
        &mut self,
        ids: Vec<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if ids.is_empty() {
            return;
        }
        let email = match ids.as_slice() {
            [id] => self
                .accounts
                .iter()
                .find(|a| a.id == *id)
                .map(|a| a.email.clone()),
            _ => None,
        };
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        self.pending_delete = Some(PendingDelete { ids, email, focus });
        cx.notify();
    }

    pub fn cancel_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_delete.take().is_some() {
            self.focus_after_delete_dialog(window, cx);
        }
    }

    pub fn confirm_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_delete.take() else {
            return;
        };
        let count = pending.ids.len();
        self.backend.delete_accounts(&pending.ids);
        self.account_selection.clear();
        window.push_notification(
            Notification::warning(match &pending.email {
                Some(email) => format!("Deleted {email}"),
                None => format!("Deleted {count} accounts"),
            }),
            cx,
        );
        self.focus_after_delete_dialog(window, cx);
    }

    fn focus_after_delete_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_tab == NavTab::Accounts {
            self.accounts_focus.focus(window, cx);
        } else {
            self.focus_handle.focus(window, cx);
        }
        cx.notify();
    }
}

pub fn render_confirm_delete(
    top: Pixels,
    pending: &PendingDelete,
    window: &mut Window,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    // Nothing behind the dialog may keep the keyboard.
    if !pending.focus.contains_focused(window, cx) {
        pending.focus.focus(window, cx);
    }
    let count = pending.ids.len();
    let (title, delete_label) = wording(count, pending.email.as_deref());

    let card = ui::floating(cx)
        .w(px(420.))
        .max_w_full()
        .p_5()
        .gap_3()
        .child(div().text_base().font_semibold().child(title))
        .child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(warning(count)),
        )
        .child(
            div()
                .h_flex()
                .justify_end()
                .gap_2()
                .pt_1()
                .child(
                    Button::new("delete-cancel")
                        .secondary()
                        .small()
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.cancel_delete(window, cx);
                        })),
                )
                .child(
                    Button::new("delete-confirm")
                        .danger()
                        .small()
                        .label(delete_label)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.confirm_delete(window, cx);
                        })),
                ),
        )
        // The card holds the focus at first, so no button answers to Enter.
        .track_focus(&pending.focus)
        .focus_trap("delete-confirm-card", &pending.focus);

    let layer = div()
        .id("delete-confirm-backdrop")
        // The app shortcuts would act on what the dialog covers.
        .on_action(|_: &ToggleCommandPalette, _, _| {})
        .on_action(|_: &FocusSearchOrFilter, _, _| {})
        .on_action(|_: &CheckCurrentAccount, _, _| {})
        .on_action(|_: &CopyAllMessage, _, _| {})
        .on_action(|_: &OpenReply, _, _| {})
        .flex()
        .items_center()
        .justify_center()
        .p_4()
        .child(card);

    ui::modal_layer(top, layer).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{warning, wording};

    #[test]
    fn wording_names_one_account_and_counts_many() {
        assert_eq!(
            wording(1, Some("a@example.com")),
            (
                "Delete a@example.com?".to_owned(),
                "Delete account".to_owned()
            )
        );
        assert_eq!(wording(24, None).1, "Delete 24 accounts");
        assert!(warning(24).starts_with("Their saved sign-ins"));
    }
}
