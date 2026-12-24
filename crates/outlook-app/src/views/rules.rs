//! Rules screen: the list, the templates and the send history.

use chrono::{Local, TimeZone};
use gpui_kit::component::button::*;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::*;
use gpui_kit::*;
use outlook_core::rules::{TemplateSenders, templates};

use crate::bridge::{RuleRow, RulesSnapshot};
use crate::rules_state::RulesScreen;
use crate::state::OutlookAppView;
use crate::ui;

pub fn date_time(ms: i64) -> String {
    Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

pub fn render_rules_view(
    view: &mut OutlookAppView,
    _window: &mut Window,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    let screen = view.rules.screen;
    let title = match screen {
        RulesScreen::Editor => "Edit rule",
        RulesScreen::Test => "Test rule",
        RulesScreen::List | RulesScreen::History => "Rules",
    };
    let mut header = ui::page_header(cx).child(ui::page_title(title));
    if matches!(screen, RulesScreen::List | RulesScreen::History) {
        let tab = |id: &'static str, label: &'static str, target: RulesScreen| {
            ui::segment(Button::new(id).small().label(label), screen == target, cx)
        };
        let tabs = ui::segment_track(cx)
            .child(
                tab("rules-tab-list", "Rules", RulesScreen::List)
                    .on_click(cx.listener(|this, _, _, cx| this.rules_show(RulesScreen::List, cx))),
            )
            .child(
                tab("rules-tab-history", "History", RulesScreen::History).on_click(
                    cx.listener(|this, _, _, cx| this.rules_show(RulesScreen::History, cx)),
                ),
            );
        header = header.child(
            div().h_flex().items_center().gap_2().child(tabs).child(
                Button::new("rules-new")
                    .small()
                    .primary()
                    .label("New rule")
                    .on_click(cx.listener(|this, _, window, cx| this.rules_new(window, cx))),
            ),
        );
    }

    let body = match screen {
        RulesScreen::List => list(view, cx),
        RulesScreen::History => history(&view.backend.rules_snapshot(), cx),
        RulesScreen::Editor => crate::views::rule_editor::render(view, cx),
        RulesScreen::Test => crate::views::rule_test::render(view, cx),
    };

    div()
        .v_flex()
        .size_full()
        .min_h_0()
        .overflow_hidden()
        .child(header)
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .vertical_scrollbar(&view.rules.scroll)
                .child(
                    div()
                        .id("rules-scroll")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&view.rules.scroll)
                        .child(body.px_6().py_4().gap_3().max_w(px(920.))),
                ),
        )
        .into_any_element()
}

fn list(view: &OutlookAppView, cx: &mut Context<OutlookAppView>) -> Div {
    let snapshot = view.backend.rules_snapshot();
    let telegram = view.backend.telegram_status();
    let mut body = div().v_flex();

    if !telegram.configured() {
        body = body.child(ui::note(
            "Telegram is not set up, so rules cannot be switched on. Add a bot in Settings.",
            cx,
        ));
    } else if !telegram.enabled {
        body = body.child(ui::note(
            "Telegram alerts are switched off in Settings: matches are not recorded.",
            cx,
        ));
    }
    if snapshot.failed_checks > 0 {
        body = body.child(
            div()
                .h_flex()
                .gap_2()
                .items_center()
                .child(div().text_xs().text_color(cx.theme().danger).child(format!(
                    "{} mail(s) could not be checked.",
                    snapshot.failed_checks
                )))
                .child(
                    Button::new("rules-retry")
                        .small()
                        .secondary()
                        .label("Retry")
                        .on_click(
                            cx.listener(|this, _, window, cx| this.rules_retry_checks(window, cx)),
                        ),
                ),
        );
    }
    if snapshot.rows.is_empty() {
        body = body.child(
            ui::panel(cx)
                .child(div().text_sm().font_semibold().child("No rules yet"))
                .child(ui::note(
                    "A rule checks each new Inbox or Junk mail and sends one Telegram alert when it matches. \
                     Mail that arrived before the rule was switched on is never reported.",
                    cx,
                )),
        );
    }
    for row in &snapshot.rows {
        body = body.child(rule_card(view, row, cx));
    }
    body.child(template_card(view, cx))
}

