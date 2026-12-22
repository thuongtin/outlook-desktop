use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::*;
use gpui_kit::*;
use outlook_core::AccountStatus;

use crate::keybindings::primary_mod_label;
use crate::palette::PaletteMode;
use crate::state::{NavTab, OutlookAppView};
use crate::ui;

pub fn render_sidebar(view: &OutlookAppView, cx: &mut Context<OutlookAppView>) -> AnyElement {
    let theme = cx.theme();
    let sidebar_bg = theme.sidebar;
    let border = theme.border;
    let fg = theme.foreground;
    let muted = theme.muted_foreground;
    let card_bg = theme.background;
    let hover_bg = theme.muted;

    let p = ui::palette(cx);
    let accent = ui::color(p.accent);
    let accent_text = ui::color(p.accent_text);
    let accent_soft = ui::color(p.selected);
    let ok_color = ui::color(p.ok.text);
    let unread_fill = ui::color(p.accent);
    let pill_fill = ui::color(p.control);
    let dot = |st: AccountStatus| ui::color(ui::status_tone(st, cx).text);
    let dots = [
        dot(AccountStatus::Ok),
        dot(AccountStatus::NotLoggedIn),
        dot(AccountStatus::LoggingIn),
        dot(AccountStatus::TokenExpired),
        dot(AccountStatus::LockedNeedsVerification),
        dot(AccountStatus::RateLimited),
        dot(AccountStatus::Error),
    ];

    let total_accounts = view.accounts.len();
    let total_unread: u32 = view.accounts.iter().map(|a| a.unread_count).sum();

    let count_status = |st: AccountStatus| view.accounts.iter().filter(|a| a.status == st).count();

    let nav_item = |id: &'static str,
                    icon_path: &'static str,
                    label: &'static str,
                    badge_count: Option<usize>,
                    tab: NavTab| {
        let active = view.active_tab == tab;
        let text_col = if active { accent_text } else { fg };
        let icon_col = if active { accent_text } else { muted };

        let mut row = div()
            .id(id)
            .h_flex()
            .items_center()
            .justify_between()
            .w_full()
            .px_2p5()
            .py_1p5()
            .rounded_md()
            .cursor_pointer()
            .text_sm()
            .text_color(text_col)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.active_tab = tab;
                if tab == NavTab::Search {
                    this.refresh_local_search(cx);
                } else if tab == NavTab::Mailbox {
                    this.refresh_mailbox_data();
                }
                cx.notify();
            }))
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(Icon::empty().path(icon_path).size_4().text_color(icon_col))
                    .child(if active {
                        div().font_semibold().child(label)
                    } else {
                        div().font_medium().child(label)
                    }),
            );

        if active {
            row = row.bg(accent_soft);
        } else {
            row = row.hover(move |s| s.bg(hover_bg));
        }

        if let Some(n) = badge_count.filter(|&n| n > 0) {
            // Only unread mail earns the accent fill.
            let (p_bg, p_fg): (Hsla, Hsla) = if tab == NavTab::Mailbox {
                (unread_fill, ui::color(0xFFFFFF))
            } else {
                (pill_fill, muted)
            };
            row = row.child(
                div()
                    .px_1p5()
                    .py_0p5()
                    .rounded_full()
                    .bg(p_bg)
                    .text_xs()
                    .font_semibold()
                    .text_color(p_fg)
                    .child(n.to_string()),
            );
        }

        row
    };

    let health_row = |label: &'static str, dot_color: Hsla, count: usize, status: AccountStatus| {
        div()
            .id(SharedString::from(format!("health-{}", status.as_str())))
            .h_flex()
            .items_center()
            .justify_between()
            .px_2()
            .py_0p5()
            .rounded_md()
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .text_xs()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.active_tab = NavTab::Accounts;
                this.status_filter = Some(status);
                this.sync_accounts_table(cx);
                cx.notify();
            }))
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(div().size(px(7.)).rounded_full().bg(dot_color))
                    .child(label),
            )
            .child(div().text_color(muted).child(count.to_string()))
    };

    let ratio = if view.max_threads > 0 {
        (view.active_threads as f32 / view.max_threads as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };

    div()
        .w(px(212.))
        .flex_shrink_0()
        .h_full()
        .min_h_0()
        .overflow_hidden()
        .bg(sidebar_bg)
        .border_r_1()
        .border_color(border)
        .child(
            div()
                .v_flex()
                .size_full()
                .overflow_y_scrollbar()
                .px_3()
                .py_2()
                .gap_1p5()
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .px_1()
                        .pb_1()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(22.))
                                .rounded_md()
                                .bg(accent)
                                .child(
                                    Icon::empty()
                                        .path("icons/mail.svg")
                                        .size(px(13.))
                                        .text_color(ui::color(0xFFFFFF)),
                                ),
                        )
                        .child(div().text_sm().font_semibold().child("Outlook Desktop")),
                )
                .child(
                    div()
                        .v_flex()
                        .gap_0p5()
                        .child(nav_item(
                            "nav-accounts",
                            "icons/users.svg",
                            "Accounts",
                            Some(total_accounts),
                            NavTab::Accounts,
                        ))
                        .child(nav_item(
                            "nav-mailbox",
                            "icons/mail.svg",
                            "Mailbox",
                            Some(total_unread as usize),
                            NavTab::Mailbox,
                        ))
                        .child(nav_item(
                            "nav-search",
                            "icons/search.svg",
                            "Search",
                            None,
                            NavTab::Search,
                        ))
                        .child(nav_item(
                            "nav-rules",
                            "icons/bell.svg",
                            "Rules",
                            None,
                            NavTab::Rules,
                        ))
                        .child(nav_item(
                            "nav-settings",
                            "icons/settings.svg",
                            "Settings",
                            None,
                            NavTab::Settings,
                        ))
                        .child(
                            div()
                                .id("sidebar-cmd-k")
                                .mt_1p5()
                                .h_flex()
                                .items_center()
                                .justify_between()
                                .w_full()
                                .px_2p5()
                                .py_1()
                                .rounded_md()
                                .bg(card_bg)
                                .border_1()
                                .border_color(border)
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_command_palette(PaletteMode::All, window, cx);
                                }))
                                .child(div().text_xs().text_color(muted).child("Quick Command..."))
                                .child(
                                    div()
                                        .px_1()
                                        .py_0p5()
                                        .rounded_sm()
                                        .bg(sidebar_bg)
                                        .text_xs()
                                        .font_semibold()
                                        .text_color(muted)
                                        .child(primary_mod_label("K")),
                                ),
                        ),
                )
                .child(div().h(px(1.)).w_full().bg(border))
                .child(
                    div()
                        .v_flex()
                        .gap_0p5()
                        .child(
                            div()
                                .px_2()
                                .pb_0p5()
                                .text_xs()
                                .font_semibold()
                                .text_color(muted)
                                .child("ACCOUNT HEALTH"),
                        )
                        .child(health_row(
                            "OK",
                            dots[0],
                            count_status(AccountStatus::Ok),
                            AccountStatus::Ok,
                        ))
                        .child(health_row(
                            "Not logged in",
                            dots[1],
                            count_status(AccountStatus::NotLoggedIn),
                            AccountStatus::NotLoggedIn,
                        ))
                        .child(health_row(
                            "Logging in",
                            dots[2],
                            count_status(AccountStatus::LoggingIn),
                            AccountStatus::LoggingIn,
                        ))
                        .child(health_row(
                            "Token expired",
                            dots[3],
                            count_status(AccountStatus::TokenExpired),
                            AccountStatus::TokenExpired,
                        ))
                        .child(health_row(
                            "Locked / Verify",
                            dots[4],
                            count_status(AccountStatus::LockedNeedsVerification),
                            AccountStatus::LockedNeedsVerification,
                        ))
                        .child(health_row(
                            "Rate limited",
                            dots[5],
                            count_status(AccountStatus::RateLimited),
                            AccountStatus::RateLimited,
                        ))
                        .child(health_row(
                            "Error",
                            dots[6],
                            count_status(AccountStatus::Error),
                            AccountStatus::Error,
                        )),
                )
                .child(div().h(px(1.)).w_full().bg(border))
                .child(
                    div()
                        .v_flex()
                        .p_2()
                        .rounded_lg()
                        .bg(card_bg)
                        .gap_1()
                        .child(div().text_xs().font_semibold().child("SCHEDULER"))
                        .child(div().text_xs().text_color(muted).child(
                            if view.settings.check_interval_minutes > 0 {
                                format!(
                                    "Auto-check: Every {}m",
                                    view.settings.check_interval_minutes
                                )
                            } else {
                                "Auto-check: Off".into()
                            },
                        ))
                        .child(div().text_xs().text_color(muted).child(format!(
                            "Threads: {} / {} active",
                            view.active_threads, view.max_threads
                        )))
                        .child(
                            div()
                                .h(px(5.))
                                .w_full()
                                .rounded_full()
                                .bg(sidebar_bg)
                                .child(div().h_full().w(relative(ratio)).rounded_full().bg(accent)),
                        ),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .p_2()
                        .rounded_lg()
                        .bg(card_bg)
                        .child(
                            Icon::empty()
                                .path("icons/shield-check.svg")
                                .size_4()
                                .text_color(ok_color),
                        )
                        .child(
                            div()
                                .v_flex()
                                .min_w_0()
                                .child(div().text_xs().font_semibold().child("Vault Protected"))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .truncate()
                                        .child(view.backend.vault_label()),
                                ),
                        ),
                ),
        )
        .into_any_element()
}
