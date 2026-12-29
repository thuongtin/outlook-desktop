//! The reply panel docked under the message being read.

use gpui_kit::component::button::*;
use gpui_kit::component::input::Textarea;
use gpui_kit::component::*;
use gpui_kit::*;
use outlook_core::{
    EmailAddress, OutgoingState, ProtocolKind, ReplyMode, SendCapability, SendFailure,
};

use crate::bridge::LoginClient;
use crate::bridge_send::SendAction;
use crate::compose_state::{ComposeConfirm, ComposeSession};
use crate::keybindings::{CTX_COMPOSE, CloseCompose, primary_mod_label};
use crate::state::OutlookAppView;
use crate::ui;
use crate::views::selectable_text::selectable_plain;

const SECOND_INSTANCE: &str = "Another window is already running background tasks";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Info,
    Success,
    Warning,
}

struct Status {
    tone: Tone,
    text: String,
}

fn status(tone: Tone, text: impl Into<String>) -> Status {
    Status {
        tone,
        text: text.into(),
    }
}

fn is_permission_error(code: &str) -> bool {
    code == SendFailure::MissingPermission.code() || code == SendFailure::Unauthorized.code()
}

fn failure_text(code: &str) -> String {
    match code {
        _ if is_permission_error(code) => "Sign in again to send mail".into(),
        _ if code == SendFailure::SmtpDisabled.code() => "Sign in with Graph to send".into(),
        "rate_limited" => "Not sent: Microsoft asked to slow down. Try again later.".into(),
        _ => format!("Not sent ({code}). Your draft is kept."),
    }
}

/// The line that tells the user where this reply stands.
fn status_line(
    view: &OutlookAppView,
    session: &ComposeSession,
    capability: SendCapability,
) -> Option<Status> {
    let row = &session.row;
    let signed_in = view.compose.signed_in.contains(&row.account_id);
    let code = row.error_code.as_deref().unwrap_or("unknown");
    Some(match row.state {
        OutgoingState::Sending => status(Tone::Info, "Sending..."),
        OutgoingState::Sent => status(Tone::Success, "Accepted by Microsoft"),
        OutgoingState::Unknown => status(
            Tone::Warning,
            "Microsoft did not confirm this reply. It may already have been sent: check before \
             sending again.",
        ),
        OutgoingState::Failed | OutgoingState::Draft
            if signed_in && (row.state == OutgoingState::Draft || is_permission_error(code)) =>
        {
            status(Tone::Success, "Signed in. Press Send to try again.")
        }
        OutgoingState::Failed => status(Tone::Warning, failure_text(code)),
        OutgoingState::Draft if capability == SendCapability::Missing => {
            status(Tone::Warning, "Sign in again to send mail")
        }
        OutgoingState::Draft => return None,
    })
}

