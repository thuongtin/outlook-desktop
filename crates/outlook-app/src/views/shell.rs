//! The frame around every screen: the top bar with the command box, the icon
//! rail and the sign-in banner.

use gpui_kit::component::button::*;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use outlook_core::AccountStatus;

use crate::bridge::open_url_in_browser;
use crate::feedback::Copied;
use crate::keybindings::primary_mod_label;
use crate::palette::PaletteMode;
use crate::state::{ActiveLoginBanner, NavTab, OutlookAppView};
use crate::ui;
use crate::views::copy_button;

pub const TOP_BAR_H: f32 = 48.;
pub const RAIL_W: f32 = 60.;

impl OutlookAppView {
    /// Where a dialog layer starts to take the mouse: below the title bar when
    /// the window controls are drawn in it, and at the top otherwise.
    pub fn overlay_top(&self) -> Pixels {
        if self.draws_window_controls {
            px(TOP_BAR_H)
        } else {
            px(0.)
        }
    }

    /// Whether the title bar buttons need their own cover, because the open
    /// dialog layer stops below them.
    fn covers_title_bar_buttons(&self) -> bool {
        self.draws_window_controls
            && (self.import_modal.open || self.palette.open || self.pending_delete.is_some())
    }
}

/// Takes the mouse from the title bar button under it. A press closes the
/// palette, as a press anywhere else outside it does.
fn button_cover(cx: &mut Context<OutlookAppView>) -> Div {
    div().absolute().inset_0().occlude().on_mouse_down(
        MouseButton::Left,
        cx.listener(|this, _, window, cx| {
            // The press must not start a window move.
            window.prevent_default();
            if this.palette.open {
                this.close_command_palette(window, cx);
            }
        }),
    )
}

pub fn render_top_bar(
    view: &OutlookAppView,
    window: &Window,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    let p = ui::palette(cx);
    let muted = cx.theme().muted_foreground;

    let width = f32::from(window.viewport_size().width);
    let covered = view.covers_title_bar_buttons();
    let command_cover = covered.then(|| button_cover(cx));
    let check_cover = covered.then(|| button_cover(cx));

    let command_box = div()
        .id("command-box")
        .debug_selector(|| "command-box".into())
        .occlude()
        .h_flex()
        .w(px((width - 360.).clamp(112., 480.)))
        .min_w_0()
        .h(px(30.))
        .items_center()
        .gap_2()
        .px_2p5()
        .rounded(px(8.))
        .cursor_pointer()
        .bg(ui::color(p.canvas))
        .border_1()
        .border_color(ui::color(p.border))
        .text_sm()
        .font_normal()
        .text_color(muted)
        .hover(move |s| s.border_color(ui::color(p.control_border)))
        // The press must not start a window move.
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .on_click(cx.listener(|this, _, window, cx| {
            this.open_command_palette(PaletteMode::All, window, cx);
        }))
        .child(Icon::empty().path("icons/search.svg").size_4())
        .child(div().flex_1().min_w_0().truncate().child(if width < 840. {
            "Commands"
        } else {
            "Accounts, folders and actions  ·  / Search mail"
        }))
        .child(ui::keycap(primary_mod_label("K"), cx))
        .children(command_cover);

    let scheduler = scheduler_line(view);
    let check_all = (view.active_tab != NavTab::Accounts).then(|| {
        div()
            .occlude()
            .debug_selector(|| "check-all".into())
            .child(
                Button::new("top-check-all")
                    .ghost()
                    .small()
                    .h(px(30.))
                    .text_color(muted)
                    .icon(Icon::empty().path("icons/refresh-cw.svg"))
                    .when(width >= 580., |el| el.label("Check all"))
                    .tooltip(scheduler)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.backend.trigger_check_all();
                        window.push_notification(
                            Notification::info("Checking all eligible accounts..."),
                            cx,
                        );
                    })),
            )
            .children(check_cover)
    });

    let bar = TitleBar::new()
        .h(px(TOP_BAR_H))
        .bg(ui::color(p.chrome))
        .border_color(ui::color(p.border))
        .child({
            let content = div().h_flex().size_full().items_center().gap_3();
            content.child(div().flex_1()).child(command_box).child(
                div()
                    .h_flex()
                    .flex_1()
                    .justify_end()
                    .pr_3()
                    // Balances the room kept for the traffic lights, so the
                    // command box stays in the middle of the window.
                    .when(cfg!(target_os = "macos"), |el| el.flex_basis(px(80.)))
                    .children(check_all),
            )
        });

    let frame = div().flex_shrink_0();
    // TitleBar allocates the Windows controls outside its content slot.
    // Probe the full frame so the close-button location is actually sampled.
    #[cfg(test)]
    let frame = frame.child(super::overlay_blocking_tests::title_bar_probe());
    frame
        // The title bar is reachable while a dialog is open: a press on it must
        // not move the keyboard out of the dialog to the app behind.
        .when(covered, |el| {
            el.on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        })
        .child(bar)
        .into_any_element()
}

