use gpui_kit::component::button::*;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::account_view::{STATUSES, StatusFilter};
use crate::feedback::error_toast;
use crate::state::OutlookAppView;
use crate::ui;
use crate::views::accounts_actions::*;
use crate::views::accounts_rows;

/// Below this window width the status column folds into a menu in the header.
const STATUS_COLUMN_FROM: f32 = 1000.;

pub fn render_accounts_view(
    view: &mut OutlookAppView,
    window: &mut Window,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    let window_width = f32::from(window.viewport_size().width);
    view.account_columns = accounts_rows::columns_for(window_width);
    if view.focus_handle.is_focused(window) {
        view.accounts_focus.focus(window, cx);
    }
    let column = window_width >= STATUS_COLUMN_FROM;

    let body = div()
        .v_flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .child(header(view, !column, cx))
        .when(view.show_quick_add, |el| el.child(quick_add(view, cx)))
        .when(view.account_selection.len() > 1, |el| {
            el.child(bulk_bar(view, cx))
        })
        .child(
            div()
                .flex_1()
                .min_h_0()
                .px_5()
                .pb_3()
                .child(accounts_rows::render_list(view, window_width, cx)),
        );

    div()
        .id("accounts-screen")
        .key_context(CTX_ACCOUNTS)
        .track_focus(&view.accounts_focus)
        .on_action(cx.listener(|this, _: &AccountUp, _, cx| this.step_account(-1, false, cx)))
        .on_action(cx.listener(|this, _: &AccountDown, _, cx| this.step_account(1, false, cx)))
        .on_action(cx.listener(|this, _: &AccountExtendUp, _, cx| this.step_account(-1, true, cx)))
        .on_action(cx.listener(|this, _: &AccountExtendDown, _, cx| this.step_account(1, true, cx)))
        .on_action(cx.listener(|this, _: &AccountSelectAll, _, cx| this.select_all_accounts(cx)))
        .on_action(
            cx.listener(|this, _: &AccountPrimary, _, cx| this.run_primary_account_action(cx)),
        )
        .on_action(cx.listener(|this, _: &AccountOpenMailbox, _, cx| this.open_cursor_mailbox(cx)))
        .on_action(
            cx.listener(|this, _: &AccountMenu, window, cx| this.open_cursor_menu(window, cx)),
        )
        .h_flex()
        .items_stretch()
        .size_full()
        .min_h_0()
        .overflow_hidden()
        .when(column, |el| el.child(status_column(view, cx)))
        .child(body)
        .when_some(view.row_menu.as_ref(), |el, row_menu| {
            el.child(
                deferred(
                    anchored()
                        .position(row_menu.position)
                        .snap_to_window_with_margin(px(8.))
                        .child(row_menu.menu.clone()),
                )
                .with_priority(1),
            )
        })
        .into_any_element()
}

fn filter_entries(view: &OutlookAppView) -> Vec<(StatusFilter, &'static str, usize)> {
    std::iter::once((StatusFilter::All, "All accounts"))
        .chain(
            STATUSES
                .into_iter()
                .map(|s| (StatusFilter::Only(s), s.label())),
        )
        .map(|(filter, label)| (filter, label, filter.count(&view.accounts)))
        .collect()
}

