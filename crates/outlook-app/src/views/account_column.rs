//! The Mailbox account column: status filter, text filter and a virtualized
//! list with one row per account.

use std::ops::Range;

use gpui_kit::component::button::*;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::account_view::{StatusFilter, issue_choices};
use crate::state::OutlookAppView;
use crate::ui;

pub const COLUMN_W: f32 = 244.;
/// Below this window width the column replaces the message list on demand.
pub const COLUMN_FROM: f32 = 1000.;

const ROW_H: f32 = 46.;

/// Positions in `view.accounts` that pass the status and text filters.
pub fn matching(view: &OutlookAppView, cx: &App) -> Vec<usize> {
    let query = view
        .mailbox_account_search_input
        .read(cx)
        .value()
        .trim()
        .to_ascii_lowercase();
    view.accounts
        .iter()
        .enumerate()
        .filter(|(_, account)| view.column_filter.matches(account.status))
        .filter(|(_, account)| {
            query.is_empty() || account.email.to_ascii_lowercase().contains(&query)
        })
        .map(|(index, _)| index)
        .collect()
}

/// `alex@outlook.example.com` reads as `alex` plus `@outlook`.
pub fn short_email(email: &str) -> (&str, String) {
    match email.split_once('@') {
        Some((local, domain)) => {
            let first = domain.split('.').next().unwrap_or(domain);
            (local, format!("@{first}"))
        }
        None => (email, String::new()),
    }
}

pub fn render_account_column(
    view: &OutlookAppView,
    closable: bool,
    cx: &mut Context<OutlookAppView>,
) -> Div {
    let p = ui::palette(cx);
    let border = cx.theme().border;
    let muted = cx.theme().muted_foreground;
    let shown = matching(view, cx);
    let no_match = shown.is_empty();
    let count = shown.len() + 1;

    let list = uniform_list(
        "mailbox-accounts",
        count,
        cx.processor(move |view, range: Range<usize>, _, cx| {
            range
                .filter_map(|ix| match ix.checked_sub(1) {
                    None => Some(all_row(view, cx)),
                    Some(ix) => shown.get(ix).and_then(|&at| account_row(view, at, cx)),
                })
                .collect::<Vec<_>>()
        }),
    )
    .track_scroll(&view.column_scroll)
    .size_full();

    div()
        .v_flex()
        .h_full()
        .min_h_0()
        .flex_shrink_0()
        .border_r_1()
        .border_color(border)
        .bg(ui::color(p.surface))
        .child(
            div()
                .h_flex()
                .flex_shrink_0()
                .items_center()
                .gap_1()
                .h(px(46.))
                .px_2()
                .child(status_segments(view, cx))
                .when(closable, |el| {
                    el.child(
                        Button::new("column-close")
                            .ghost()
                            .xsmall()
                            .icon(Icon::empty().path("icons/x.svg"))
                            .tooltip("Back to messages (Esc)")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.focus_handle.focus(window, cx);
                                this.mailbox_picker_open = false;
                                cx.notify();
                            })),
                    )
                }),
        )
        .child(
            div().flex_shrink_0().px_2().pb_2().child(
                Input::new(&view.mailbox_account_search_input)
                    .small()
                    .prefix(
                        Icon::empty()
                            .path("icons/search.svg")
                            .size(px(14.))
                            .text_color(muted),
                    )
                    .bg(ui::field_fill(cx)),
            ),
        )
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(list)
                .child(Scrollbar::vertical(&view.column_scroll)),
        )
        .when(no_match, |el| {
            el.child(
                div()
                    .flex_shrink_0()
                    .px_4()
                    .py_3()
                    .text_xs()
                    .text_color(muted)
                    .child(if view.accounts.is_empty() {
                        "Open Accounts to add your first mailbox."
                    } else {
                        "No accounts match this filter."
                    }),
            )
        })
}

