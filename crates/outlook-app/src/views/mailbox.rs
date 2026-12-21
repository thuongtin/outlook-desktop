use gpui_kit::component::button::*;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use outlook_core::AccountStatus;

use crate::state::OutlookAppView;
use crate::views::format_relative_ts;
use crate::views::mailbox_reader::render_message_reader;

const MAX_PICKER_ACCOUNTS: usize = 50;

pub fn render_mailbox_view(
    view: &OutlookAppView,
    _window: &mut Window,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    let theme = cx.theme();
    let border = theme.border;
    let muted = theme.muted_foreground;
    let bg = theme.background;
    let accent_blue = rgb(0x0A66C2);
    let selected_row_bg: Hsla = hsla(210. / 360., 0.90, 0.40, 0.10);
    let hover_row_bg: Hsla = hsla(0., 0., 0.5, 0.06);
    let otp_pill_bg = rgb(0xFEF3C7);
    let otp_pill_border = rgb(0xFDE68A);
    let otp_pill_fg = rgb(0x92400E);

    let selected_acct = view
        .selected_account_id
        .and_then(|id| view.accounts.iter().find(|a| a.id == id));
    let total_accounts = view.accounts.len();
    let total_unread: u32 = view.accounts.iter().map(|a| a.unread_count).sum();

    let scope_title = selected_acct
        .map(|a| a.email.clone())
        .unwrap_or_else(|| format!("All Accounts ({total_accounts})"));
    let scope_proto = selected_acct.map(|a| a.protocol.label().to_owned());
    let scope_dot = selected_acct.map(|a| status_dot_color(a.status));

    // Top 52px macOS Mailbox toolbar with scalable Account Switcher
    let mut scope_btn = div()
        .id("mb-account-picker-trigger")
        .h_flex()
        .items_center()
        .gap_2()
        .px_3()
        .py_1p5()
        .max_w(px(360.))
        .rounded_lg()
        .border_1()
        .border_color(border)
        .bg(bg)
        .cursor_pointer()
        .hover(move |s| s.bg(hover_row_bg))
        .on_click(cx.listener(|this, _, _, cx| {
            this.mailbox_picker_open = !this.mailbox_picker_open;
            cx.notify();
        }));

    if let Some(dot) = scope_dot {
        scope_btn = scope_btn.child(div().size(px(8.)).rounded_full().flex_shrink_0().bg(dot));
    } else {
        scope_btn = scope_btn.child(
            Icon::empty()
                .path("icons/inbox.svg")
                .size_4()
                .text_color(accent_blue),
        );
    }

    scope_btn = scope_btn.child(
        div()
            .flex_1()
            .min_w_0()
            .text_sm()
            .font_semibold()
            .truncate()
            .child(scope_title),
    );

    if let Some(proto) = scope_proto {
        scope_btn = scope_btn.child(
            div()
                .px_1p5()
                .py_0p5()
                .rounded_md()
                .bg(theme.secondary)
                .text_xs()
                .text_color(muted)
                .flex_shrink_0()
                .child(proto),
        );
    }

    scope_btn = scope_btn.child(
        Icon::empty()
            .path("icons/chevron-down.svg")
            .size(px(14.))
            .text_color(muted),
    );

    let toolbar = div()
        .h_flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .h(px(52.))
        .px_5()
        .gap_3()
        .border_b_1()
        .border_color(border)
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_3()
                .min_w_0()
                .child(scope_btn),
        )
        .child(
            div()
                .h_flex()
                .flex_shrink_0()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .p_0p5()
                        .rounded_lg()
                        .bg(theme.secondary)
                        .gap_0p5()
                        .child({
                            let b = Button::new("mb-filter-all").xsmall().label("All");
                            (if !view.mailbox_otp_only {
                                b.primary()
                            } else {
                                b.ghost()
                            })
                            .on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.mailbox_otp_only = false;
                                    this.refresh_mailbox_data();
                                    cx.notify();
                                },
                            ))
                        })
                        .child({
                            let b = Button::new("mb-filter-otp").xsmall().label("OTP Only");
                            (if view.mailbox_otp_only {
                                b.primary()
                            } else {
                                b.ghost()
                            })
                            .on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.mailbox_otp_only = true;
                                    this.refresh_mailbox_data();
                                    cx.notify();
                                },
                            ))
                        }),
                )
                .child(if let Some(aid) = view.selected_account_id {
                    Button::new("mb-check-acct")
                        .primary()
                        .small()
                        .icon(Icon::empty().path("icons/refresh-cw.svg"))
                        .label("Check Account")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.backend.trigger_check_account(aid);
                            window.push_notification(
                                Notification::info("Checking selected account..."),
                                cx,
                            );
                        }))
                        .into_any_element()
                } else {
                    Button::new("mb-check-all")
                        .primary()
                        .small()
                        .icon(Icon::empty().path("icons/refresh-cw.svg"))
                        .label("Check All")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.backend.trigger_check_all();
                            window.push_notification(
                                Notification::info("Checking all eligible accounts..."),
                                cx,
                            );
                        }))
                        .into_any_element()
                }),
        );

    // Searchable Account Picker panel (scales to 10,000+ accounts via capped match list)
    let picker_panel = if view.mailbox_picker_open {
        Some(render_account_picker(
            view,
            total_accounts,
            total_unread,
            cx,
        ))
    } else {
        None
    };

    // Left column header (message count + folder switcher or Unified Inbox label)
    let mut list_header = div()
        .h_flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .px_3p5()
        .py_2()
        .gap_2()
        .border_b_1()
        .border_color(border)
        .child(
            div()
                .text_xs()
                .font_medium()
                .text_color(muted)
                .child(format!(
                    "{} {}",
                    view.messages.len(),
                    if view.messages.len() == 1 {
                        "message"
                    } else {
                        "messages"
                    }
                )),
        );

    if let Some(aid) = view.selected_account_id
        && view.folders.len() > 1
    {
        let current_folder_name = view
            .selected_folder_id
            .and_then(|fid| view.folders.iter().find(|f| f.id == fid))
            .map(|f| f.display_name.clone())
            .unwrap_or_else(|| {
                if view.mailbox_all_folders {
                    "All Folders".into()
                } else {
                    "Inbox".into()
                }
            });
        let folders_for_menu = view.folders.clone();
        let active_fid = view.selected_folder_id;
        let weak_view = cx.entity().downgrade();

        list_header = list_header.child(
            Button::new("mb-folder-dropdown")
                .xsmall()
                .outline()
                .label(current_folder_name)
                .icon(Icon::empty().path("icons/chevron-down.svg"))
                .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _window, _cx| {
                    for f in &folders_for_menu {
                        let fid = f.id;
                        let is_active = active_fid == Some(fid);
                        let label = if f.unread_count > 0 {
                            format!("{} ({})", f.display_name, f.unread_count)
                        } else {
                            f.display_name.clone()
                        };
                        let wv = weak_view.clone();
                        let mut item = PopupMenuItem::new(label).on_click(move |_, _, cx| {
                            let _ = wv.update(cx, |this, cx| {
                                this.mailbox_all_folders = false;
                                this.selected_folder_id = Some(fid);
                                this.selected_message_id = None;
                                this.selected_detail = None;
                                this.refresh_mailbox_data();
                                this.backend.trigger_sync_folder(aid, fid);
                                cx.notify();
                            });
                        });
                        if is_active {
                            item = item.icon(Icon::empty().path("icons/check.svg"));
                        }
                        menu = menu.item(item);
                    }
                    menu
                }),
        );
    } else {
        let label = if view.selected_account_id.is_some() {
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
        } else {
            "Unified Inbox".into()
        };
        list_header = list_header.child(div().text_xs().text_color(muted).child(label));
    }

    // Message list rows (Apple Mail style)
    let mut msg_list = div().v_flex().w_full();
    if view.messages.is_empty() {
        msg_list = msg_list.child(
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
    } else {
        let unified = view.selected_account_id.is_none();
        for msg in &view.messages {
            let mid = msg.id;
            let selected = view.selected_message_id == Some(mid);
            let sender = if msg.sender_name.is_empty() {
                msg.sender_email.clone()
            } else {
                msg.sender_name.clone()
            };
            let subj = if msg.subject.is_empty() {
                "(No subject)".to_owned()
            } else {
                msg.subject.clone()
            };

            let mut row = div()
                .id(SharedString::from(format!("msg-row-{mid}")))
                .h_flex()
                .items_start()
                .w_full()
                .min_w_0()
                .pr_3p5()
                .py_3()
                .gap_2p5()
                .border_b_1()
                .border_color(border)
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.selected_message_id = Some(mid);
                    this.selected_detail = None;
                    this.backend.trigger_load_message_body(mid, false);
                    cx.notify();
                }));

            row = if selected {
                row.bg(selected_row_bg)
                    .pl(px(11.))
                    .border_l_3()
                    .border_color(accent_blue)
            } else {
                row.pl(px(14.)).hover(move |s| s.bg(hover_row_bg))
            };

            // Unread dot gutter
            let unread_dot = if !msg.is_read {
                div()
                    .mt(px(5.))
                    .size(px(7.))
                    .rounded_full()
                    .flex_shrink_0()
                    .bg(accent_blue)
            } else {
                div().mt(px(5.)).size(px(7.)).flex_shrink_0()
            };

            let mut col = div()
                .v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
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
                                .text_xs()
                                .when(!msg.is_read, |el| el.font_semibold())
                                .when(msg.is_read, |el| el.font_medium())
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
                .child(div().text_sm().font_medium().truncate().child(subj))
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
                                .text_xs()
                                .text_color(muted)
                                .truncate()
                                .child(msg.snippet.clone()),
                        )
                        .when_some(msg.otp_code.clone(), |el, otp| {
                            el.child(
                                div()
                                    .flex_shrink_0()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded_md()
                                    .bg(otp_pill_bg)
                                    .border_1()
                                    .border_color(otp_pill_border)
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(otp_pill_fg)
                                    .child(otp),
                            )
                        }),
                );

            if unified {
                col = col.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .truncate()
                        .child(msg.account_email.clone()),
                );
            }

            msg_list = msg_list.child(row.child(unread_dot).child(col));
        }
    }

    let reader = render_message_reader(view, cx);

    let mut root = div()
        .v_flex()
        .size_full()
        .min_h_0()
        .overflow_hidden()
        .child(toolbar);

    if let Some(panel) = picker_panel {
        root = root.child(panel);
    }

    root.child(
        div()
            .h_flex()
            .items_stretch()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(
                div()
                    .v_flex()
                    .w(px(316.))
                    .flex_shrink_0()
                    .h_full()
                    .min_h_0()
                    .border_r_1()
                    .border_color(border)
                    .child(list_header)
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scrollbar()
                            .child(msg_list),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .child(reader),
            ),
    )
    .into_any_element()
}