fn rule_card(view: &OutlookAppView, row: &RuleRow, cx: &mut Context<OutlookAppView>) -> Div {
    let id = row.rule.id;
    let button = |name: &str, label: &'static str| {
        Button::new(SharedString::from(format!("rule-{id}-{name}")))
            .small()
            .label(label)
    };
    let p = ui::palette(cx);
    let mut counts = div().h_flex().gap_1();
    if row.waiting > 0 {
        counts = counts.child(ui::badge(format!("{} waiting", row.waiting), p.busy));
    }
    if row.failed > 0 {
        counts = counts.child(ui::badge(format!("{} failed", row.failed), p.danger));
    }
    if row.unknown > 0 {
        counts = counts.child(ui::badge(format!("{} unknown", row.unknown), p.warn));
    }

    let actions =
        if view.rules.confirm_delete == Some(id) {
            div()
                .h_flex()
                .flex_wrap()
                .gap_2()
                .items_center()
                .child(div().text_xs().child("Delete this rule?"))
                .child(button("confirm", "Delete").danger().on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.rules_delete(id, window, cx);
                    },
                )))
                .child(button("keep", "Keep").secondary().on_click(cx.listener(
                    |this, _, _, cx| {
                        this.rules.confirm_delete = None;
                        cx.notify();
                    },
                )))
        } else {
            div()
                .h_flex()
                .flex_wrap()
                .gap_2()
                .child(button("edit", "Edit").secondary().on_click(
                    cx.listener(move |this, _, window, cx| this.rules_edit(id, window, cx)),
                ))
                .child(button("test", "Test").secondary().on_click(
                    cx.listener(move |this, _, window, cx| this.rules_test_saved(id, window, cx)),
                ))
                .child(button("copy", "Duplicate").ghost().on_click(
                    cx.listener(move |this, _, window, cx| this.rules_duplicate(id, window, cx)),
                ))
                .child(button("delete", "Delete").ghost().on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.rules.confirm_delete = Some(id);
                        cx.notify();
                    },
                )))
        };

    // Switch on the left, everything about the rule beside it, hairline below.
    let mut text = div()
        .v_flex()
        .flex_1()
        .min_w_0()
        .gap_1p5()
        .child(
            div()
                .h_flex()
                .flex_wrap()
                .gap_2()
                .items_center()
                .child(div().text_sm().font_semibold().child(row.rule.name.clone()))
                .child(counts),
        )
        .child(ui::note(row.summary.clone(), cx));
    if let Some(error) = &row.error {
        text = text.child(
            div()
                .text_xs()
                .text_color(cx.theme().danger)
                .child(format!("Not running: {error}")),
        );
    }
    div()
        .h_flex()
        .items_start()
        .gap_3()
        .py_3()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            div().w(px(68.)).flex_shrink_0().child(
                Switch::new(SharedString::from(format!("rule-{id}-on")))
                    .checked(row.rule.enabled)
                    .label(if row.rule.enabled { "On" } else { "Off" })
                    .on_click(cx.listener(move |this, checked: &bool, window, cx| {
                        this.rules_set_enabled(id, *checked, window, cx);
                    })),
            ),
        )
        .child(text.child(actions))
}

fn template_card(view: &OutlookAppView, cx: &mut Context<OutlookAppView>) -> Div {
    let buttons = templates(TemplateSenders::Marketplaces).into_iter().fold(
        div().h_flex().flex_wrap().gap_2(),
        |row, template| {
            let key = template.key;
            row.child(
                Button::new(SharedString::from(format!("template-{key}")))
                    .small()
                    .secondary()
                    .label(format!("Add \"{}\"", template.name))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.rules_add_template(key, window, cx);
                    })),
            )
        },
    );
    ui::panel(cx)
        .child(div().text_sm().font_semibold().child("Templates"))
        .child(ui::note(
            "Starting points, not guarantees: marketplaces change their wording. A template is \
             added switched off. Press Test and adjust it before switching it on.",
            cx,
        ))
        .child(buttons)
        .child(
            Switch::new("template-any-sender")
                .checked(view.rules.any_sender)
                .label("Any sender domain (for other marketplaces)")
                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                    this.rules.any_sender = *checked;
                    cx.notify();
                })),
        )
}

fn history(snapshot: &RulesSnapshot, cx: &mut Context<OutlookAppView>) -> Div {
    let mut body = div().v_flex().child(ui::note(
        "The last alerts. \"Unknown\" may or may not have arrived: check the chat before sending \
         it again.",
        cx,
    ));
    if snapshot.history.is_empty() {
        body = body.child(ui::panel(cx).child(ui::note("No alerts yet.", cx)));
    }
    for entry in &snapshot.history {
        let id = entry.id;
        let p = ui::palette(cx);
        let (tone, label) = match entry.state.as_str() {
            "sent" => (p.ok, "Sent"),
            "failed" => (p.danger, "Failed"),
            "unknown" => (p.warn, "Unknown"),
            _ => (p.busy, "Waiting"),
        };
        // The payload is "Rule: ..\nAccount: ..\nFrom: ..\nSubject: ..".
        let line = |prefix: &str| {
            entry
                .payload_text
                .lines()
                .find_map(|l| l.strip_prefix(prefix))
                .unwrap_or_default()
                .to_owned()
        };
        let mut top = div()
            .h_flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .items_center()
                    .child(ui::badge(label, tone))
                    .child(
                        div()
                            .text_sm()
                            .font_medium()
                            .child(entry.rule_names.join(", ")),
                    ),
            );
        if matches!(entry.state.as_str(), "failed" | "unknown") {
            top = top.child(
                Button::new(SharedString::from(format!("alert-{id}-resend")))
                    .small()
                    .secondary()
                    .label("Send again")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.rules_resend(id, window, cx);
                    })),
            );
        }
        let mut detail = date_time(entry.created_at);
        if let Some(code) = &entry.error_code {
            detail = format!("{detail} | {code}");
        }
        body = body.child(
            div()
                .v_flex()
                .gap_1()
                .py_3()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(top)
                .child(div().text_sm().child(line("Subject: ")))
                .child(ui::note(line("From: "), cx))
                .child(ui::note(detail, cx)),
        );
    }
    body
}