/// The scheduler settings and load, as one line of hover text.
pub fn scheduler_line(view: &OutlookAppView) -> SharedString {
    let auto = match view.settings.check_interval_minutes {
        0 => "Auto-check off".to_owned(),
        minutes => format!("Auto-check every {minutes}m"),
    };
    format!(
        "{auto} · Threads: {} / {} active",
        view.active_threads, view.max_threads
    )
    .into()
}

pub fn render_rail(view: &OutlookAppView, cx: &mut Context<OutlookAppView>) -> AnyElement {
    let p = ui::palette(cx);
    let unread: u32 = view.accounts.iter().map(|a| a.unread_count).sum();
    let attention = view
        .accounts
        .iter()
        .filter(|a| a.status != AccountStatus::Ok)
        .count();

    let unread_badge = (unread > 0).then(|| (badge_text(unread as usize), p.accent, 0xFFFFFF));
    let attention_badge =
        (attention > 0).then(|| (badge_text(attention), p.code.fill, p.code.text));

    div()
        .v_flex()
        .w(px(RAIL_W))
        .h_full()
        .flex_shrink_0()
        .items_center()
        .gap_1p5()
        .py_2()
        .bg(ui::color(p.chrome))
        .border_r_1()
        .border_color(ui::color(p.border))
        .child(rail_item(
            view,
            NavTab::Mailbox,
            "icons/mail.svg",
            if unread > 0 {
                format!("Mailbox · {unread} unread")
            } else {
                "Mailbox".to_owned()
            },
            unread_badge,
            cx,
        ))
        .child(rail_item(
            view,
            NavTab::Accounts,
            "icons/users.svg",
            format!(
                "Accounts · {} total, {attention} need you",
                view.accounts.len()
            ),
            attention_badge,
            cx,
        ))
        .child(rail_item(
            view,
            NavTab::Search,
            "icons/search.svg",
            "Search".to_owned(),
            None,
            cx,
        ))
        .child(rail_item(
            view,
            NavTab::Rules,
            "icons/bell.svg",
            "Rules".to_owned(),
            None,
            cx,
        ))
        .child(div().flex_1())
        .child(rail_item(
            view,
            NavTab::Settings,
            "icons/settings.svg",
            "Settings".to_owned(),
            None,
            cx,
        ))
        .into_any_element()
}

/// A rail badge stays small enough to leave its icon visible.
fn badge_text(count: usize) -> String {
    if count > 99 {
        "99+".to_owned()
    } else {
        count.to_string()
    }
}