fn status_segments(view: &OutlookAppView, cx: &mut Context<OutlookAppView>) -> Div {
    let p = ui::palette(cx);
    let filter = view.column_filter;
    let all = view.accounts.len();
    let ok = StatusFilter::Only(outlook_core::AccountStatus::Ok);
    let ok_count = ok.count(&view.accounts);
    let issues = StatusFilter::Issues.count(&view.accounts);
    let counts: Vec<(StatusFilter, String)> = issue_choices(&view.accounts, filter)
        .into_iter()
        .map(|choice| {
            let name = match choice {
                StatusFilter::Only(status) => status.label().to_owned(),
                _ => "All issues".to_owned(),
            };
            (choice, format!("{name} ({})", choice.count(&view.accounts)))
        })
        .collect();
    // A status picked from the menu takes the place of the "Issues" label.
    let (issue_label, issue_on) = match filter {
        StatusFilter::Only(status) if filter != ok => (
            format!("{} {}", status.label(), filter.count(&view.accounts)),
            true,
        ),
        _ => (format!("Issues {issues}"), filter == StatusFilter::Issues),
    };
    let weak = cx.entity().downgrade();

    ui::segment_track(cx)
        .flex_1()
        .min_w_0()
        .flex_nowrap()
        .child(
            ui::segment(
                Button::new("col-all").xsmall().label(format!("All {all}")),
                filter == StatusFilter::All,
                cx,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.set_column_filter(StatusFilter::All, cx);
            })),
        )
        .child(
            ui::segment(
                Button::new("col-ok")
                    .xsmall()
                    .label(format!("OK {ok_count}")),
                filter == ok,
                cx,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_column_filter(ok, cx);
            })),
        )
        .child(
            ui::segment(
                Button::new("col-issues")
                    .xsmall()
                    .label(issue_label)
                    .dropdown_caret(true),
                issue_on,
                cx,
            )
            .when(!issue_on && issues > 0, |b| {
                b.text_color(ui::color(p.warn.text))
            })
            .dropdown_menu(move |mut menu, _, _| {
                for (choice, label) in &counts {
                    let choice = *choice;
                    let weak = weak.clone();
                    menu = menu.item(
                        PopupMenuItem::new(label.clone())
                            .checked(choice == filter)
                            .on_click(move |_, _, cx| {
                                let _ = weak.update(cx, |this, cx| {
                                    this.set_column_filter(choice, cx);
                                });
                            }),
                    );
                }
                menu
            }),
        )
}

fn row_shell(id: ElementId, selected: bool, cx: &App) -> Stateful<Div> {
    ui::list_row(div().id(id), selected, cx)
        .h_flex()
        .items_center()
        .gap_2()
        .h(px(ROW_H - 1.))
        .mx_1p5()
        .px_2()
}

fn unread(count: u32, cx: &App) -> Div {
    div()
        .flex_shrink_0()
        .text_xs()
        .font_family(cx.theme().mono_font_family.clone())
        .font_semibold()
        .text_color(ui::color(ui::palette(cx).accent_text))
        .child(count.to_string())
}

/// Every row sits in a box of `ROW_H`, which `uniform_list` requires.
fn boxed(row: impl IntoElement) -> AnyElement {
    div().w_full().h(px(ROW_H)).child(row).into_any_element()
}

fn all_row(view: &OutlookAppView, cx: &mut Context<OutlookAppView>) -> AnyElement {
    let total: u32 = view.accounts.iter().map(|a| a.unread_count).sum();
    let row = row_shell("column-all".into(), view.selected_account_id.is_none(), cx)
        .on_click(cx.listener(|this, _, window, cx| {
            this.focus_handle.focus(window, cx);
            this.select_mailbox_scope(None, cx)
        }))
        .child(
            Icon::empty()
                .path("icons/inbox.svg")
                .size(px(14.))
                .text_color(cx.theme().muted_foreground),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_sm()
                .font_medium()
                .truncate()
                .child("All accounts"),
        )
        .when(total > 0, |el| el.child(unread(total, cx)));
    boxed(row)
}

fn account_row(
    view: &OutlookAppView,
    at: usize,
    cx: &mut Context<OutlookAppView>,
) -> Option<AnyElement> {
    let account = view.accounts.get(at)?;
    let id = account.id;
    let muted = cx.theme().muted_foreground;
    let email = account.email.clone();
    let tip = SharedString::from(format!(
        "{}\n{} · {}",
        account.email,
        account.protocol.label(),
        account.status.label()
    ));
    let row = row_shell(
        SharedString::from(format!("column-account-{id}")).into(),
        view.selected_account_id == Some(id),
        cx,
    )
    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
    .on_click(cx.listener(move |this, _, window, cx| {
        this.focus_handle.focus(window, cx);
        this.select_mailbox_scope(Some(id), cx)
    }))
    .child(ui::status_dot(account.status, cx))
    .child(
        div()
            .v_flex()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .child(
                div()
                    .text_sm()
                    .truncate()
                    .when(view.selected_account_id == Some(id), |el| {
                        el.font_semibold()
                    })
                    .child(email),
            )
            .child(div().text_xs().text_color(muted).truncate().child(format!(
                "{} · {}",
                account.protocol.label(),
                account.status.label()
            ))),
    )
    .when(account.unread_count > 0, |el| {
        el.child(unread(account.unread_count, cx))
    });
    Some(boxed(row))
}

#[cfg(test)]
mod tests {
    use super::short_email;

    #[test]
    fn short_email_keeps_the_first_domain_label() {
        assert_eq!(
            short_email("alex@outlook.example.com"),
            ("alex", "@outlook".to_owned())
        );
        assert_eq!(short_email("broken"), ("broken", String::new()));
    }
}
