use gpui_kit::component::button::*;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::table::DataTable;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use outlook_core::AccountStatus;

use crate::bridge::open_url_in_browser;
use crate::feedback::{Copied, error_toast};
use crate::state::{ActiveLoginBanner, OutlookAppView};
use crate::ui;
use crate::views::accounts_table::compact_email_width;
use crate::views::copy_button;

pub fn render_accounts_view(
    view: &OutlookAppView,
    window: &mut Window,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    let window_width = f32::from(window.viewport_size().width);
    let email_width = compact_email_width(window_width);
    let compact = email_width.is_some();
    view.accounts_table.update(cx, |table, cx| {
        if table.delegate_mut().set_email_width(email_width) {
            table.refresh(cx);
        }
    });
    let theme = cx.theme();
    let border = theme.border;
    let muted = theme.muted_foreground;

    let count_of = |s: AccountStatus| view.accounts.iter().filter(|a| a.status == s).count();
    let selected_count = view.accounts_table.read(cx).selected_row_count(cx);
    let visible_rows = view.accounts_table.read(cx).delegate().rows_len();

    let mut content = div()
        .v_flex()
        .size_full()
        .min_h_0()
        .overflow_hidden()
        .child(
            // Header toolbar
            ui::page_header(cx)
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .child(
                            ui::page_title(format!("Accounts ({})", view.accounts.len()))
                                .flex_shrink_0(),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(muted)
                                .child(if visible_rows != view.accounts.len() {
                                    format!("Showing {visible_rows}")
                                } else {
                                    if cfg!(target_os = "macos") {
                                        "Shift+Click / Cmd+A to multi-select".into()
                                    } else {
                                        "Shift+Click / Ctrl+A to multi-select".into()
                                    }
                                }),
                        ),
                )
                .child(
                    div()
                        .h_flex()
                        .flex_shrink_0()
                        .gap_2()
                        .child(
                            ui::toggle(
                                Button::new("btn-quick-add")
                                    .small()
                                    .label("+ Add / Sign In"),
                                view.show_quick_add,
                                cx,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_quick_add = !this.show_quick_add;
                                cx.notify();
                            })),
                        )
                        .child(
                            Button::new("btn-import-list")
                                .secondary()
                                .small()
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
                                .label("Check All Now")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.backend.trigger_check_all();
                                    window.push_notification(
                                        Notification::info("Checking all eligible accounts..."),
                                        cx,
                                    );
                                })),
                        ),
                ),
        );

    let surface = ui::color(ui::palette(cx).surface);
    if view.show_quick_add {
        content =
            content.child(
                div()
                    .h_flex()
                    .flex_shrink_0()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .px_5()
                    .py_3()
                    .bg(surface)
                    .border_b_1()
                    .border_color(border)
                    .child(div().flex_1().min_w(px(160.)).max_w(px(320.)).child(
                        Input::new(&view.quick_add_email_input).bg(crate::ui::field_fill(cx)),
                    ))
                    .child(
                        Button::new("btn-quick-browser")
                            .primary()
                            .small()
                            .label("Sign in (Browser)")
                            .on_click(cx.listener(|this, _, window, cx| {
                                let email = this.quick_add_email_input.read(cx).value().to_string();
                                match this.backend.add_single_account_for_login(&email) {
                                    Ok(acct) => {
                                        this.show_quick_add = false;
                                        this.refresh_from_store(cx);
                                        this.backend.start_browser_login(acct.id);
                                    }
                                    Err(err) => {
                                        window.push_notification(error_toast(err), cx);
                                    }
                                }
                            })),
                    )
                    .child(
                        Button::new("btn-quick-device")
                            .secondary()
                            .small()
                            .label("Sign in (Device Code)")
                            .on_click(cx.listener(|this, _, window, cx| {
                                let email = this.quick_add_email_input.read(cx).value().to_string();
                                match this.backend.add_single_account_for_login(&email) {
                                    Ok(acct) => {
                                        this.show_quick_add = false;
                                        this.refresh_from_store(cx);
                                        this.backend.start_device_code_login(acct.id);
                                    }
                                    Err(err) => {
                                        window.push_notification(error_toast(err), cx);
                                    }
                                }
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
                    ),
            );
    }

    if let Some(banner) = &view.active_login {
        content = content.child(render_login_banner(view, banner, cx));
    }

    let statuses: [(&'static str, &'static str, Option<AccountStatus>); 7] = [
        ("pill-all", "All", None),
        ("pill-ok", "OK", Some(AccountStatus::Ok)),
        (
            "pill-not-logged",
            "Not logged in",
            Some(AccountStatus::NotLoggedIn),
        ),
        ("pill-expired", "Expired", Some(AccountStatus::TokenExpired)),
        (
            "pill-locked",
            "Locked",
            Some(AccountStatus::LockedNeedsVerification),
        ),
        (
            "pill-rate",
            "Rate limited",
            Some(AccountStatus::RateLimited),
        ),
        ("pill-err", "Error", Some(AccountStatus::Error)),
    ];
    let entries: Vec<_> = statuses
        .into_iter()
        .map(|(id, name, filter)| {
            let n = filter.map_or(view.accounts.len(), count_of);
            (id, format!("{name} ({n})"), filter)
        })
        .collect();

    // Seven pills do not fit a narrow window on one line, so they fold into
    // a menu there.
    let filters: AnyElement = if compact {
        let current = entries
            .iter()
            .find(|(_, _, filter)| *filter == view.status_filter)
            .map_or_else(String::new, |(_, label, _)| label.clone());
        let target = cx.entity().downgrade();
        let selected = view.status_filter;
        Button::new("status-filter")
            .secondary()
            .small()
            .label(format!("Status: {current}"))
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for (_, label, filter) in entries.clone() {
                    let target = target.clone();
                    menu = menu.item(
                        PopupMenuItem::new(label)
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
            .into_any_element()
    } else {
        let mut pills = div().h_flex().gap_0p5();
        for (id, label, filter) in entries {
            let pill = Button::new(id).xsmall().h_6().px_1p5().label(label);
            pills = pills.child(
                ui::segment(pill, view.status_filter == filter, cx).on_click(
                    cx.listener(move |this, _, _, cx| this.set_status_filter(filter, cx)),
                ),
            );
        }
        pills.into_any_element()
    };

    // Filter row
    content = content.child(
        div()
            .h_flex()
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .px_5()
            .py_2()
            .gap_2()
            .border_b_1()
            .border_color(border)
            .child(div().flex_shrink_0().child(filters))
            .child(
                div().flex_1().min_w_0().max_w(px(210.)).child(
                    Input::new(&view.account_filter_input)
                        .small()
                        .bg(crate::ui::field_fill(cx)),
                ),
            ),
    );

    // Multi-select bulk actions bar (appears when 2+ rows are selected via Shift/Cmd+Click or Cmd+A)
    if selected_count > 1 {
        let p = ui::palette(cx);
        let (accent_bg, accent_text) = (ui::color(p.selected), ui::color(p.accent_text));
        content = content.child(
            div()
                .h_flex()
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .px_5()
                .py_2()
                .bg(accent_bg)
                .border_b_1()
                .border_color(border)
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(accent_text)
                        .child(format!("{selected_count} accounts selected")),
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
                                    if !ids.is_empty() {
                                        let n = ids.len();
                                        this.backend.trigger_check_accounts(ids);
                                        window.push_notification(
                                            Notification::info(format!(
                                                "Checking {n} selected accounts..."
                                            )),
                                            cx,
                                        );
                                    }
                                })),
                        )
                        .child(
                            Button::new("bulk-signout")
                                .small()
                                .secondary()
                                .label("Sign Out")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let ids = this.selected_account_ids(cx);
                                    if !ids.is_empty() {
                                        let n = ids.len();
                                        this.backend.sign_out_accounts(&ids);
                                        this.accounts_table
                                            .update(cx, |t, cx| t.clear_selection(cx));
                                        window.push_notification(
                                            Notification::info(format!("Signed out {n} accounts")),
                                            cx,
                                        );
                                    }
                                })),
                        )
                        .child(
                            Button::new("bulk-delete")
                                .small()
                                .danger()
                                .label("Delete")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let ids = this.selected_account_ids(cx);
                                    if !ids.is_empty() {
                                        let n = ids.len();
                                        this.backend.delete_accounts(&ids);
                                        this.accounts_table
                                            .update(cx, |t, cx| t.clear_selection(cx));
                                        window.push_notification(
                                            Notification::warning(format!("Deleted {n} accounts")),
                                            cx,
                                        );
                                    }
                                })),
                        )
                        .child(
                            Button::new("bulk-clear")
                                .small()
                                .ghost()
                                .label("Clear")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.accounts_table
                                        .update(cx, |t, cx| t.clear_selection(cx));
                                    cx.notify();
                                })),
                        ),
                ),
        );
    }

    // Virtualized GPUI Kit DataTable (supports 1,000,000+ rows & O(1) Select All)
    content
        .child(
            div().flex_1().min_h_0().w_full().px_3().py_1().child(
                DataTable::new(&view.accounts_table)
                    .stripe(false)
                    .bordered(false),
            ),
        )
        .into_any_element()
}

