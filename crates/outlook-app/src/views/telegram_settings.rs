//! "Telegram alerts" card of the settings screen.

use gpui_kit::component::button::*;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::*;
use gpui_kit::*;

use crate::bridge::{BackendHandle, TelegramStatus};
use crate::feedback::error_toast;
use crate::state::OutlookAppView;
use crate::ui;

const SETUP_STEPS: [&str; 4] = [
    "1. In Telegram, open @BotFather, send /newbot and copy the bot token.",
    "2. Open your new bot and press Start. To alert a group, add the bot to it and send /start there.",
    "3. Chat ID: in your browser open api.telegram.org/bot<token>/getUpdates and copy \"chat\":{\"id\": ...}. \
     Do this only for a bot no other program uses. Group IDs start with -.",
    "4. Paste both below, press Send test message, then switch alerts on.",
];

/// The two inputs of the card. The token input is cleared as soon as it is saved.
pub struct TelegramForm {
    token_input: Entity<InputState>,
    chat_input: Entity<InputState>,
    /// The stored chat ID the input was last filled from.
    synced_chat_id: String,
}

impl TelegramForm {
    pub fn new(
        backend: &BackendHandle,
        window: &mut Window,
        cx: &mut Context<OutlookAppView>,
    ) -> Self {
        let token_input = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("Paste the bot token")
        });
        let chat_input = cx
            .new(|cx| InputState::new(window, cx).placeholder("e.g. 123456789 or -1001234567890"));
        let chat_id = backend.telegram_status().chat_id;
        let mut form = Self {
            token_input,
            chat_input,
            synced_chat_id: String::new(),
        };
        form.sync_chat_id(&chat_id, window, cx);
        form
    }

    /// Shows a chat ID that changed behind the form's back (the group moved), so that
    /// the next save does not write the old one back.
    pub fn sync_chat_id(
        &mut self,
        stored: &str,
        window: &mut Window,
        cx: &mut Context<OutlookAppView>,
    ) {
        let shown = self.chat_input.read(cx).value();
        if follows_stored(&shown, &self.synced_chat_id, stored) {
            let value = stored.to_owned();
            self.chat_input
                .update(cx, |input, cx| input.set_value(value, window, cx));
        }
        self.synced_chat_id = stored.to_owned();
    }
}

/// Only a changed value replaces the input, and never what the user is editing.
fn follows_stored(shown: &str, synced: &str, stored: &str) -> bool {
    stored != synced && shown.trim() == synced
}

fn save(view: &mut OutlookAppView, window: &mut Window, cx: &mut Context<OutlookAppView>) -> bool {
    let stored = view.backend.telegram_status().chat_id;
    view.telegram.sync_chat_id(&stored, window, cx);
    let token = view.telegram.token_input.read(cx).value();
    let chat_id = view.telegram.chat_input.read(cx).value();
    match view.backend.save_telegram_credentials(&token, &chat_id) {
        Ok(()) => {
            view.telegram.synced_chat_id = chat_id.trim().to_owned();
            view.telegram
                .token_input
                .update(cx, |input, cx| input.set_value("", window, cx));
            cx.notify();
            true
        }
        Err(e) => {
            window.push_notification(error_toast(e), cx);
            false
        }
    }
}

fn report(result: Result<(), String>, window: &mut Window, cx: &mut Context<OutlookAppView>) {
    if let Err(e) = result {
        window.push_notification(error_toast(e), cx);
    }
    cx.notify();
}

fn status_badge(status: &TelegramStatus, cx: &App) -> Div {
    let p = ui::palette(cx);
    if status.token_rejected {
        ui::badge("Token refused", p.danger)
    } else if !status.configured() {
        ui::badge("Not set up", p.idle)
    } else if status.enabled {
        ui::badge("On", p.ok)
    } else {
        ui::badge("Off", p.idle)
    }
}

fn queue_notes(status: &TelegramStatus) -> Vec<String> {
    let counts = status.counts;
    let mut notes = Vec::new();
    if counts.unknown > 0 {
        notes.push(format!(
            "{} alert(s) may or may not have arrived. Check the chat; they are not sent again automatically.",
            counts.unknown
        ));
    }
    if counts.failed > 0 {
        notes.push(format!("{} alert(s) could not be sent.", counts.failed));
    }
    if counts.pending > 0 {
        notes.push(format!("{} alert(s) waiting to be sent.", counts.pending));
    }
    notes
}