fn render_account_picker(
    view: &OutlookAppView,
    total_accounts: usize,
    total_unread: u32,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    let theme = cx.theme();
    let border = theme.border;
    let muted = theme.muted_foreground;
    let secondary = theme.secondary;
    let accent_blue = rgb(0x0A66C2);
    let active_bg: Hsla = hsla(210. / 360., 0.90, 0.40, 0.10);
    let hover_bg: Hsla = hsla(0., 0., 0.5, 0.06);

    let q = view
        .mailbox_account_search_input
        .read(cx)
        .value()
        .trim()
        .to_ascii_lowercase();

    let mut total_matches = 0usize;
    let mut visible = Vec::with_capacity(MAX_PICKER_ACCOUNTS);
    for acct in &view.accounts {
        if q.is_empty() || acct.email.to_ascii_lowercase().contains(&q) {
            total_matches += 1;
            if visible.len() < MAX_PICKER_ACCOUNTS {
                visible.push(acct);
            }
        }
    }

    let all_selected = view.selected_account_id.is_none();
    let mut list = div().v_flex().w_full().gap_0p5();

    // Pinned Unified Inbox row
    let mut all_row = div()
        .id("picker-all-accounts")
        .h_flex()
        .items_center()
        .justify_between()
        .px_3()
        .py_2()
        .rounded_md()
        .cursor_pointer()
        .on_click(cx.listener(|this, _, _, cx| {
            this.select_mailbox_scope(None, cx);
        }))
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .child(
                    Icon::empty()
                        .path("icons/inbox.svg")
                        .size_4()
                        .text_color(accent_blue),
                )
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .child(format!("All Accounts ({total_accounts})")),
                ),
        )
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .when(total_unread > 0, |el| {
                    el.child(Tag::secondary().child(format!("{total_unread} unread")))
                })
                .when(all_selected, |el| {
                    el.child(
                        Icon::empty()
                            .path("icons/check.svg")
                            .size_4()
                            .text_color(accent_blue),
                    )
                }),
        );
    all_row = if all_selected {
        all_row.bg(active_bg)
    } else {
        all_row.hover(move |s| s.bg(hover_bg))
    };
    list = list.child(all_row);

    for acct in visible {
        let aid = acct.id;
        let is_selected = view.selected_account_id == Some(aid);
        let mut item = div()
            .id(SharedString::from(format!("picker-acct-{aid}")))
            .h_flex()
            .items_center()
            .justify_between()
            .px_3()
            .py_1p5()
            .gap_2()
            .rounded_md()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_mailbox_scope(Some(aid), cx);
            }))
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .size(px(7.))
                            .rounded_full()
                            .flex_shrink_0()
                            .bg(status_dot_color(acct.status)),
                    )
                    .child(div().text_sm().truncate().child(acct.email.clone())),
            )
            .child(
                div()
                    .h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(acct.protocol.label()),
                    )
                    .when(acct.unread_count > 0, |el| {
                        el.child(
                            div()
                                .px_1p5()
                                .py_0p5()
                                .rounded_full()
                                .bg(accent_blue)
                                .text_xs()
                                .font_semibold()
                                .text_color(rgb(0xFFFFFF))
                                .child(acct.unread_count.to_string()),
                        )
                    })
                    .when(is_selected, |el| {
                        el.child(
                            Icon::empty()
                                .path("icons/check.svg")
                                .size_4()
                                .text_color(accent_blue),
                        )
                    }),
            );
        item = if is_selected {
            item.bg(active_bg)
        } else {
            item.hover(move |s| s.bg(hover_bg))
        };
        list = list.child(item);
    }

    if total_matches > MAX_PICKER_ACCOUNTS {
        list = list.child(
            div()
                .px_3()
                .py_2()
                .text_xs()
                .text_color(muted)
                .child(format!(
                    "Showing {MAX_PICKER_ACCOUNTS} of {total_matches} matching accounts. Type more to narrow."
                )),
        );
    } else if total_matches == 0 {
        list = list.child(
            div()
                .px_3()
                .py_3()
                .text_xs()
                .text_color(muted)
                .child("No accounts match your filter."),
        );
    }

    div()
        .v_flex()
        .flex_shrink_0()
        .px_5()
        .py_3()
        .gap_2()
        .bg(secondary)
        .border_b_1()
        .border_color(border)
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .child(Input::new(&view.mailbox_account_search_input).small()),
                )
                .child(
                    Button::new("picker-close")
                        .ghost()
                        .small()
                        .icon(Icon::empty().path("icons/x.svg"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.mailbox_picker_open = false;
                            cx.notify();
                        })),
                ),
        )
        .child(
            div()
                .h(px(210.))
                .rounded_lg()
                .bg(theme.background)
                .border_1()
                .border_color(border)
                .overflow_y_scrollbar()
                .child(div().p_1().child(list)),
        )
        .into_any_element()
}

fn status_dot_color(status: AccountStatus) -> Rgba {
    match status {
        AccountStatus::Ok => rgb(0x16A34A),
        AccountStatus::NotLoggedIn => rgb(0x6B7280),
        AccountStatus::LoggingIn => rgb(0x2563EB),
        AccountStatus::TokenExpired => rgb(0xD97706),
        AccountStatus::LockedNeedsVerification => rgb(0xDC2626),
        AccountStatus::RateLimited => rgb(0x7C3AED),
        AccountStatus::Error => rgb(0xEF4444),
    }
}
