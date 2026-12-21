use gpui_kit::component::button::*;
use gpui_kit::component::input::Input;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::table::DataTable;
use gpui_kit::component::*;
use gpui_kit::*;
use outlook_core::AccountStatus;

use crate::bridge::open_url_in_browser;
use crate::state::{ActiveLoginBanner, OutlookAppView};

pub fn render_accounts_view(
    view: &OutlookAppView,
    _window: &mut Window,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    let theme = cx.theme();
    let border = theme.border;
    let muted = theme.muted_foreground;
    let secondary = theme.secondary;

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
            div()
                .h_flex()
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .h(px(52.))
                .px_5()
                .border_b_1()
                .border_color(border)
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_base()
                                .font_semibold()
                                .child(format!("Accounts ({})", view.accounts.len())),
                        )
                        .child(div().text_xs().text_color(muted).child(
                            if visible_rows != view.accounts.len() {
                                format!("Showing {visible_rows}")
                            } else {
                                "Shift+Click / Cmd+A to multi-select".into()
                            },
                        )),
                )
                .child(
                    div()
                        .h_flex()
                        .gap_2()
                        .child(
                            Button::new("btn-quick-add")
                                .outline()
                                .small()
                                .label("+ Add / Sign In")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.show_quick_add = !this.show_quick_add;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("btn-import-list")
                                .outline()
                                .small()
                                .label("Import List...")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.show_import_modal = true;
                                    this.recompute_import_preview(cx);
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("btn-check-all")
                                .primary()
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

    if view.show_quick_add {
        content = content.child(
            div()
                .h_flex()
                .flex_shrink_0()
                .items_center()
                .gap_2()
                .px_5()
                .py_3()
                .bg(secondary)
                .border_b_1()
                .border_color(border)
                .child(
                    div()
                        .w(px(280.))
                        .child(Input::new(&view.quick_add_email_input)),
                )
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
                                    window.push_notification(Notification::error(err), cx);
                                }
                            }
                        })),
                )
                .child(
                    Button::new("btn-quick-device")
                        .outline()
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
                                    window.push_notification(Notification::error(err), cx);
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
        content = content.child(render_login_banner(banner, cx));
    }

    let status_pill = |id: &'static str, label: String, filter: Option<AccountStatus>| {
        let active = view.status_filter == filter;
        let mut b = Button::new(id).small().label(label);
        if active {
            b = b.primary();
        } else {
            b = b.ghost();
        }
        b.on_click(cx.listener(move |this, _, _, cx| {
            this.status_filter = filter;
            this.sync_accounts_table(cx);
            cx.notify();
        }))
    };

    // Filter row
    content = content.child(
        div()
            .h_flex()
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .px_5()
            .py_2p5()
            .gap_2()
            .border_b_1()
            .border_color(border)
            .child(
                div()
                    .h_flex()
                    .flex_wrap()
                    .gap_1()
                    .child(status_pill(
                        "pill-all",
                        format!("All ({})", view.accounts.len()),
                        None,
                    ))
                    .child(status_pill(
                        "pill-ok",
                        format!("OK ({})", count_of(AccountStatus::Ok)),
                        Some(AccountStatus::Ok),
                    ))
                    .child(status_pill(
                        "pill-not-logged",
                        format!("Not logged in ({})", count_of(AccountStatus::NotLoggedIn)),
                        Some(AccountStatus::NotLoggedIn),
                    ))
                    .child(status_pill(
                        "pill-expired",
                        format!("Expired ({})", count_of(AccountStatus::TokenExpired)),
                        Some(AccountStatus::TokenExpired),
                    ))
                    .child(status_pill(
                        "pill-locked",
                        format!(
                            "Locked ({})",
                            count_of(AccountStatus::LockedNeedsVerification)
                        ),
                        Some(AccountStatus::LockedNeedsVerification),
                    ))
                    .child(status_pill(
                        "pill-rate",
                        format!("Rate limited ({})", count_of(AccountStatus::RateLimited)),
                        Some(AccountStatus::RateLimited),
                    ))
                    .child(status_pill(
                        "pill-err",
                        format!("Error ({})", count_of(AccountStatus::Error)),
                        Some(AccountStatus::Error),
                    )),
            )
            .child(
                div()
                    .w(px(210.))
                    .flex_shrink_0()
                    .child(Input::new(&view.account_filter_input).small()),
            ),
    );

    // Multi-select bulk actions bar (appears when 2+ rows are selected via Shift/Cmd+Click or Cmd+A)
    if selected_count > 1 {
        let accent_bg: Hsla = hsla(210. / 360., 0.90, 0.40, 0.08);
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
                        .text_color(rgb(0x0A66C2))
                        .child(format!("{selected_count} accounts selected")),
                )
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            Button::new("bulk-check")
                                .xsmall()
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
                                .xsmall()
                                .outline()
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
                                .xsmall()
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
                                .xsmall()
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
                    .stripe(true)
                    .bordered(false),
            ),
        )
        .into_any_element()
}

fn render_login_banner(banner: &ActiveLoginBanner, cx: &mut Context<OutlookAppView>) -> AnyElement {
    let theme = cx.theme();
    let border = theme.border;
    let secondary = theme.secondary;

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
                                .outline()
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
                            Button::new("dc-copy")
                                .outline()
                                .small()
                                .label("Copy Code")
                                .on_click(move |_, window, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(code.clone()));
                                    window.push_notification(
                                        Notification::success("Device code copied"),
                                        cx,
                                    );
                                }),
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
