//! Trying a rule on the mail already on this computer. Nothing is sent or queued.

use gpui_kit::component::button::*;
use gpui_kit::component::*;
use gpui_kit::*;
use outlook_core::rules::Truth;

use crate::bridge::TestRow;
use crate::rules_state::{BodyLoad, RulesScreen, TestState};
use crate::state::OutlookAppView;
use crate::ui;
use crate::views::rules::date_time;

fn truth_badge(truth: Truth, yes: &'static str, no: &'static str, cx: &App) -> Div {
    let p = ui::palette(cx);
    match truth {
        Truth::True => ui::badge(yes, p.ok),
        Truth::False => ui::badge(no, p.idle),
        Truth::Unknown => ui::badge("Unknown", p.warn),
    }
}

pub fn render(view: &OutlookAppView, cx: &mut Context<OutlookAppView>) -> Div {
    let mut body = div().v_flex();
    let Some(test) = view.rules.test.as_ref() else {
        return body;
    };
    let back = if test.from_editor {
        RulesScreen::Editor
    } else {
        RulesScreen::List
    };
    let matches = test.rows.iter().filter(|r| r.truth == Truth::True).count();
    body = body
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .child(
                    Button::new("test-back")
                        .small()
                        .secondary()
                        .label("Back")
                        .on_click(cx.listener(move |this, _, _, cx| this.rules_show(back, cx))),
                )
                .child(div().text_sm().font_semibold().child(format!(
                    "{}: {matches} of {} recent mails match",
                    if test.name.is_empty() {
                        "New rule"
                    } else {
                        &test.name
                    },
                    test.rows.len()
                ))),
        )
        .child(ui::note(
            "Run on Inbox and Junk mail stored on this computer. Nothing is sent. Once switched on, the rule only \
             reports mail that arrives in the Inbox or Junk afterwards.",
            cx,
        ));
    if test.rows.is_empty() {
        body = body.child(ui::panel(cx).child(ui::note("No mail is stored yet.", cx)));
    }
    for row in &test.rows {
        body = body.child(mail_card(test, row, cx));
    }
    body
}

fn mail_card(test: &TestState, row: &TestRow, cx: &mut Context<OutlookAppView>) -> Div {
    let id = row.message_id;
    let open = test.selected == Some(id);
    let mut tags = div()
        .h_flex()
        .gap_1()
        .child(truth_badge(row.truth, "Match", "No match", cx));
    if row.in_junk {
        tags = tags.child(ui::badge("In Junk", ui::palette(cx).idle));
    }

    let mut item = ui::panel(cx)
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
                        .text_sm()
                        .truncate()
                        .child(row.subject.clone()),
                )
                .child(tags)
                .child(
                    Button::new(SharedString::from(format!("test-{id}-details")))
                        .small()
                        .secondary()
                        .label(if open { "Hide" } else { "Details" })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(test) = this.rules.test.as_mut() {
                                test.selected = (!open).then_some(id);
                                test.body_load = BodyLoad::Idle;
                            }
                            cx.notify();
                        })),
                ),
        )
        .child(ui::note(
            format!("{} | {}", row.sender, date_time(row.received_at)),
            cx,
        ));
    if !open {
        return item;
    }
    for (label, truth) in test.labels.iter().zip(&row.conditions) {
        item = item.child(
            div()
                .h_flex()
                .gap_2()
                .items_center()
                .child(truth_badge(*truth, "True", "False", cx))
                .child(div().text_xs().child(label.clone())),
        );
    }
    if !row.has_body {
        let label = match test.body_load {
            BodyLoad::Idle => "Load body",
            BodyLoad::Loading(_) => "Loading…",
            BodyLoad::Failed => "Retry",
        };
        let note = if test.body_load == BodyLoad::Failed {
            ui::note(
                "Could not load this message body. Check the account and retry.",
                cx,
            )
            .debug_selector(|| "rule-body-error".into())
            .text_color(ui::color(ui::palette(cx).danger.text))
        } else {
            ui::note("The body of this mail has not been downloaded.", cx)
        };
        item = item.child(
            div()
                .h_flex()
                .flex_wrap()
                .gap_2()
                .items_center()
                .child(note)
                .child(
                    div().debug_selector(|| "rule-load-body".into()).child(
                        Button::new(SharedString::from(format!("test-{id}-body")))
                            .small()
                            .secondary()
                            .label(label)
                            .disabled(matches!(test.body_load, BodyLoad::Loading(_)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.rules_load_body(id, cx);
                            })),
                    ),
                ),
        );
    }
    item
}
