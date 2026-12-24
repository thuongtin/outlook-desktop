//! The virtualized rows of the Accounts screen.

use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::button::*;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use outlook_core::{Account, AccountStatus};

use crate::account_view::{Reason, SortKey, needs_sign_in, reason};
use crate::state::OutlookAppView;
use crate::ui;
use crate::views::accounts_actions::copy_error_code;
use crate::views::format_relative_ts;

/// Below this width the healthy group uses one column.
const TWO_COLUMNS_FROM: f32 = 1100.;
/// Below this width "protocol · checked" is left to the row tooltip.
const META_FROM: f32 = 1100.;

const GROUP_H: f32 = 34.;
const NEEDS_H: f32 = 44.;
const HEALTHY_H: f32 = 29.;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Item {
    /// The count, and whether this header carries the sort control.
    NeedsHeader(usize, bool),
    Needs(i64),
    HealthyHeader(usize),
    Healthy(i64, Option<i64>),
}

impl Item {
    fn height(self) -> f32 {
        match self {
            Self::NeedsHeader(..) | Self::HealthyHeader(_) => GROUP_H,
            Self::Needs(_) => NEEDS_H,
            Self::Healthy(..) => HEALTHY_H,
        }
    }

    fn holds(self, id: i64) -> bool {
        match self {
            Self::Needs(a) => a == id,
            Self::Healthy(a, b) => a == id || b == Some(id),
            Self::NeedsHeader(..) | Self::HealthyHeader(_) => false,
        }
    }
}

pub fn items(needs: &[&Account], healthy: &[&Account], columns: usize) -> Vec<Item> {
    let mut items = Vec::new();
    if !needs.is_empty() {
        items.push(Item::NeedsHeader(needs.len(), healthy.is_empty()));
        items.extend(needs.iter().map(|a| Item::Needs(a.id)));
    }
    if !healthy.is_empty() {
        items.push(Item::HealthyHeader(healthy.len()));
        items.extend(
            healthy
                .chunks(columns.max(1))
                .map(|pair| Item::Healthy(pair[0].id, pair.get(1).map(|a| a.id))),
        );
    }
    items
}

pub fn columns_for(window_width: f32) -> usize {
    if window_width < TWO_COLUMNS_FROM {
        1
    } else {
        2
    }
}

pub fn scroll_to_account(view: &OutlookAppView, id: i64, cx: &App) {
    let (needs, healthy) = view.account_groups(cx);
    let rows = items(&needs, &healthy, view.account_columns);
    if let Some(ix) = rows.iter().position(|item| item.holds(id)) {
        view.accounts_scroll.scroll_to_item(ix, ScrollStrategy::Top);
    }
}

pub fn render_list(
    view: &OutlookAppView,
    window_width: f32,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    let (needs, healthy) = view.account_groups(cx);
    let rows = Rc::new(items(&needs, &healthy, view.account_columns));
    if rows.is_empty() {
        return div()
            .p_5()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(
                "No accounts match the current filter. Click 'Import List...' or 'Add / Sign In'.",
            )
            .into_any_element();
    }
    let sizes = Rc::new(
        rows.iter()
            .map(|item| size(px(0.), px(item.height())))
            .collect::<Vec<_>>(),
    );
    let wide = window_width >= META_FROM;
    v_virtual_list(
        cx.entity(),
        "account-rows",
        sizes,
        move |view, range: Range<usize>, _, cx| {
            let now = outlook_scheduler::scheduler::now_epoch_ms();
            let find = |id: i64| view.accounts.iter().find(|a| a.id == id);
            range
                .filter_map(|ix| rows.get(ix).copied())
                .map(|item| {
                    let row = div().w_full().h(px(item.height()));
                    match item {
                        Item::NeedsHeader(n, sortable) => {
                            let sort = sortable.then(|| sort_control(view, cx));
                            row.child(group_header("Needs you", n, sort, cx))
                        }
                        Item::HealthyHeader(n) => {
                            row.child(group_header("Healthy", n, Some(sort_control(view, cx)), cx))
                        }
                        Item::Needs(id) => row.when_some(find(id), |row, account| {
                            row.child(needs_row(view, account, now, wide, cx))
                        }),
                        Item::Healthy(a, b) => row
                            .h_flex()
                            .gap_4()
                            .when_some(find(a), |row, account| {
                                row.child(healthy_cell(view, account, cx))
                            })
                            .map(|row| {
                                if let Some(account) = b.and_then(find) {
                                    row.child(healthy_cell(view, account, cx))
                                } else if view.account_columns > 1 {
                                    row.child(div().flex_1())
                                } else {
                                    row
                                }
                            }),
                    }
                })
                .collect::<Vec<_>>()
        },
    )
    .track_scroll(&view.accounts_scroll)
    .into_any_element()
}

fn group_header(title: &'static str, count: usize, trailing: Option<AnyElement>, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    div()
        .h_flex()
        .size_full()
        .items_end()
        .justify_between()
        .pb_1p5()
        .child(
            div()
                .h_flex()
                .gap_2()
                .items_center()
                .text_sm()
                .font_semibold()
                .child(title)
                .child(div().text_xs().text_color(muted).child(count.to_string())),
        )
        .children(trailing)
}

