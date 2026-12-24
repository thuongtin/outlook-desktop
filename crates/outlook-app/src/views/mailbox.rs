use gpui_kit::component::button::*;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use outlook_core::MessageSummary;

use crate::state::OutlookAppView;
use crate::ui;
use crate::views::account_column::{COLUMN_FROM, COLUMN_W, render_account_column, short_email};
use crate::views::format_relative_ts;
use crate::views::mailbox_reader::render_message_reader;

pub(crate) const LIST_W: f32 = 380.;
pub(crate) const NARROW_LIST_W: f32 = 300.;

pub fn render_mailbox_view(
    view: &OutlookAppView,
    window: &mut Window,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    let width = f32::from(window.viewport_size().width);
    let wide = width >= COLUMN_FROM;
    let border = cx.theme().border;
    // A narrow window shows the accounts where the messages are.
    let picking = !wide && view.mailbox_picker_open;
    let list_w = if width >= 1180. {
        LIST_W
    } else {
        NARROW_LIST_W
    };

    let left = if picking {
        render_account_column(view, true, cx)
            .w(px(list_w))
            .into_any_element()
    } else {
        div()
            .v_flex()
            .w(px(list_w))
            .flex_shrink_0()
            .h_full()
            .min_h_0()
            .border_r_1()
            .border_color(border)
            .child(list_header(view, !wide, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(message_list(view, cx)),
            )
            .into_any_element()
    };
    let reader = render_message_reader(view, window, cx);

    div()
        .h_flex()
        .items_stretch()
        .size_full()
        .min_h_0()
        .overflow_hidden()
        .when(wide, |el| {
            el.child(render_account_column(view, false, cx).w(px(COLUMN_W)))
        })
        .child(left)
        .child(
            div()
                .flex_1()
                .h_full()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .child(reader),
        )
        .into_any_element()
}

fn folder_name(view: &OutlookAppView) -> String {
    if view.selected_account_id.is_none() {
        return "Unified Inbox".into();
    }
    view.selected_folder_id
        .and_then(|fid| view.folders.iter().find(|f| f.id == fid))
        .map(|f| f.display_name.clone())
        .unwrap_or_else(|| {
            if view.mailbox_all_folders {
                "All Folders".into()
            } else {
                "Inbox".into()
            }
        })
}

/// The folder title, turned into a menu when the account has more than one.
fn folder_title(view: &OutlookAppView, cx: &mut Context<OutlookAppView>) -> AnyElement {
    let name = folder_name(view);
    let Some(aid) = view.selected_account_id.filter(|_| view.folders.len() > 1) else {
        return div()
            .text_sm()
            .font_semibold()
            .truncate()
            .child(name)
            .into_any_element();
    };
    let folders = view.folders.clone();
    let active = view.selected_folder_id;
    let weak = cx.entity().downgrade();
    Button::new("mb-folder-dropdown")
        .small()
        .ghost()
        .label(name)
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _window, _cx| {
            for f in &folders {
                let fid = f.id;
                let label = if f.unread_count > 0 {
                    format!("{} ({})", f.display_name, f.unread_count)
                } else {
                    f.display_name.clone()
                };
                let weak = weak.clone();
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .checked(active == Some(fid))
                        .on_click(move |_, _, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                this.mailbox_all_folders = false;
                                this.selected_folder_id = Some(fid);
                                this.selected_message_id = None;
                                this.selected_detail = None;
                                this.refresh_mailbox_data();
                                this.backend.trigger_sync_folder(aid, fid);
                                cx.notify();
                            });
                        }),
                );
            }
            menu
        })
        .into_any_element()
}

fn check_button(view: &OutlookAppView, cx: &mut Context<OutlookAppView>) -> Button {
    let button = Button::new("mb-check")
        .ghost()
        .small()
        .icon(Icon::empty().path("icons/refresh-cw.svg"));
    match view.selected_account_id {
        Some(aid) => {
            button
                .tooltip("Check Account")
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.backend.trigger_check_account(aid);
                    window
                        .push_notification(Notification::info("Checking selected account..."), cx);
                }))
        }
        None => button
            .tooltip("Check All")
            .on_click(cx.listener(|this, _, window, cx| {
                this.backend.trigger_check_all();
                window
                    .push_notification(Notification::info("Checking all eligible accounts..."), cx);
            })),
    }
}

