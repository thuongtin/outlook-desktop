use gpui_kit::component::button::*;
use gpui_kit::component::input::Input;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use outlook_core::parse_search_query;

use crate::keybindings::{
    AutocompleteAccept, AutocompleteClose, AutocompleteConfirm, AutocompleteSelectDown,
    AutocompleteSelectUp, CTX_SEARCH_AC, primary_mod_label,
};
use crate::state::OutlookAppView;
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
    let secondary = theme.secondary;

    let selected = view
        .search_selected_id
        .and_then(|id| view.search_results.iter().find(|m| m.id == id))
        .cloned();

    let mut list_col = div().v_flex().gap_2().p_4();
    if view.search_results.is_empty() {
        list_col = list_col.child(div().p_6().text_sm().text_color(muted).child(
            "No local FTS5 matches. Type a query and click 'Search Local' or 'Search Server'.",
        ));
    } else {
        for msg in &view.search_results {
            let mid = msg.id;
            let is_sel = view.search_selected_id == Some(mid);
            let from_server = view.search_server_ids.contains(&mid);
            let mut card = div()
                .id(SharedString::from(format!("sr-{mid}")))
                .v_flex()
                .p_3()
                .gap_1()
                .rounded_lg()
                .border_1()
                .border_color(border)
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.search_selected_id = Some(mid);
                    cx.notify();
                }));
            if is_sel {
                card = card.bg(secondary);
            }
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
                            Tag::info().child("Server")
                        } else {
                            Tag::success().child("Local FTS5")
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
                            el.child(Tag::warning().child(format!("OTP {otp}")))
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
                        .items_center()
                        .justify_between()
                        .p_3()
                        .rounded_md()
                        .bg(secondary)
                        .border_1()
                        .border_color(border)
                        .child(div().text_base().font_bold().child(format!("OTP: {otp}")))
                        .child(
                            Button::new("sr-copy-otp")
                                .primary()
                                .small()
                                .label("Copy OTP")
                                .on_click(cx.listener(move |_, _, window, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        otp_copy.clone(),
                                    ));
                                    window.push_notification(
                                        Notification::success("OTP copied to clipboard"),
                                        cx,
                                    );
                                })),
                        ),
                )
            })
            .child(
                div()
                    .p_4()
                    .rounded_md()
                    .border_1()
                    .border_color(border)
                    .text_sm()
                    .child(msg.snippet.clone()),
            )
            .child(
                Button::new("sr-open-mailbox")
                    .outline()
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
        .child(Input::new(&view.search_input));

    if view.search_autocomplete.open {
        search_bar_wrap = search_bar_wrap.key_context(CTX_SEARCH_AC);
    }

    let mut page = div()
        .v_flex()
        .size_full()
        .relative()
        .child(
            div()
                .h_flex()
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .h(px(52.))
                .px_5()
                .border_b_1()
                .border_color(border)
                .child(div().text_base().font_semibold().child("Global Search"))
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .px_2()
                                .py_0p5()
                                .rounded_md()
                                .bg(secondary)
                                .text_xs()
                                .text_color(muted)
                                .child(latency_label),
                        )
                        .child(div().text_xs().text_color(muted).child(format!(
                            "{} Focus · Tab Accept · Esc Close",
                            primary_mod_label("F")
                        ))),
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
                                .outline()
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
                        .child(
                            Button::new("sr-flt-otp")
                                .xsmall()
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
                        )
                        .child(
                            Button::new("sr-flt-unread")
                                .xsmall()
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
                        )
                        .child(
                            Button::new("sr-flt-att")
                                .xsmall()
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
                        )
                        .when(parsed_query.has_operators(), |el| {
                            el.child(
                                Tag::info()
                                    .rounded_full()
                                    .child(format!("Parsed: {}", parsed_query.render())),
                            )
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
                .w(px(640.))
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