pub fn telegram_card(view: &OutlookAppView, cx: &mut Context<OutlookAppView>) -> Div {
    let status = view.backend.telegram_status();
    let danger = cx.theme().danger;

    let mut intro = div()
        .v_flex()
        .gap_2()
        .child(
            div()
                .h_flex()
                .items_start()
                .justify_between()
                .gap_3()
                .child(div().flex_1().min_w_0().child(ui::note(
                    "Mail that matches a rule is announced by your own Telegram bot while this \
                     app is running. Telegram keeps a copy of every alert.",
                    cx,
                )))
                .child(status_badge(&status, cx)),
        )
        .child(
            SETUP_STEPS
                .iter()
                .fold(div().v_flex().gap_1(), |list, step| {
                    list.child(ui::note(*step, cx))
                }),
        );
    if status.token_rejected {
        intro = intro.child(
            div()
                .text_xs()
                .text_color(danger)
                .child("Telegram refused this token. Nothing is sent until you paste a new one."),
        );
    }

    let mut token_label = div()
        .h_flex()
        .items_center()
        .gap_2()
        .child(div().text_sm().font_medium().child("Bot token"));
    if status.has_token {
        token_label = token_label
            .child(ui::badge("Configured", ui::palette(cx).ok))
            .child(div().flex_1())
            .child(
                Button::new("tg-remove")
                    .small()
                    .ghost()
                    .label("Remove token")
                    .on_click(cx.listener(|this, _, window, cx| {
                        let result = this.backend.remove_telegram_token();
                        report(result, window, cx);
                    })),
            );
    }

    let credentials = div()
        .v_flex()
        .gap_2()
        .child(token_label)
        .child(Input::new(&view.telegram.token_input).bg(ui::field_fill(cx)))
        .child(div().text_sm().font_medium().child("Chat ID"))
        .child(Input::new(&view.telegram.chat_input).bg(ui::field_fill(cx)))
        .child(
            div()
                .h_flex()
                .flex_wrap()
                .gap_2()
                .child(
                    Button::new("tg-save")
                        .small()
                        .primary()
                        .label("Save")
                        .on_click(cx.listener(|this, _, window, cx| {
                            if save(this, window, cx) {
                                window.push_notification(
                                    Notification::success("Telegram settings saved"),
                                    cx,
                                );
                            }
                        })),
                )
                .child(
                    Button::new("tg-test")
                        .small()
                        .secondary()
                        .label("Send test message")
                        .on_click(cx.listener(|this, _, window, cx| {
                            if save(this, window, cx) {
                                let result = this.backend.send_telegram_test();
                                report(result, window, cx);
                            }
                        })),
                ),
        );

    let enabled = Switch::new("tg-enabled")
        .checked(status.enabled)
        .on_click(cx.listener(|this, checked: &bool, window, cx| {
            let result = this.backend.set_telegram_enabled(*checked);
            report(result, window, cx);
        }));
    let excerpt = Switch::new("tg-excerpt")
        .checked(status.include_excerpt)
        .on_click(cx.listener(|this, checked: &bool, window, cx| {
            let result = this.backend.set_telegram_excerpt(*checked);
            report(result, window, cx);
        }));

    let mut rows = vec![
        intro.into_any_element(),
        credentials.into_any_element(),
        ui::setting_row(
            "Send rule alerts to Telegram",
            "Matches are only recorded while this is on.",
            enabled,
            cx,
        ),
        ui::setting_row(
            "Include an excerpt of the mail (up to 300 characters)",
            "Telegram will keep that text. Recognized verification codes are masked. \
             Sender and subject are always included.",
            excerpt,
            cx,
        ),
    ];
    let notes = queue_notes(&status);
    if !notes.is_empty() {
        let list = notes
            .into_iter()
            .fold(div().v_flex().gap_1(), |list, text| {
                list.child(ui::note(text, cx))
            });
        rows.push(list.into_any_element());
    }
    ui::section("Telegram alerts", rows, cx)
}

#[cfg(test)]
mod tests {
    use super::follows_stored;

    #[test]
    fn a_moved_group_updates_an_untouched_input_only() {
        assert!(follows_stored("42", "42", "-1009"));
        assert!(!follows_stored("55", "42", "-1009"));
        assert!(!follows_stored("55", "42", "42"));
    }
}