fn list_header(
    view: &OutlookAppView,
    picker_button: bool,
    cx: &mut Context<OutlookAppView>,
) -> Div {
    let border = cx.theme().border;
    let muted = cx.theme().muted_foreground;
    let count = view.messages.len();
    let account = view
        .selected_account_id
        .and_then(|id| view.accounts.iter().find(|a| a.id == id));
    let scope = match account {
        Some(a) => format!("{} · {}", a.email, a.protocol.label()),
        None => format!("{} accounts", view.accounts.len()),
    };
    let segments = ui::segment_track(cx)
        .flex_nowrap()
        .flex_shrink_0()
        .child(
            ui::segment(
                Button::new("mb-filter-all").xsmall().label("All"),
                !view.mailbox_otp_only,
                cx,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.mailbox_otp_only = false;
                this.refresh_mailbox_data();
                cx.notify();
            })),
        )
        .child(
            ui::segment(
                Button::new("mb-filter-otp").xsmall().label("OTP Only"),
                view.mailbox_otp_only,
                cx,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.mailbox_otp_only = true;
                this.refresh_mailbox_data();
                cx.notify();
            })),
        );

    div()
        .v_flex()
        .flex_shrink_0()
        .border_b_1()
        .border_color(border)
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_1()
                .h(px(46.))
                .px_3()
                .when(picker_button, |el| {
                    el.child(
                        Button::new("mb-account-picker-trigger")
                            .ghost()
                            .small()
                            .icon(Icon::empty().path("icons/users.svg"))
                            .tooltip("Choose account")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.mailbox_picker_open = true;
                                cx.notify();
                            })),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_flex()
                        .child(folder_title(view, cx)),
                )
                .child(segments)
                .child(check_button(view, cx)),
        )
        .child(
            div()
                .px_4()
                .pb_1p5()
                .text_xs()
                .text_color(muted)
                .truncate()
                .child(format!(
                    "{count} {} · {scope}",
                    if count == 1 { "message" } else { "messages" }
                )),
        )
}

fn message_list(view: &OutlookAppView, cx: &mut Context<OutlookAppView>) -> Div {
    let muted = cx.theme().muted_foreground;
    let list = div().v_flex().w_full().py_1p5().gap_0p5();
    if view.messages.is_empty() {
        return list.child(
            div()
                .v_flex()
                .items_center()
                .p_8()
                .gap_2()
                .child(
                    Icon::empty()
                        .path("icons/inbox.svg")
                        .size_6()
                        .text_color(muted),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child("No synced messages yet."),
                ),
        );
    }
    let unified = view.selected_account_id.is_none();
    list.children(view.messages.iter().map(|msg| {
        let selected = view.selected_message_id == Some(msg.id);
        message_row(msg, selected, unified, cx)
    }))
}

fn message_row(
    msg: &MessageSummary,
    selected: bool,
    unified: bool,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    let p = ui::palette(cx);
    let muted = cx.theme().muted_foreground;
    let mid = msg.id;
    let unread = !msg.is_read;
    let mut sender = if msg.sender_name.is_empty() {
        msg.sender_email.clone()
    } else {
        msg.sender_name.clone()
    };
    if unified {
        sender = format!("{sender} · {}", short_email(&msg.account_email).0);
    }
    let subject = if msg.subject.is_empty() {
        "(No subject)".to_owned()
    } else {
        msg.subject.clone()
    };
    let dot = div()
        .absolute()
        .left(px(10.))
        .top(px(14.))
        .size(px(7.))
        .rounded_full()
        .bg(ui::color(p.accent_text));

    ui::list_row(
        div().id(SharedString::from(format!("msg-row-{mid}"))),
        selected,
        cx,
    )
    .relative()
    .v_flex()
    .justify_center()
    .h(px(55.))
    .flex_shrink_0()
    .mx_1p5()
    .pl(px(26.))
    .pr_3()
    .gap_1()
    .on_click(cx.listener(move |this, _, _, cx| {
        this.selected_message_id = Some(mid);
        this.selected_detail = None;
        this.backend.trigger_load_message_body(mid, false);
        cx.notify();
    }))
    .when(unread, |el| el.child(dot))
    .child(
        div()
            .h_flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .when(unread, |el| el.font_semibold())
                    .truncate()
                    .child(sender),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(muted)
                    .child(format_relative_ts(Some(msg.received_at))),
            ),
    )
    .child(
        div()
            .h_flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .when(unread, |el| el.font_semibold())
                    .truncate()
                    .child(subject),
            )
            .when_some(msg.otp_code.clone(), |el, otp| {
                el.child(ui::code_chip(otp, cx))
            }),
    )
    .into_any_element()
}