/// "Sort: Email" with its menu; picking the current key flips the direction.
pub fn sort_control(view: &OutlookAppView, cx: &mut Context<OutlookAppView>) -> AnyElement {
    use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};

    let sort = view.account_sort;
    let arrow = if sort.descending { "↓" } else { "↑" };
    let target = cx.entity().downgrade();
    div()
        .h_flex()
        .items_center()
        .gap_2()
        .child(
            Button::new("account-sort")
                .ghost()
                .xsmall()
                .label(format!("Sort: {} {arrow}", sort.key.label()))
                .dropdown_menu(move |mut menu, _, _| {
                    for key in SortKey::ALL {
                        let target = target.clone();
                        menu = menu.item(
                            PopupMenuItem::new(key.label())
                                .checked(key == sort.key)
                                .on_click(move |_, _, cx| {
                                    let _ = target.update(cx, |this, cx| {
                                        this.sort_accounts_by(key, cx);
                                    });
                                }),
                        );
                    }
                    menu
                }),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(format!(
                    "Shift+Click or {} to select",
                    crate::keybindings::primary_mod_label("A")
                )),
        )
        .into_any_element()
}

/// The address with its domain muted.
fn address(email: &str, cx: &App) -> StyledText {
    let domain = email.find('@').unwrap_or(email.len());
    StyledText::new(email.to_owned()).with_highlights([(
        domain..email.len(),
        HighlightStyle {
            color: Some(cx.theme().muted_foreground),
            ..Default::default()
        },
    )])
}

/// Click, right-click and selection look shared by both row kinds.
fn selectable_row(
    view: &OutlookAppView,
    id: i64,
    cx: &mut Context<OutlookAppView>,
) -> Stateful<Div> {
    let selected = view.account_selection.contains(id);
    ui::list_row(div().id(("account-row", id as u64)), selected, cx)
        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            this.account_clicked(id, event.modifiers(), window, cx);
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                // Keeps the screen behind from taking the focus back, which
                // would leave Esc and the arrows outside the menu.
                window.prevent_default();
                this.open_account_menu(id, event.position, window, cx);
            }),
        )
}

fn needs_row(
    view: &OutlookAppView,
    account: &Account,
    now_ms: i64,
    wide: bool,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    let id = account.id;
    let muted = cx.theme().muted_foreground;
    let border = cx.theme().border;
    let mono = cx.theme().mono_font_family.clone();
    let tone = ui::color(ui::status_tone(account.status, cx).text);
    let Reason { text, code } = reason(account, now_ms);
    let meta = format!(
        "{} · {}",
        account.protocol.label(),
        format_relative_ts(account.last_checked_at)
    );
    // The sentence can be cut off on a narrow row, so the tooltip repeats it.
    let full: SharedString = match &account.last_error_message {
        Some(message) => format!("{text}\n{message}\n{} · {meta}", account.email).into(),
        None => format!("{text}\n{} · {meta}", account.email).into(),
    };
    let row = selectable_row(view, id, cx)
        .h_flex()
        .size_full()
        .items_center()
        .gap_3()
        .px_2()
        .border_t_1()
        .border_color(border)
        .child(
            div()
                .w(px(if wide { 220. } else { 190. }))
                .flex_shrink(1.)
                .min_w(px(140.))
                .truncate()
                .text_sm()
                .font_semibold()
                .child(address(&account.email, cx)),
        )
        .child(
            div()
                .id(("account-reason", id as u64))
                .h_flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap_2()
                .tooltip(move |window, cx| {
                    let full = full.clone();
                    Tooltip::element(move |_, _| div().max_w(px(420.)).child(full.clone()))
                        .build(window, cx)
                })
                .child(ui::status_dot(account.status, cx))
                .child(
                    // A narrow row puts the code under the sentence instead of beside it.
                    div()
                        .flex()
                        .min_w_0()
                        .map(|el| {
                            if wide {
                                el.items_center().gap_2()
                            } else {
                                el.flex_col().items_start()
                            }
                        })
                        .child(
                            div()
                                .max_w_full()
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .text_color(tone)
                                .child(text),
                        )
                        .when_some(code, |cell, code| {
                            let copy = code.clone();
                            cell.child(
                                div()
                                    .id(("account-code", id as u64))
                                    .flex_shrink_0()
                                    .cursor_pointer()
                                    .font_family(mono)
                                    .text_xs()
                                    .text_color(muted)
                                    .tooltip(|window, cx| {
                                        Tooltip::new("Click to copy").build(window, cx)
                                    })
                                    .on_click(move |_, window, cx| {
                                        cx.stop_propagation();
                                        copy_error_code(&copy, window, cx);
                                    })
                                    .child(code),
                            )
                        }),
                ),
        )
        .when(wide, |row| {
            row.child(
                div()
                    .w(px(130.))
                    .flex_shrink_0()
                    .truncate()
                    .text_xs()
                    .text_color(muted)
                    .child(meta),
            )
        })
        .child(
            div()
                .h_flex()
                .w(px(136.))
                .flex_shrink_0()
                .justify_end()
                .gap_1()
                .children(row_actions(view, account, cx)),
        )
        .child(menu_button(id, cx));
    row.into_any_element()
}