fn addresses(list: &[EmailAddress]) -> String {
    list.iter()
        .map(|a| {
            if a.name.is_empty() {
                a.address.clone()
            } else {
                format!("{} <{}>", a.name, a.address)
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn field(label: &'static str, id: String, value: String, muted: Hsla) -> Div {
    div()
        .h_flex()
        .items_start()
        .gap_2()
        .min_w_0()
        .text_xs()
        .child(
            div()
                .w(px(52.))
                .flex_shrink_0()
                .text_color(muted)
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(selectable_plain(SharedString::from(id), value)),
        )
}

fn confirm_row(
    question: &str,
    buttons: Vec<Button>,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    let theme = cx.theme();
    div()
        .h_flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .px_3()
        .py_2()
        .rounded_md()
        .bg(theme.secondary)
        .border_1()
        .border_color(theme.border)
        .child(
            div()
                .flex_1()
                .min_w(px(200.))
                .text_xs()
                .child(question.to_owned()),
        )
        .children(buttons)
        .into_any_element()
}

fn cancel_button(cx: &mut Context<OutlookAppView>) -> Button {
    Button::new("btn-reply-cancel")
        .small()
        .secondary()
        .label("Cancel")
        .on_click(cx.listener(|this, _, _, cx| this.set_compose_confirm(None, cx)))
}

fn client_button(
    id: &'static str,
    label: &'static str,
    (protocol, client): (Option<ProtocolKind>, LoginClient),
    cx: &mut Context<OutlookAppView>,
) -> Button {
    Button::new(id)
        .small()
        .label(label)
        .on_click(cx.listener(move |this, _, window, cx| {
            this.sign_in_for_reply(protocol, Some(client), window, cx);
        }))
}

fn confirmation(confirm: ComposeConfirm, cx: &mut Context<OutlookAppView>) -> AnyElement {
    match confirm {
        ComposeConfirm::Discard => {
            let buttons = vec![
                Button::new("btn-reply-discard-yes")
                    .small()
                    .danger()
                    .label("Discard")
                    .on_click(cx.listener(|this, _, window, cx| this.discard_reply(window, cx))),
                cancel_button(cx),
            ];
            confirm_row("Discard this draft? This cannot be undone.", buttons, cx)
        }
        ComposeConfirm::SendAgain => {
            let buttons = vec![
                Button::new("btn-reply-send-again-yes")
                    .small()
                    .primary()
                    .label("Send again")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.run_reply(SendAction::SendAgain, cx);
                    })),
                cancel_button(cx),
            ];
            confirm_row(
                "The recipient may get this reply twice. Send it again?",
                buttons,
                cx,
            )
        }
        ComposeConfirm::SignInClient(protocol) => {
            let buttons = vec![
                client_button(
                    "btn-reply-client-default",
                    "Use default app sign-in",
                    (protocol, LoginClient::Default),
                    cx,
                )
                .primary(),
                client_button(
                    "btn-reply-client-keep",
                    "Keep current client",
                    (protocol, LoginClient::Stored),
                    cx,
                )
                .secondary(),
                cancel_button(cx),
            ];
            confirm_row(
                "This account uses another app's client id. Recommended: the default app sign-in.",
                buttons,
                cx,
            )
        }
    }
}

/// Buttons that depend on where the reply stands.
fn actions(
    view: &OutlookAppView,
    session: &ComposeSession,
    capability: SendCapability,
    cx: &mut Context<OutlookAppView>,
) -> Vec<Button> {
    let row = &session.row;
    let can_send = view.backend.replies().can_send();
    let protocol = view
        .compose_account()
        .map_or(ProtocolKind::Graph, |a| a.protocol);
    let code = row.error_code.as_deref().unwrap_or_default();
    let signed_in = view.compose.signed_in.contains(&row.account_id);
    let mut buttons = Vec::new();

    match row.state {
        OutgoingState::Draft | OutgoingState::Failed | OutgoingState::Sending => {
            let blocked = !can_send
                || session.busy
                || !row.state.is_editable()
                || capability == SendCapability::Missing
                || session.body_is_blank(cx);
            buttons.push(
                Button::new("btn-reply-send")
                    .small()
                    .primary()
                    .label("Send")
                    .tooltip(primary_mod_label("Enter"))
                    .disabled(blocked)
                    .on_click(cx.listener(|this, _, _, cx| this.send_reply(cx))),
            );
            let failed = row.state == OutgoingState::Failed;
            if failed && code == SendFailure::SmtpDisabled.code() && !signed_in {
                buttons.push(
                    Button::new("btn-reply-sign-in-graph")
                        .small()
                        .secondary()
                        .label("Sign in with Graph to send")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.sign_in_for_reply(Some(ProtocolKind::Graph), None, window, cx);
                        })),
                );
            } else if !signed_in
                && (capability == SendCapability::Missing || (failed && is_permission_error(code)))
            {
                buttons.push(
                    Button::new("btn-reply-sign-in")
                        .small()
                        .secondary()
                        .label("Sign in again")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.sign_in_for_reply(None, None, window, cx);
                        })),
                );
            }
        }
        OutgoingState::Unknown if protocol == ProtocolKind::Imap => {
            buttons.push(
                Button::new("btn-reply-open-sent")
                    .small()
                    .secondary()
                    .label("Open Sent folder")
                    .on_click(cx.listener(|this, _, window, cx| this.open_sent_folder(window, cx))),
            );
            buttons.push(
                Button::new("btn-reply-mark-sent")
                    .small()
                    .secondary()
                    .label("Mark as sent")
                    .disabled(!can_send || session.busy)
                    .on_click(cx.listener(|this, _, window, cx| this.mark_reply_sent(window, cx))),
            );
            buttons.push(send_again_button(!can_send || session.busy, cx));
        }
        OutgoingState::Unknown => {
            buttons.push(
                Button::new("btn-reply-check")
                    .small()
                    .primary()
                    .label("Check status")
                    .disabled(!can_send || session.busy)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.run_reply(SendAction::CheckStatus, cx);
                    })),
            );
            buttons.push(send_again_button(!can_send || session.busy, cx));
        }
        OutgoingState::Sent => {}
    }

    if row.state != OutgoingState::Sending && row.state != OutgoingState::Sent {
        buttons.push(
            Button::new("btn-reply-discard")
                .small()
                .ghost()
                .label("Discard draft")
                .disabled(session.busy)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_compose_confirm(Some(ComposeConfirm::Discard), cx);
                })),
        );
    }
    buttons
}

fn send_again_button(disabled: bool, cx: &mut Context<OutlookAppView>) -> Button {
    Button::new("btn-reply-send-again")
        .small()
        .secondary()
        .label("Send again")
        .disabled(disabled)
        .on_click(cx.listener(|this, _, _, cx| {
            this.set_compose_confirm(Some(ComposeConfirm::SendAgain), cx);
        }))
}

/// Height of the reply box: shorter in a short window so that the message
/// header stays visible above the panel and nothing is cut off below it.
fn editor_height(window_height: Pixels) -> Pixels {
    px((f32::from(window_height) * 0.2).clamp(72., 150.))
}

