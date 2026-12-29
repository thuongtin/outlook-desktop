use gpui_kit::component::button::*;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::{ScrollableElement, Scrollbar};
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use outlook_core::parse_search_query;

use crate::feedback::Copied;
use crate::keybindings::{
    AutocompleteAccept, AutocompleteClose, AutocompleteConfirm, AutocompleteSelectDown,
    AutocompleteSelectUp, CTX_SEARCH_AC, MailDown, MailOpen, MailUp, primary_mod_label,
};
use crate::state::OutlookAppView;
use crate::ui;
use crate::views::search_autocomplete::{AutocompleteHost, render_autocomplete_panel};
use crate::views::{code_strip, copy_button, format_relative_ts};

pub fn render_search_view(
    view: &OutlookAppView,
    window: &mut Window,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    let width = f32::from(window.viewport_size().width);
    let compact = width < 780.;
    let list_w = if compact {
        width - super::shell::RAIL_W
    } else if width >= 1180. {
        420.
    } else {
        320.
    };
    let theme = cx.theme();
    let border = theme.border;
    let muted = theme.muted_foreground;

    let selected = view
        .search_selected_id
        .and_then(|id| view.search_results.iter().find(|m| m.id == id));

    let list_col = if view.search_results.is_empty() {
        let hint = if view.search_pending || view.search_running_server {
            "Searching…"
        } else if view.search_failed {
            "Could not read saved mail. Choose Search Local to retry."
        } else {
            "No matches. Try fewer words or change the account and filters."
        };
        div().p_6().text_sm().text_color(muted).child(hint)
    } else {
        let results = uniform_list(
            "saved-results",
            view.search_results.len(),
            cx.processor(move |view, range: std::ops::Range<usize>, _, cx| {
                range
                    .filter_map(|i| view.search_results.get(i))
                    .map(|msg| {
                        let (aid, fid) = (msg.account_id, msg.folder_id);
                        let mid = msg.id;
                        let is_sel = view.search_selected_id == Some(mid);
                        let from_server = view.search_server_ids.contains(&mid);
                        let card = div()
                            .id(SharedString::from(format!("sr-{mid}")))
                            .v_flex()
                            .w_full()
                            .h(px(78.))
                            .justify_center()
                            .px_3()
                            .py_2()
                            .gap_0p5()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.results_focus.focus(window, cx);
                                if compact {
                                    this.open_search_result_in_mailbox(aid, fid, mid, cx);
                                    return;
                                }
                                this.search_selected_id = Some(mid);
                                cx.notify();
                            }));
                        let sender = if msg.sender_name.is_empty() {
                            &msg.sender_email
                        } else {
                            &msg.sender_name
                        };
                        ui::list_row(card, is_sel, cx)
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
                                            .truncate()
                                            .child(format!("{sender} · {}", msg.account_email)),
                                    )
                                    .child(
                                        div().flex_shrink_0().text_xs().text_color(muted).child(
                                            format!(
                                                "{} · {}",
                                                if from_server { "Server" } else { "Local" },
                                                format_relative_ts(Some(msg.received_at))
                                                    .trim_end_matches(" ago")
                                            ),
                                        ),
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
                                            .font_semibold()
                                            .truncate()
                                            .child(msg.subject.clone()),
                                    )
                                    .when_some(msg.otp_code.clone(), |el, otp| {
                                        el.child(ui::code_chip(otp, cx))
                                    }),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .truncate()
                                    .child(msg.snippet.clone()),
                            )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&view.search_scroll)
        .size_full();
        div()
            .size_full()
            .relative()
            .overflow_hidden()
            .child(results)
            .child(Scrollbar::vertical(&view.search_scroll))
    };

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
                let copy = copy_button(
                    "sr-copy-otp",
                    "Copy OTP",
                    view.copy_feedback.is(Copied::SearchOtp(mid)),
                )
                .primary()
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(otp_copy.clone()));
                    this.flash_copied(Copied::SearchOtp(mid), cx);
                }));
                el.child(code_strip(&otp, copy, cx))
            })
            .child(div().text_sm().child(msg.snippet.clone()))
            .child(
                div().h_flex().child(
                    Button::new("sr-open-mailbox")
                        .secondary()
                        .small()
                        .label("Open in Mailbox")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_search_result_in_mailbox(aid, fid, mid, cx);
                        })),
                ),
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
    let latency_label = if view.search_pending {
        "Searching…".into()
    } else {
        view.search_last_ms
            .map(|ms| {
                format!(
                    "{}{} · {ms} ms",
                    view.search_results.len(),
                    if view.search_results.len() >= 150 {
                        "+"
                    } else {
                        ""
                    }
                )
            })
            .unwrap_or_default()
    };

    let show_suggestions = view.search_autocomplete.open
        && view.search_input.focus_handle(cx).is_focused(window)
        && !view.search_autocomplete.suggestions.is_empty();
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
        .child(
            Input::new(&view.search_input)
                .prefix(
                    Icon::empty()
                        .path("icons/search.svg")
                        .size_4()
                        .text_color(muted),
                )
                .suffix(div().text_xs().text_color(muted).child(latency_label))
                .bg(ui::field_fill(cx)),
        );

    if show_suggestions {
        search_bar_wrap = search_bar_wrap.key_context(CTX_SEARCH_AC);
    }

    let scope_label = view
        .search_account_id
        .and_then(|id| view.accounts.iter().find(|a| a.id == id))
        .map(|a| a.email.clone())
        .unwrap_or_else(|| "All accounts".into());
    let weak = cx.weak_entity();
    let scope = Button::new("sr-scope")
        .small()
        .secondary()
        .label(scope_label)
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, cx| {
            if let Some(entity) = weak.upgrade() {
                let view = entity.read(cx);
                for (id, name) in std::iter::once((None, "All accounts".to_owned()))
                    .chain(view.accounts.iter().map(|a| (Some(a.id), a.email.clone())))
                {
                    let weak = weak.clone();
                    menu = menu.item(
                        PopupMenuItem::new(name)
                            .checked(id == view.search_account_id)
                            .on_click(move |_, _, cx| {
                                let _ =
                                    weak.update(cx, |this, cx| this.change_search_account(id, cx));
                            }),
                    );
                }
            }
            menu
        });
    let mut page = div()
        .v_flex()
        .size_full()
        .relative()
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
                                .label(if compact {"Local"} else {"Search Local"})
                                .tooltip(format!(
                                    "Search this computer. {} focus · Tab accept · Esc close",
                                    primary_mod_label("F")
                                ))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let q = this.search_input.read(cx).value().to_string();
                                    if !q.trim().is_empty() {
                                        this.backend.record_recent_search(q.trim());
                                    }
                                    this.search_autocomplete.close();
                                    this.reset_server_search();
                                    this.refresh_local_search(cx);
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("sr-server-btn")
                                .primary()
                                .small()
                                .disabled(view.search_running_server)
                                .label(if compact {"Server"} else if view.search_running_server {
                                    "Searching Server..."
                                } else {
                                    "Search Server"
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
                                                "Server search requires keywords or from:/to:/subject:; use Search Local for operator-only filters.",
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
                        .child(scope)
                        .child(ui::toggle(
                            Button::new("sr-flt-otp")
                                .small()
                                .label("OTP / High")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.search_otp_only = !this.search_otp_only;
                                    this.refresh_local_search(cx);
                                    cx.notify();
                                })),
                            view.search_otp_only,
                            cx,
                        ))
                        .child(ui::toggle(
                            Button::new("sr-flt-unread")
                                .small()
                                .label("Unread")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.search_unread_only = !this.search_unread_only;
                                    this.refresh_local_search(cx);
                                    cx.notify();
                                })),
                            view.search_unread_only,
                            cx,
                        ))
                        .child(ui::toggle(
                            Button::new("sr-flt-att")
                                .small()
                                .label("Attachments")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.search_has_attachments = !this.search_has_attachments;
                                    this.refresh_local_search(cx);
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
                        .id("results-panel")
                        .key_context("MailResults")
                        .track_focus(&view.results_focus)
                        .on_action(cx.listener(|this,_:&MailUp,_,cx|this.step_result(-1,cx)))
                        .on_action(cx.listener(|this,_:&MailDown,_,cx|this.step_result(1,cx)))
                        .on_action(cx.listener(|this,_:&MailOpen,_,cx|this.step_result(0,cx)))
                        .when(view.results_focus.is_focused(window),|el|el.border_1())
                        .w(px(list_w))
                        .flex_shrink_0()
                        .h_full()
                        .min_h_0()
                        .border_r_1()
                        .border_color(if view.results_focus.is_focused(window) {ui::color(ui::palette(cx).ring)} else {border})
                        .overflow_hidden()
                        .child(list_col),
                )
                .when(!compact,|el|el.child(
                    div()
                        .flex_1()
                        .h_full()
                        .min_w_0()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .child(preview),
                )),
        );

    if show_suggestions {
        page = page.child(
            div()
                .absolute()
                .top(px(50.))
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

impl OutlookAppView {
    fn step_result(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.search_results.is_empty() {
            return;
        }
        let i = self
            .search_results
            .iter()
            .position(|m| Some(m.id) == self.search_selected_id)
            .map(|i| {
                i.saturating_add_signed(delta)
                    .min(self.search_results.len() - 1)
            })
            .unwrap_or(0);
        let msg = &self.search_results[i];
        if delta == 0 {
            self.open_search_result_in_mailbox(msg.account_id, msg.folder_id, msg.id, cx);
        } else {
            self.search_selected_id = Some(msg.id);
            self.search_scroll
                .scroll_to_item(i, ScrollStrategy::Nearest);
            cx.notify();
        }
    }
}