fn row_actions(
    view: &OutlookAppView,
    account: &Account,
    cx: &mut Context<OutlookAppView>,
) -> Vec<Button> {
    let id = account.id;
    let backend = view.backend.clone();
    let button = |name: &str, label: &'static str| {
        Button::new(SharedString::from(format!("{name}-{id}")))
            .small()
            .label(label)
    };
    if account.status == AccountStatus::LoggingIn {
        return vec![
            button("cancel", "Cancel")
                .secondary()
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    backend.cancel_login(id);
                }),
        ];
    }
    if needs_sign_in(account) {
        let device = view.backend.clone();
        return vec![
            button("login", "Sign in")
                .secondary()
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    backend.start_browser_login(id);
                }),
            button("dev", "Device").ghost().on_click(move |_, _, cx| {
                cx.stop_propagation();
                device.start_device_code_login(id);
            }),
        ];
    }
    let target = cx.entity().downgrade();
    vec![
        button("check", "Check")
            .secondary()
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                backend.trigger_check_account(id);
            }),
        button("open", "Open").ghost().on_click(move |_, _, cx| {
            cx.stop_propagation();
            let _ = target.update(cx, |this, cx| this.open_mailbox_for_account(id, cx));
        }),
    ]
}

fn menu_button(id: i64, cx: &mut Context<OutlookAppView>) -> Button {
    Button::new(SharedString::from(format!("menu-{id}")))
        .ghost()
        .xsmall()
        .icon(Icon::empty().path("icons/ellipsis.svg"))
        .tooltip("More actions (Shift+F10)")
        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            cx.stop_propagation();
            this.open_account_menu(id, event.position(), window, cx);
        }))
}

fn healthy_cell(
    view: &OutlookAppView,
    account: &Account,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    let id = account.id;
    let selected = view.account_selection.contains(id);
    let muted = cx.theme().muted_foreground;
    let group: SharedString = format!("healthy-{id}").into();
    let accent = ui::color(ui::palette(cx).accent_text);
    let panel = ui::color(ui::palette(cx).control);
    let age = format!(
        "{} · {}",
        account.protocol.label(),
        format_relative_ts(account.last_checked_at)
    );
    let email: SharedString = account.email.clone().into();
    let age_group = group.clone();

    // The buttons sit over the age until the pointer is on the row or it is selected.
    let actions = div()
        .absolute()
        .right_0()
        .h_flex()
        .gap_1()
        .pl_2()
        .bg(if selected {
            ui::color(ui::palette(cx).selected)
        } else {
            panel
        })
        .children(
            row_actions(view, account, cx)
                .into_iter()
                .map(|b| b.xsmall()),
        )
        .child(menu_button(id, cx))
        .when(!selected, |el| {
            el.invisible().group_hover(group.clone(), |s| s.visible())
        });

    selectable_row(view, id, cx)
        .group(group)
        .relative()
        .h_flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .items_center()
        .gap_2()
        .px_2()
        .child(ui::status_dot(account.status, cx))
        .child(
            div()
                .id(("healthy-email", id as u64))
                .flex_1()
                .min_w_0()
                .truncate()
                .text_sm()
                .tooltip(move |window, cx| Tooltip::new(email.clone()).build(window, cx))
                .child(address(&account.email, cx)),
        )
        .child(
            // Hidden, not removed, while the buttons cover it: nothing moves.
            div()
                .flex_shrink_0()
                .text_xs()
                .text_color(muted)
                .map(|el| {
                    if selected {
                        el.invisible()
                    } else {
                        el.group_hover(age_group, |s| s.invisible())
                    }
                })
                .child(age),
        )
        .child(
            div()
                .w(px(28.))
                .flex_shrink_0()
                .text_xs()
                .text_right()
                .font_semibold()
                .text_color(accent)
                .font_family(cx.theme().mono_font_family.clone())
                .when(account.unread_count > 0, |el| {
                    el.child(account.unread_count.to_string())
                }),
        )
        .child(actions)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account_view::tests::account;

    #[::core::prelude::v1::test]
    fn healthy_accounts_pair_up_in_reading_order() {
        let a = account(1, "a@x.test", AccountStatus::Ok);
        let b = account(2, "b@x.test", AccountStatus::Ok);
        let c = account(3, "c@x.test", AccountStatus::Ok);
        let d = account(4, "d@x.test", AccountStatus::Error);

        assert_eq!(
            items(&[&d], &[&a, &b, &c], 2),
            vec![
                Item::NeedsHeader(1, false),
                Item::Needs(4),
                Item::HealthyHeader(3),
                Item::Healthy(1, Some(2)),
                Item::Healthy(3, None),
            ]
        );
        assert_eq!(items(&[], &[&a, &b], 1).len(), 3);
        assert!(items(&[], &[], 2).is_empty());
        // Without a healthy group the sort control moves to "Needs you".
        assert_eq!(items(&[&d], &[], 2)[0], Item::NeedsHeader(1, true));
    }
}
