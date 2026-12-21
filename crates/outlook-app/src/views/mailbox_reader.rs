use gpui_kit::component::button::*;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::text::TextView;
use gpui_kit::component::*;
use gpui_kit::*;

use crate::state::{BodyViewMode, OutlookAppView};
use crate::views::format_relative_ts;

pub fn render_message_reader(
    view: &OutlookAppView,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    let theme = cx.theme();
    let border = theme.border;
    let muted = theme.muted_foreground;
    let secondary = theme.secondary;
    let accent_blue = rgb(0x0A66C2);
    let avatar_bg: Hsla = hsla(210. / 360., 0.90, 0.40, 0.12);

    let Some(detail) = view
        .selected_detail
        .as_ref()
        .filter(|d| Some(d.summary.id) == view.selected_message_id)
    else {
        let selected_summary = view
            .selected_message_id
            .and_then(|mid| view.messages.iter().find(|m| m.id == mid));
        return if let Some(m) = selected_summary {
            div()
                .size_full()
                .overflow_y_scrollbar()
                .child(
                    div()
                        .v_flex()
                        .w_full()
                        .min_w_0()
                        .p_6()
                        .gap_3()
                        .child(div().text_lg().font_semibold().child(m.subject.clone()))
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .truncate()
                                .child(format!("From: {} <{}>", m.sender_name, m.sender_email)),
                        )
                        .child(div().text_sm().child(m.snippet.clone())),
                )
                .into_any_element()
        } else {
            div()
                .v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_2()
                .child(
                    Icon::empty()
                        .path("icons/mail.svg")
                        .size_8()
                        .text_color(muted),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(muted)
                        .child("Select a message to read its contents."),
                )
                .into_any_element()
        };
    };

    let msg_id = detail.summary.id;
    let mode_idx = match view.body_view_mode {
        BodyViewMode::Rich => 0,
        BodyViewMode::Plain => 1,
        BodyViewMode::Headers => 2,
    };

    let body_element: AnyElement = match view.body_view_mode {
        BodyViewMode::Rich => {
            if let Some(html) = detail
                .body_html_sanitized
                .as_deref()
                .filter(|s| !s.trim().is_empty())
            {
                let view_id = SharedString::from(format!(
                    "msg-html-{msg_id}-{}",
                    detail.has_blocked_remote_images
                ));
                div()
                    .w_full()
                    .min_w_0()
                    .child(TextView::html(view_id, html.to_owned()).selectable(true))
                    .into_any_element()
            } else {
                let text = detail
                    .body_text
                    .clone()
                    .unwrap_or_else(|| detail.summary.snippet.clone());
                div()
                    .w_full()
                    .min_w_0()
                    .text_sm()
                    .line_height(relative(1.6))
                    .child(text)
                    .into_any_element()
            }
        }
        BodyViewMode::Plain => {
            let text = detail
                .body_text
                .clone()
                .unwrap_or_else(|| detail.summary.snippet.clone());
            div()
                .w_full()
                .min_w_0()
                .text_sm()
                .line_height(relative(1.6))
                .child(text)
                .into_any_element()
        }
        BodyViewMode::Headers => {
            let text = detail
                .raw_headers
                .clone()
                .unwrap_or_else(|| "Raw MIME headers not loaded yet.".into());
            div()
                .w_full()
                .min_w_0()
                .text_xs()
                .line_height(relative(1.5))
                .child(text)
                .into_any_element()
        }
    };

    let sender_display = if detail.summary.sender_name.is_empty() {
        detail.summary.sender_email.clone()
    } else {
        detail.summary.sender_name.clone()
    };
    let initials = sender_initials(&sender_display);
    let subject = if detail.summary.subject.is_empty() {
        "(No subject)".to_owned()
    } else {
        detail.summary.subject.clone()
    };

    let to_line = if detail.to.is_empty() {
        format!("Mailbox: {}", detail.summary.account_email)
    } else {
        let formatted_to = format_address_list(&detail.to);
        let mut line = format!("To: {formatted_to}");
        if !detail.cc.is_empty() {
            line.push_str(&format!("  |  Cc: {}", format_address_list(&detail.cc)));
        }
        line.push_str(&format!("  |  Mailbox: {}", detail.summary.account_email));
        line
    };

    // Structured Apple Mail header section
    let header_section = div()
        .v_flex()
        .w_full()
        .min_w_0()
        .px_6()
        .py_5()
        .gap_4()
        .border_b_1()
        .border_color(border)
        .child(
            div()
                .h_flex()
                .items_start()
                .justify_between()
                .gap_4()
                .min_w_0()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_lg()
                        .font_semibold()
                        .child(subject),
                )
                .child(
                    div().flex_shrink_0().child(
                        TabBar::new("body-mode-tabs")
                            .selected_index(mode_idx)
                            .on_click(cx.listener(|this, idx: &usize, _, cx| {
                                this.body_view_mode = match *idx {
                                    1 => BodyViewMode::Plain,
                                    2 => BodyViewMode::Headers,
                                    _ => BodyViewMode::Rich,
                                };
                                cx.notify();
                            }))
                            .child(Tab::new().label("Rich"))
                            .child(Tab::new().label("Plain"))
                            .child(Tab::new().label("Headers")),
                    ),
                ),
        )
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_3()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(34.))
                        .rounded_full()
                        .flex_shrink_0()
                        .bg(avatar_bg)
                        .text_xs()
                        .font_semibold()
                        .text_color(accent_blue)
                        .child(initials),
                )
                .child(
                    div()
                        .v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(
                            div()
                                .h_flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .min_w_0()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_sm()
                                        .font_semibold()
                                        .truncate()
                                        .child(sender_display),
                                )
                                .child(
                                    div().flex_shrink_0().text_xs().text_color(muted).child(
                                        format_relative_ts(Some(detail.summary.received_at)),
                                    ),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .truncate()
                                .child(detail.summary.sender_email.clone()),
                        )
                        .child(div().text_xs().text_color(muted).truncate().child(to_line)),
                ),
        );

    let mut body_stack = div().v_flex().w_full().min_w_0().px_6().py_5().gap_4();

    if let Some(otp) = &detail.summary.otp_code {
        let otp_copy = otp.clone();
        body_stack = body_stack.child(
            div()
                .h_flex()
                .items_center()
                .justify_between()
                .px_4()
                .py_3()
                .gap_3()
                .rounded_lg()
                .bg(rgb(0xFFFBEB))
                .border_1()
                .border_color(rgb(0xFDE68A))
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_3()
                        .child(
                            Icon::empty()
                                .path("icons/shield-check.svg")
                                .size_5()
                                .text_color(rgb(0xD97706)),
                        )
                        .child(
                            div()
                                .v_flex()
                                .gap_0p5()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_semibold()
                                        .text_color(rgb(0xB45309))
                                        .child("VERIFICATION CODE"),
                                )
                                .child(
                                    div()
                                        .text_2xl()
                                        .font_bold()
                                        .text_color(rgb(0x111827))
                                        .child(otp.clone()),
                                ),
                        ),
                )
                .child(
                    Button::new("btn-copy-otp")
                        .primary()
                        .small()
                        .icon(Icon::empty().path("icons/copy.svg"))
                        .label("Copy Code")
                        .on_click(cx.listener(move |_, _, window, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(otp_copy.clone()));
                            window.push_notification(
                                Notification::success("OTP code copied to clipboard"),
                                cx,
                            );
                        })),
                ),
        );
    }

    if detail.has_blocked_remote_images {
        body_stack = body_stack.child(
            div()
                .h_flex()
                .items_center()
                .justify_between()
                .px_3()
                .py_2()
                .gap_3()
                .rounded_md()
                .bg(secondary)
                .text_xs()
                .text_color(muted)
                .child("Remote images and scripts are blocked by default for privacy.")
                .child(
                    Button::new("btn-load-remote-imgs")
                        .xsmall()
                        .outline()
                        .label("Load Images")
                        .on_click(cx.listener(move |this, _, _, _| {
                            this.backend.trigger_load_message_body(msg_id, true);
                        })),
                ),
        );
    }

    body_stack = body_stack.child(body_element);

    if !detail.attachments.is_empty() {
        let mut att_row = div().h_flex().flex_wrap().gap_2();
        for att in &detail.attachments {
            att_row = att_row.child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_1p5()
                    .px_2p5()
                    .py_1()
                    .rounded_md()
                    .bg(secondary)
                    .border_1()
                    .border_color(border)
                    .text_xs()
                    .child(
                        Icon::empty()
                            .path("icons/paperclip.svg")
                            .size(px(12.))
                            .text_color(muted),
                    )
                    .child(format!(
                        "{} ({} KB)",
                        att.filename,
                        (att.size_bytes / 1024).max(1)
                    )),
            );
        }
        body_stack = body_stack.child(
            div()
                .v_flex()
                .pt_3()
                .border_t_1()
                .border_color(border)
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(muted)
                        .child(format!("ATTACHMENTS ({})", detail.attachments.len())),
                )
                .child(att_row),
        );
    }

    div()
        .size_full()
        .overflow_y_scrollbar()
        .child(
            div()
                .v_flex()
                .w_full()
                .min_w_0()
                .child(header_section)
                .child(body_stack),
        )
        .into_any_element()
}

fn format_address_list(addrs: &[outlook_core::EmailAddress]) -> String {
    addrs
        .iter()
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

fn sender_initials(name: &str) -> String {
    let parts: Vec<&str> = name
        .split(|c: char| c.is_whitespace() || c == '@' || c == '.' || c == '-' || c == '_')
        .filter(|s| !s.is_empty())
        .collect();
    match parts.as_slice() {
        [] => "?".into(),
        [only] => only.chars().take(2).collect::<String>().to_uppercase(),
        [first, second, ..] => {
            let a = first.chars().next().unwrap_or('?');
            let b = second.chars().next().unwrap_or('?');
            format!("{a}{b}").to_uppercase()
        }
    }
}