fn status_column(view: &OutlookAppView, cx: &mut Context<OutlookAppView>) -> AnyElement {
    let p = ui::palette(cx);
    let muted = cx.theme().muted_foreground;
    let mono = cx.theme().mono_font_family.clone();
    let mut list = div().v_flex().flex_1().min_h_0().gap_0p5().p_2();
    for (ix, (filter, label, count)) in filter_entries(view).into_iter().enumerate() {
        let selected = view.status_filter == filter;
        let row = ui::list_row(div().id(("status-filter-row", ix)), selected, cx)
            .h_flex()
            .h(px(36.))
            .flex_shrink_0()
            .items_center()
            .gap_2()
            .px_3()
            .text_sm()
            .when(selected, |el| el.font_semibold())
            .map(|el| match filter {
                StatusFilter::Only(status) => el.child(ui::status_dot(status, cx)),
                StatusFilter::All | StatusFilter::Issues => el.child(div().w(px(7.))),
            })
            .child(div().flex_1().min_w_0().truncate().child(label))
            .child(
                div()
                    .font_family(mono.clone())
                    .text_xs()
                    .text_color(muted)
                    .child(count.to_string()),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.set_status_filter(filter, cx)));
        list = list.child(row);
    }

    let auto = match view.settings.check_interval_minutes {
        0 => "Auto-check off".to_owned(),
        minutes => format!("Auto-check every {minutes}m"),
    };
    div()
        .v_flex()
        .w(px(244.))
        .flex_shrink_0()
        .h_full()
        .bg(ui::color(p.chrome))
        .border_r_1()
        .border_color(ui::color(p.border))
        .child(list)
        .child(
            div()
                .h_flex()
                .gap_2()
                .items_center()
                .px_4()
                .py_3()
                .child(
                    Icon::empty()
                        .path("icons/shield-check.svg")
                        .size_4()
                        .text_color(ui::color(p.ok.text)),
                )
                .child(
                    div()
                        .v_flex()
                        .min_w_0()
                        .text_xs()
                        .child(div().font_medium().child(view.backend.vault_label()))
                        .child(div().text_color(muted).child(auto))
                        .child(div().text_color(muted).child(format!(
                            "Threads: {} / {} active",
                            view.active_threads, view.max_threads
                        ))),
                ),
        )
        .into_any_element()
}

fn header(view: &OutlookAppView, folded: bool, cx: &mut Context<OutlookAppView>) -> Div {
    let muted = cx.theme().muted_foreground;
    let shown = view.account_order(cx).len();
    let total = view.accounts.len();
    let count = if shown == total {
        total.to_string()
    } else {
        format!("{shown} of {total}")
    };

    let filter_menu = folded.then(|| {
        let entries = filter_entries(view);
        let selected = view.status_filter;
        let current = entries
            .iter()
            .find(|(filter, ..)| *filter == selected)
            .map_or("All accounts", |(_, label, _)| *label);
        let target = cx.entity().downgrade();
        Button::new("status-filter")
            .secondary()
            .small()
            .h(px(30.))
            .label(current)
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for (filter, label, n) in entries.clone() {
                    let target = target.clone();
                    menu = menu.item(
                        PopupMenuItem::new(format!("{label} ({n})"))
                            .checked(filter == selected)
                            .on_click(move |_, _, cx| {
                                let _ = target.update(cx, |this, cx| {
                                    this.set_status_filter(filter, cx);
                                });
                            }),
                    );
                }
                menu
            })
    });

    ui::page_header(cx)
        .flex_wrap()
        // The actions wrap to a second line in a narrow window.
        .h_auto()
        .min_h(px(58.))
        .py_2()
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .child(ui::page_title("Accounts"))
                .child(div().text_sm().text_color(muted).child(count))
                .children(filter_menu),
        )
        .child(
            div()
                .h_flex()
                .flex_1()
                .justify_end()
                .items_center()
                .gap_2()
                .child(
                    div().flex_1().min_w(px(120.)).max_w(px(220.)).child(
                        Input::new(&view.account_filter_input)
                            .small()
                            .bg(ui::field_fill(cx)),
                    ),
                )
                .child(
                    ui::toggle(
                        Button::new("btn-quick-add")
                            .small()
                            .h(px(30.))
                            .label("Add / Sign In"),
                        view.show_quick_add,
                        cx,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.show_quick_add = !this.show_quick_add;
                        if this.show_quick_add {
                            this.quick_add_email_input
                                .update(cx, |inp, cx| inp.focus(window, cx));
                        }
                        cx.notify();
                    })),
                )
                .child(
                    Button::new("btn-import-list")
                        .secondary()
                        .small()
                        .h(px(30.))
                        .label("Import List...")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_import_modal(window, cx);
                        })),
                )
                .child(
                    Button::new("btn-check-all")
                        // The quick-add bar brings its own primary action.
                        .map(|b| {
                            if view.show_quick_add {
                                b.secondary()
                            } else {
                                b.primary()
                            }
                        })
                        .small()
                        .h(px(30.))
                        .label("Check All Now")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.backend.trigger_check_all();
                            window.push_notification(
                                Notification::info("Checking all eligible accounts..."),
                                cx,
                            );
                        })),
                ),
        )
}