fn rail_item(
    view: &OutlookAppView,
    tab: NavTab,
    icon: &'static str,
    tooltip: String,
    badge: Option<(String, u32, u32)>,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    let p = ui::palette(cx);
    let active = view.active_tab == tab;
    let label = match tab {
        NavTab::Mailbox => "Mail",
        NavTab::Accounts => "Accounts",
        NavTab::Search => "Search",
        NavTab::Rules => "Rules",
        NavTab::Settings => "Settings",
    };
    let tooltip: SharedString = tooltip.into();
    let tint = if active { p.accent_text } else { p.text_muted };
    div()
        .id(("rail", tab as usize))
        .relative()
        .v_flex()
        .w(px(54.))
        .h(px(48.))
        .gap_0p5()
        .items_center()
        .justify_center()
        .rounded(px(10.))
        .cursor_pointer()
        .map(|el| {
            if active {
                el.bg(ui::color(p.selected))
            } else {
                el.hover(move |s| s.bg(ui::color(p.control)))
            }
        })
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.focus_handle.focus(window, cx);
            this.show_tab(tab, cx);
        }))
        .child(
            Icon::empty()
                .path(icon)
                .size_5()
                .text_color(ui::color(tint)),
        )
        .child(
            div()
                .text_size(px(11.))
                .text_color(ui::color(tint))
                .when(active, |el| el.font_semibold())
                .child(label),
        )
        .when_some(badge, |el, (count, fill, text)| {
            el.child(
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .px_1()
                    .rounded_full()
                    .bg(ui::color(fill))
                    .text_color(ui::color(text))
                    .text_size(px(10.))
                    .font_semibold()
                    .child(count),
            )
        })
        .into_any_element()
}

impl OutlookAppView {
    /// Switching screens refreshes what the screen reads from the store.
    pub fn show_tab(&mut self, tab: NavTab, cx: &mut Context<Self>) {
        self.active_tab = tab;
        if tab == NavTab::Search {
            self.refresh_local_search(cx);
        } else if tab == NavTab::Mailbox {
            self.refresh_mailbox_data();
        }
        cx.notify();
    }
}

fn banner_frame(cx: &App) -> Div {
    let p = ui::palette(cx);
    div()
        .h_flex()
        .flex_shrink_0()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_3()
        .mx_3()
        .mt_2()
        .px_4()
        .py_2p5()
        .rounded(px(ui::theme::RADIUS_LG as f32))
        .bg(ui::color(p.surface))
        .border_1()
        .border_color(ui::color(p.border))
}

fn cancel_button(id: &'static str, account_id: i64, cx: &mut Context<OutlookAppView>) -> Button {
    Button::new(id)
        .ghost()
        .small()
        .label("Cancel")
        .on_click(cx.listener(move |this, _, _, cx| {
            this.backend.cancel_login(account_id);
            this.active_login = None;
            cx.notify();
        }))
}

pub fn render_login_banner(
    view: &OutlookAppView,
    cx: &mut Context<OutlookAppView>,
) -> Option<AnyElement> {
    let muted = cx.theme().muted_foreground;
    let element = match view.active_login.as_ref()? {
        ActiveLoginBanner::Browser {
            account_id,
            email,
            authorize_url,
        } => {
            let url = authorize_url.clone();
            banner_frame(cx)
                .child(
                    div()
                        .v_flex()
                        .min_w_0()
                        .child(
                            div()
                                .text_sm()
                                .font_semibold()
                                .child(format!("Waiting for browser sign-in: {email}")),
                        )
                        .child(div().text_xs().text_color(muted).child(
                            "Complete Microsoft OAuth2 in your system browser (PKCE S256 on localhost).",
                        )),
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
                        .child(cancel_button("banner-cancel", *account_id, cx)),
                )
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
            banner_frame(cx)
                .child(
                    div()
                        .h_flex()
                        .min_w_0()
                        .items_center()
                        .gap_3()
                        .child(
                            ui::code_chip(challenge.user_code.clone(), cx)
                                .text_base()
                                .py_0p5(),
                        )
                        .child(
                            div()
                                .v_flex()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_semibold()
                                        .child(format!("Device code sign-in for {email}")),
                                )
                                .child(div().text_xs().text_color(muted).child(format!(
                                    "Open {} and enter the code.",
                                    challenge.verification_uri
                                ))),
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
                        .child(cancel_button("dc-cancel", aid, cx)),
                )
        }
    };
    Some(element.into_any_element())
}

#[cfg(test)]
mod tests {
    use super::badge_text;

    #[test]
    fn badges_stop_counting_at_99() {
        assert_eq!(badge_text(1), "1");
        assert_eq!(badge_text(99), "99");
        assert_eq!(badge_text(100), "99+");
        assert_eq!(badge_text(1475), "99+");
    }
}