fn render_login_banner(
    view: &OutlookAppView,
    banner: &ActiveLoginBanner,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    let theme = cx.theme().clone();
    let border = theme.border;
    let secondary = ui::color(ui::palette(cx).surface);

    match banner {
        ActiveLoginBanner::Browser {
            account_id,
            email,
            authorize_url,
        } => {
            let aid = *account_id;
            let url = authorize_url.clone();
            div()
                .h_flex()
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .px_5()
                .py_3()
                .bg(secondary)
                .border_b_1()
                .border_color(border)
                .child(
                    div()
                        .v_flex()
                        .child(
                            div()
                                .text_sm()
                                .font_semibold()
                                .child(format!("Waiting for browser sign-in: {email}")),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("Complete Microsoft OAuth2 in your system browser (PKCE S256 on localhost)."),
                        ),
                )
                .child(
                    div()
                        .h_flex()
                        .gap_2()
                        .child(
                            Button::new("banner-reopen")
                                .secondary()
                                .small()
                                .label("Open Browser Again")
                                .on_click(move |_, _, _| open_url_in_browser(&url)),
                        )
                        .child(
                            Button::new("banner-cancel")
                                .ghost()
                                .small()
                                .label("Cancel")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.backend.cancel_login(aid);
                                    this.active_login = None;
                                    cx.notify();
                                })),
                        ),
                )
                .into_any_element()
        }
        ActiveLoginBanner::DeviceCode {
            account_id,
            email,
            challenge,
        } => {
            let aid = *account_id;
            let code = challenge.user_code.clone();
            let copied = view.copy_feedback.is(Copied::DeviceCode(aid));
            let uri = challenge.verification_uri.clone();
            div()
                .h_flex()
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .px_5()
                .py_3()
                .bg(secondary)
                .border_b_1()
                .border_color(border)
                .child(
                    div()
                        .v_flex()
                        .child(div().text_sm().font_semibold().child(format!(
                            "Device Code sign-in for {email}: code {}",
                            challenge.user_code
                        )))
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(format!(
                                    "Open {} and enter the code above.",
                                    challenge.verification_uri
                                )),
                        ),
                )
                .child(
                    div()
                        .h_flex()
                        .gap_2()
                        .child(
                            copy_button("dc-copy", "Copy Code", copied)
                                .secondary()
                                .small()
                                .min_w(px(112.))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(code.clone()));
                                    this.flash_copied(Copied::DeviceCode(aid), cx);
                                })),
                        )
                        .child(
                            Button::new("dc-open")
                                .primary()
                                .small()
                                .label("Open Verification Page")
                                .on_click(move |_, _, _| open_url_in_browser(&uri)),
                        )
                        .child(
                            Button::new("dc-cancel")
                                .ghost()
                                .small()
                                .label("Cancel")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.backend.cancel_login(aid);
                                    this.active_login = None;
                                    cx.notify();
                                })),
                        ),
                )
                .into_any_element()
        }
    }
}