fn quick_add_login(
    view: &mut OutlookAppView,
    device: bool,
    window: &mut Window,
    cx: &mut Context<OutlookAppView>,
) {
    let email = view.quick_add_email_input.read(cx).value().to_string();
    match view.backend.add_single_account_for_login(&email) {
        Ok(account) => {
            view.show_quick_add = false;
            view.refresh_from_store(cx);
            if device {
                view.backend.start_device_code_login(account.id);
            } else {
                view.backend.start_browser_login(account.id);
            }
        }
        Err(err) => {
            window.push_notification(error_toast(err), cx);
        }
    }
}

fn quick_add(view: &OutlookAppView, cx: &mut Context<OutlookAppView>) -> Div {
    let p = ui::palette(cx);
    div()
        .h_flex()
        .flex_shrink_0()
        .flex_wrap()
        .items_center()
        .gap_2()
        .px_5()
        .py_3()
        .bg(ui::color(p.surface))
        .border_b_1()
        .border_color(ui::color(p.border))
        .child(
            div()
                .flex_1()
                .min_w(px(160.))
                .max_w(px(320.))
                .child(Input::new(&view.quick_add_email_input).bg(ui::field_fill(cx))),
        )
        .child(
            Button::new("btn-quick-browser")
                .primary()
                .small()
                .label("Sign in (Browser)")
                .on_click(cx.listener(|this, _, window, cx| {
                    quick_add_login(this, false, window, cx);
                })),
        )
        .child(
            Button::new("btn-quick-device")
                .secondary()
                .small()
                .label("Sign in (Device Code)")
                .on_click(cx.listener(|this, _, window, cx| {
                    quick_add_login(this, true, window, cx);
                })),
        )
        .child(
            Button::new("btn-quick-close")
                .ghost()
                .small()
                .label("Cancel")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.show_quick_add = false;
                    cx.notify();
                })),
        )
}

fn bulk_bar(view: &OutlookAppView, cx: &mut Context<OutlookAppView>) -> Div {
    let p = ui::palette(cx);
    div()
        .h_flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .px_5()
        .py_2()
        .bg(ui::color(p.selected))
        .border_b_1()
        .border_color(ui::color(p.border))
        .child(
            div()
                .text_xs()
                .font_semibold()
                .text_color(ui::color(p.accent_text))
                .child(format!(
                    "{} accounts selected",
                    view.account_selection.len()
                )),
        )
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_1p5()
                .child(
                    Button::new("bulk-check")
                        .small()
                        .primary()
                        .label("Check Selected")
                        .on_click(cx.listener(|this, _, window, cx| {
                            let ids = this.selected_account_ids(cx);
                            if ids.is_empty() {
                                return;
                            }
                            let n = ids.len();
                            this.backend.trigger_check_accounts(ids);
                            window.push_notification(
                                Notification::info(format!("Checking {n} selected accounts...")),
                                cx,
                            );
                        })),
                )
                .child(
                    Button::new("bulk-signout")
                        .small()
                        .secondary()
                        .label("Sign Out")
                        .on_click(cx.listener(|this, _, window, cx| {
                            let ids = this.selected_account_ids(cx);
                            if ids.is_empty() {
                                return;
                            }
                            let n = ids.len();
                            this.backend.sign_out_accounts(&ids);
                            this.account_selection.clear();
                            window.push_notification(
                                Notification::info(format!("Signed out {n} accounts")),
                                cx,
                            );
                        })),
                )
                .child(
                    Button::new("bulk-delete")
                        .small()
                        .danger()
                        .label("Delete")
                        .on_click(cx.listener(|this, _, window, cx| {
                            let ids = this.selected_account_ids(cx);
                            this.ask_delete_accounts(ids, window, cx);
                        })),
                )
                .child(
                    Button::new("bulk-clear")
                        .small()
                        .ghost()
                        .label("Clear")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.account_selection.clear();
                            cx.notify();
                        })),
                ),
        )
}