pub fn render_compose(
    view: &OutlookAppView,
    window_height: Pixels,
    cx: &mut Context<OutlookAppView>,
) -> Option<AnyElement> {
    let session = view.compose.session.as_ref()?;
    let row = &session.row;
    let capability = view.compose_capability();
    let theme = cx.theme();
    let (border, muted, secondary) = (theme.border, theme.muted_foreground, theme.secondary);
    let p = ui::palette(cx);
    let (success, warning) = (p.ok.text, p.warn.text);
    let from = view
        .compose_account()
        .map_or_else(String::new, |a| a.email.clone());
    let title = match row.content.mode {
        ReplyMode::Reply => "Reply",
        ReplyMode::ReplyAll => "Reply all",
    };

    let mut header = div()
        .v_flex()
        .gap_0p5()
        .child(field(
            "From",
            format!("compose-from-{}", row.id),
            from,
            muted,
        ))
        .child(field(
            "To",
            format!("compose-to-{}", row.id),
            addresses(&row.content.to),
            muted,
        ));
    if !row.content.cc.is_empty() {
        header = header.child(field(
            "Cc",
            format!("compose-cc-{}", row.id),
            addresses(&row.content.cc),
            muted,
        ));
    }
    header = header.child(field(
        "Subject",
        format!("compose-subject-{}", row.id),
        row.content.subject.clone(),
        muted,
    ));

    let title_row = div()
        .h_flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .px(px(28.))
        .pt_3()
        .child(div().text_sm().font_semibold().child(title))
        .child(
            Button::new("btn-reply-close")
                .small()
                .ghost()
                .label("Close")
                .tooltip("Esc keeps the draft")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.close_compose(window, cx);
                })),
        );
    // The fields and the quote give up height first; the reply box never does,
    // so a short window cannot push it under the action row.
    let fields = div()
        .id("compose-fields")
        .min_h(px(36.))
        .overflow_y_scroll()
        .px(px(28.))
        .child(header);
    let editor = div()
        .debug_selector(|| "reply-editor".into())
        .flex_shrink_0()
        .px(px(28.))
        .child(
            Textarea::new(&session.input)
                .readonly(!row.state.is_editable() || session.busy)
                .aria_label("Reply text")
                .bg(crate::ui::field_fill(cx))
                .h(editor_height(window_height)),
        );
    let quote = session.quote_expanded.then(|| {
        div()
            .id("compose-quote")
            .min_h(px(40.))
            .overflow_y_scroll()
            .mx(px(28.))
            .p_3()
            .rounded_md()
            .bg(secondary)
            .text_xs()
            .text_color(muted)
            .child(selectable_plain(
                SharedString::from(format!("compose-quote-{}", row.id)),
                row.quoted_text.clone(),
            ))
    });

    // Status and actions stay in view; only the message fields scroll in a short window.
    let mut footer = div().v_flex().flex_shrink_0().px(px(28.)).pb_3().gap_2();
    let mut lines = Vec::new();
    if !view.backend.replies().can_send() {
        lines.push(status(Tone::Warning, SECOND_INSTANCE));
    }
    lines.extend(status_line(view, session, capability));
    if let Some(notice) = &session.notice {
        lines.push(status(Tone::Warning, notice.clone()));
    }
    for (index, line) in lines.into_iter().enumerate() {
        let color: Hsla = match line.tone {
            Tone::Info => muted,
            Tone::Success => ui::color(success),
            Tone::Warning => ui::color(warning),
        };
        footer = footer.child(div().text_xs().font_semibold().text_color(color).child(
            selectable_plain(
                SharedString::from(format!("compose-status-{}-{index}", row.id)),
                line.text,
            ),
        ));
    }

    if let Some(confirm) = session.confirm {
        footer = footer.child(confirmation(confirm, cx));
    } else {
        let mut buttons = actions(view, session, capability, cx);
        // Shares the action row: a row of its own costs height the short
        // window does not have.
        buttons.push(
            Button::new("btn-reply-quote")
                .small()
                .ghost()
                .label(if session.quote_expanded {
                    "Hide quoted text"
                } else {
                    "Show quoted text"
                })
                .on_click(cx.listener(|this, _, _, cx| this.toggle_compose_quote(cx))),
        );
        let hint = format!(
            "{} to send · Esc keeps the draft",
            primary_mod_label("Enter")
        );
        footer = footer.child(
            div()
                .h_flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .children(buttons)
                .child(div().flex_1())
                .child(ui::note(hint, cx)),
        );
    }

    Some(
        div()
            .id("compose-panel")
            .v_flex()
            .key_context(CTX_COMPOSE)
            .on_action(cx.listener(|this, _: &CloseCompose, window, cx| {
                this.close_compose(window, cx);
            }))
            .w_full()
            .flex_shrink_0()
            .gap_2()
            .max_h(relative(if session.quote_expanded { 0.8 } else { 0.65 }))
            .border_t_1()
            .border_color(border)
            .child(title_row)
            .child(fields)
            .child(editor)
            .children(quote)
            .child(footer)
            .into_any_element(),
    )
}
