use gpui_kit::component::button::*;
use gpui_kit::component::input::Input;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use outlook_core::parse_search_query;

use crate::feedback::Copied;
use crate::keybindings::{
    AutocompleteAccept, AutocompleteClose, AutocompleteConfirm, AutocompleteSelectDown,
    AutocompleteSelectUp, CTX_SEARCH_AC, primary_mod_label,
};
use crate::state::OutlookAppView;
use crate::ui;
use crate::views::copy_button;
use crate::views::format_relative_ts;
use crate::views::search_autocomplete::{AutocompleteHost, render_autocomplete_panel};

pub fn render_search_view(
    view: &OutlookAppView,
    _window: &mut Window,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    let theme = cx.theme();
    let border = theme.border;
    let muted = theme.muted_foreground;

    let selected = view
        .search_selected_id
        .and_then(|id| view.search_results.iter().find(|m| m.id == id))
        .cloned();

    let mut list_col = div().v_flex().gap_1().p_2();
    if view.search_results.is_empty() {
        list_col = list_col.child(div().p_6().text_sm().text_color(muted).child(
            "No local FTS5 matches. Type a query and click 'Search Local' or 'Search Server'.",
        ));
    } else {
        for msg in &view.search_results {
            let mid = msg.id;
            let is_sel = view.search_selected_id == Some(mid);
            let from_server = view.search_server_ids.contains(&mid);
            let card = div()
                .id(SharedString::from(format!("sr-{mid}")))
                .v_flex()
                .p_3()
                .gap_1()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.search_selected_id = Some(mid);
                    cx.notify();
                }));
            let mut card = ui::list_row(card, is_sel, cx);
            card = card
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .child(msg.account_email.clone()),
                        )
                        .child(if from_server {
                            ui::badge("Server", ui::palette(cx).busy)
                        } else {
                            ui::badge("Local FTS5", ui::palette(cx).idle)
                        }),
                )
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .truncate()
                        .child(msg.subject.clone()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .truncate()
                        .child(msg.snippet.clone()),
                )
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .truncate()
                                .text_xs()
                                .text_color(muted)
                                .child(format!(
                                    "From: {} | {}",
                                    msg.sender_email,
                                    format_relative_ts(Some(msg.received_at))
                                )),
                        )
                        .when_some(msg.otp_code.clone(), |el, otp| {
                            el.child(ui::code_chip(format!("OTP {otp}"), cx))
                        }),
                );
            list_col = list_col.child(card);
        }
    }

    let preview = if let Some(msg) = selected {
        let aid = msg.account_id;
        let fid = msg.folder_id;
        let mid = msg.id;
        div()
            .v_flex()
            .p_5()
            .gap_3()
            .child(div().text_lg().font_semibold().child(msg.subject.clone()))
            .child(div().text_xs().text_color(muted).child(format!(
                "Mailbox: {} | From: {} <{}>",
                msg.account_email, msg.sender_name, msg.sender_email
            )))
            .when_some(msg.otp_code.clone(), |el, otp| {
                let otp_copy = otp.clone();
                el.child(
                    div()
                        .h_flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .p_3()
                        .rounded_lg()
                        .bg(ui::color(ui::palette(cx).code.fill))
                        .child(
                            div()
                                .text_base()
                                .font_bold()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_color(ui::color(ui::palette(cx).code.text))
                                .child(format!("OTP: {otp}")),
                        )
                        .child(
                            copy_button(
                                "sr-copy-otp",
                                "Copy OTP",
                                view.copy_feedback.is(Copied::SearchOtp(mid)),
                            )
                            .primary()
                            .small()
                            .min_w(px(112.))
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        otp_copy.clone(),
                                    ));
                                    this.flash_copied(Copied::SearchOtp(mid), cx);
                                },
                            )),
                        ),
                )
            })
            .child(ui::panel(cx).text_sm().child(msg.snippet.clone()))
            .child(
                Button::new("sr-open-mailbox")
                    .secondary()
                    .small()
                    .label("Open in Mailbox View")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_search_result_in_mailbox(aid, fid, mid, cx);
                    })),
            )
            .into_any_element()
    } else {
        div()
            .p_6()
            .text_sm()
            .text_color(muted)
            .child("Select a search result to preview.")
            .into_any_element()
    };

    let raw_query = view.search_input.read(cx).value().to_string();
    let parsed_query = parse_search_query(&raw_query);
    let latency_label = view
        .search_last_ms
        .map(|ms| format!("FTS5: {ms}ms"))
        .unwrap_or_else(|| "FTS5 live".into());

    let mut search_bar_wrap = div()
        .id("search-input-ac-host")
        .relative()
        .flex_1()
        .min_w_0()
        .on_action(cx.listener(|this, _: &AutocompleteSelectUp, _, cx| {
            this.step_search_autocomplete_up(cx);
        }))
        .on_action(cx.listener(|this, _: &AutocompleteSelectDown, _, cx| {
            this.step_search_autocomplete_down(cx);
        }))
        .on_action(cx.listener(|this, _: &AutocompleteAccept, window, cx| {
            this.accept_search_autocomplete_tab(window, cx);
        }))
        .on_action(cx.listener(|this, _: &AutocompleteConfirm, window, cx| {
            this.confirm_search_autocomplete_enter(window, cx);
        }))
        .on_action(cx.listener(|this, _: &AutocompleteClose, _, cx| {
            this.search_autocomplete.close();
            cx.notify();
        }))
        .child(Input::new(&view.search_input).bg(ui::field_fill(cx)));

    if view.search_autocomplete.open {
        search_bar_wrap = search_bar_wrap.key_context(CTX_SEARCH_AC);
    }

    let mut page = div()
        .v_flex()
        .size_full()
        .relative()
        .child(
            ui::page_header(cx)
                .child(ui::page_title("Global Search"))
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .child(ui::badge(latency_label, ui::palette(cx).idle))
                        .child(ui::note(
                            format!("{} Focus · Tab Accept · Esc Close", primary_mod_label("F")),
                            cx,
                        )),
                ),
        )
        .child(
            div()
                .v_flex()
                .flex_shrink_0()
                .px_5()
                .py_3()
                .gap_2()
                .border_b_1()
                .border_color(border)
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .child(search_bar_wrap)
                        .child(
                            Button::new("sr-local-btn")
                                .secondary()
                                .small()
                                .label("Search Local (FTS5)")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let q = this.search_input.read(cx).value().to_string();
                                    if !q.trim().is_empty() {
                                        this.backend.record_recent_search(q.trim());
                                    }
                                    this.search_autocomplete.close();
                                    this.search_generation = this.search_generation.wrapping_add(1);
                                    this.search_running_server = false;
                                    this.server_search_query = None;
                                    this.server_search_hits.clear();
                                    this.search_server_ids.clear();
                                    this.run_timed_local_search(cx);
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("sr-server-btn")
                                .primary()
                                .small()
                                .label(if view.search_running_server {
                                    "Searching Server..."
                                } else {
                                    "Search Server Now"
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let q = this.search_input.read(cx).value().to_string();
                                    let trimmed = q.trim().to_owned();
                                    if trimmed.is_empty() {
                                        window.push_notification(
                                            Notification::warning("Enter a search query first"),
                                            cx,
                                        );
                                        return;
                                    }
                                    let parsed = parse_search_query(&trimmed);
                                    let Some(server_q) = parsed.server_search_terms() else {
                                        window.push_notification(
                                            Notification::warning(
                                                "Server search requires keywords or from:/to:/subject:; use Search Local (FTS5) for operator-only filters.",
                                            ),
                                            cx,
                                        );
                                        return;
                                    };
                                    this.backend.record_recent_search(&trimmed);
                                    this.search_autocomplete.close();
                                    this.search_generation = this.search_generation.wrapping_add(1);
                                    let generation = this.search_generation;
                                    this.search_running_server = true;
                                    this.server_search_query = Some(trimmed.clone());
                                    this.server_search_hits.clear();
                                    this.search_server_ids.clear();
                                    this.backend.trigger_server_search(
                                        generation,
                                        trimmed,
                                        server_q,
                                        this.search_account_id,
                                    );
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .flex_wrap()
                        .gap_2()
                        .child(ui::toggle(
                            Button::new("sr-flt-otp")
                                .small()
                                .label(if view.search_otp_only {
                                    "OTP / High Priority: ON"
                                } else {
                                    "OTP / High Priority"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.search_otp_only = !this.search_otp_only;
                                    this.run_timed_local_search(cx);
                                    cx.notify();
                                })),
                            view.search_otp_only,
                            cx,
                        ))
                        .child(ui::toggle(
                            Button::new("sr-flt-unread")
                                .small()
                                .label(if view.search_unread_only {
                                    "Unread Only: ON"
                                } else {
                                    "Unread Only"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.search_unread_only = !this.search_unread_only;
                                    this.run_timed_local_search(cx);
                                    cx.notify();
                                })),
                            view.search_unread_only,
                            cx,
                        ))
                        .child(ui::toggle(
                            Button::new("sr-flt-att")
                                .small()
                                .label(if view.search_has_attachments {
                                    "Has Attachments: ON"
                                } else {
                                    "Has Attachments"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.search_has_attachments = !this.search_has_attachments;
                                    this.run_timed_local_search(cx);
                                    cx.notify();
                                })),
                            view.search_has_attachments,
                            cx,
                        ))
                        .when(parsed_query.has_operators(), |el| {
                            el.child(ui::badge(
                                format!("Parsed: {}", parsed_query.render()),
                                ui::palette(cx).busy,
                            ))
                        }),
                ),
        )
        .child(
            div()
                .h_flex()
                .items_stretch()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .child(
                    div()
                        .w(px(390.))
                        .flex_shrink_0()
                        .h_full()
                        .min_h_0()
                        .border_r_1()
                        .border_color(border)
                        .overflow_y_scrollbar()
                        .child(list_col),
                )
                .child(
                    div()
                        .flex_1()
                        .h_full()
                        .min_w_0()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .child(preview),
                ),
        );

    if view.search_autocomplete.open {
        page = page.child(
            div()
                .absolute()
                .top(px(102.))
                .left(px(20.))
                .right(px(20.))
                .max_w(px(640.))
                .child(render_autocomplete_panel(
                    &view.search_autocomplete,
                    &view.search_ac_scroll,
                    AutocompleteHost::SearchBox,
                    cx,
                )),
        );
    }

    page.into_any_element()
}
