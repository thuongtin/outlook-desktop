use gpui_kit::component::button::*;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::*;
use gpui_kit::*;
use outlook_core::{ProtocolKind, THUNDERBIRD_CLIENT_ID};

use crate::state::OutlookAppView;

const INTERVAL_PRESETS: &[(u32, &str)] = &[
    (0, "Off"),
    (1, "1m"),
    (2, "2m"),
    (5, "5m"),
    (10, "10m"),
    (15, "15m"),
    (30, "30m"),
    (60, "60m"),
];

const THREAD_PRESETS: &[usize] = &[1, 4, 8, 16, 32, 64];
const SYNC_TOP_PRESETS: &[usize] = &[10, 25, 50, 100];

pub fn render_settings_view(
    view: &OutlookAppView,
    _window: &mut Window,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    let theme = cx.theme();
    let border = theme.border;
    let muted = theme.muted_foreground;

    let mut interval_row = div().h_flex().gap_1();
    for &(mins, label) in INTERVAL_PRESETS {
        let active = view.settings.check_interval_minutes == mins;
        let mut b = Button::new(SharedString::from(format!("int-{mins}")))
            .xsmall()
            .label(label);
        b = if active { b.primary() } else { b.outline() };
        interval_row = interval_row.child(b.on_click(cx.listener(move |this, _, _, cx| {
            this.settings.check_interval_minutes = mins;
            this.backend.save_settings(&this.settings);
            cx.notify();
        })));
    }

    let mut thread_row = div().h_flex().items_center().gap_1();
    thread_row = thread_row.child(
        Button::new("thr-minus")
            .xsmall()
            .outline()
            .label("-")
            .on_click(cx.listener(|this, _, _, cx| {
                this.settings.max_concurrent_threads = this
                    .settings
                    .max_concurrent_threads
                    .saturating_sub(1)
                    .max(1);
                this.max_threads = this.settings.max_concurrent_threads;
                this.backend.save_settings(&this.settings);
                cx.notify();
            })),
    );
    for &n in THREAD_PRESETS {
        let active = view.settings.max_concurrent_threads == n;
        let mut b = Button::new(SharedString::from(format!("thr-{n}")))
            .xsmall()
            .label(n.to_string());
        b = if active { b.primary() } else { b.outline() };
        thread_row = thread_row.child(b.on_click(cx.listener(move |this, _, _, cx| {
            this.settings.max_concurrent_threads = n;
            this.max_threads = n;
            this.backend.save_settings(&this.settings);
            cx.notify();
        })));
    }
    thread_row = thread_row.child(
        Button::new("thr-plus")
            .xsmall()
            .outline()
            .label("+")
            .on_click(cx.listener(|this, _, _, cx| {
                this.settings.max_concurrent_threads =
                    (this.settings.max_concurrent_threads + 1).min(64);
                this.max_threads = this.settings.max_concurrent_threads;
                this.backend.save_settings(&this.settings);
                cx.notify();
            })),
    );

    let mut top_row = div().h_flex().gap_1();
    for &top in SYNC_TOP_PRESETS {
        let active = view.settings.sync_top == top;
        let mut b = Button::new(SharedString::from(format!("top-{top}")))
            .xsmall()
            .label(format!("Top {top}"));
        b = if active { b.primary() } else { b.outline() };
        top_row = top_row.child(b.on_click(cx.listener(move |this, _, _, cx| {
            this.settings.sync_top = top;
            this.backend.save_settings(&this.settings);
            cx.notify();
        })));
    }

    let is_graph = view.settings.default_interactive_protocol != ProtocolKind::Imap;

    div()
        .v_flex()
        .size_full()
        .min_h_0()
        .overflow_hidden()
        .child(
            div()
                .h_flex()
                .flex_shrink_0()
                .items_center()
                .h(px(52.))
                .px_5()
                .border_b_1()
                .border_color(border)
                .child(div().text_base().font_semibold().child("Settings")),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .child(
                    div()
                        .v_flex()
                        .p_5()
                        .gap_4()
                        .child(notifications_card(view, border, muted, cx))
                .child(
                    // Card 1: Sync & Concurrency
                    div()
                        .v_flex()
                        .p_4()
                        .rounded_xl()
                        .border_1()
                        .border_color(border)
                        .gap_4()
                        .child(div().text_sm().font_semibold().child("Sync & Concurrency"))
                        .child(
                            div()
                                .h_flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .v_flex()
                                        .child(div().text_sm().font_medium().child("Periodic Check Interval"))
                                        .child(div().text_xs().text_color(muted).child(
                                            "Automatically check enabled OK accounts on a staggered timer.",
                                        )),
                                )
                                .child(interval_row),
                        )
                        .child(div().h(px(1.)).w_full().bg(border))
                        .child(
                            div()
                                .h_flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .v_flex()
                                        .child(div().text_sm().font_medium().child(format!(
                                            "Max Concurrent Threads (Current: {})",
                                            view.settings.max_concurrent_threads
                                        )))
                                        .child(div().text_xs().text_color(muted).child(
                                            "Global semaphore cap for parallel account checks and server searches (1 to 64).",
                                        )),
                                )
                                .child(thread_row),
                        )
                        .child(div().h(px(1.)).w_full().bg(border))
                        .child(
                            div()
                                .h_flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_medium()
                                                .child("Messages Per Sync & Daily Token Keep-Alive"),
                                        )
                                        .child(div().text_xs().text_color(muted).child(
                                            "Fetch newest N messages per folder and refresh stale tokens every 24h.",
                                        )),
                                )
                                .child(
                                    div()
                                        .h_flex()
                                        .flex_shrink_0()
                                        .items_center()
                                        .gap_2()
                                        .child(top_row)
                                        .child(
                                            Switch::new("sw-keepalive")
                                                .checked(view.settings.daily_keepalive_enabled)
                                                .label("Keep-Alive")
                                                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                                    this.settings.daily_keepalive_enabled = *checked;
                                                    this.backend.save_settings(&this.settings);
                                                    cx.notify();
                                                })),
                                        ),
                                ),
                        ),
                )
                .child(
                    // Card 2: OAuth & Protocol
                    div()
                        .v_flex()
                        .p_4()
                        .rounded_xl()
                        .border_1()
                        .border_color(border)
                        .gap_4()
                        .child(div().text_sm().font_semibold().child("Thunderbird OAuth2 & Protocol"))
                        .child(
                            div()
                                .h_flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .v_flex()
                                        .child(div().text_sm().font_medium().child("Default Protocol for Interactive Sign-In"))
                                        .child(div().text_xs().text_color(muted).child(
                                            "Imported tokens auto-detect Graph vs IMAP XOAUTH2 from granted scopes.",
                                        )),
                                )
                                .child(
                                    div()
                                        .h_flex()
                                        .gap_1()
                                        .child({
                                            let b = Button::new("proto-graph")
                                                .small()
                                                .label("Microsoft Graph");
                                            (if is_graph { b.primary() } else { b.outline() })
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.settings.default_interactive_protocol =
                                                        ProtocolKind::Graph;
                                                    this.backend.save_settings(&this.settings);
                                                    cx.notify();
                                                }))
                                        })
                                        .child({
                                            let b = Button::new("proto-imap")
                                                .small()
                                                .label("IMAP XOAUTH2");
                                            (if !is_graph { b.primary() } else { b.outline() })
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.settings.default_interactive_protocol =
                                                        ProtocolKind::Imap;
                                                    this.backend.save_settings(&this.settings);
                                                    cx.notify();
                                                }))
                                        }),
                                ),
                        )
                        .child(div().h(px(1.)).w_full().bg(border))
                        .child(
                            div()
                                .h_flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .v_flex()
                                        .child(div().text_sm().font_medium().child("OAuth Public Client ID"))
                                        .child(div().text_xs().text_color(muted).child(format!(
                                            "{THUNDERBIRD_CLIENT_ID} (Mozilla Thunderbird)"
                                        ))),
                                )
                                .child(Tag::success().rounded_full().child("PKCE S256 Ready")),
                        ),
                )
                .child(
                    // Card 3: Security & Export
                    div()
                        .v_flex()
                        .p_4()
                        .rounded_xl()
                        .border_1()
                        .border_color(border)
                        .gap_4()
                        .child(div().text_sm().font_semibold().child("Security, Vault & Redacted Export"))
                        .child(
                            div()
                                .h_flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .v_flex()
                                        .child(div().text_sm().font_medium().child("Credential Vault"))
                                        .child(div().text_xs().text_color(muted).child(
                                            view.backend.vault_label(),
                                        )),
                                )
                                .child(Tag::success().rounded_full().child("AES-256-GCM Protected")),
                        )
                        .child(div().h(px(1.)).w_full().bg(border))
                        .child(
                            div()
                                .h_flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .v_flex()
                                        .child(div().text_sm().font_medium().child("Redacted Export & Diagnostics"))
                                        .child(div().text_xs().text_color(muted).child(
                                            "Exports never include refresh tokens, access tokens, or passwords.",
                                        )),
                                )
                                .child(
                                    div()
                                        .h_flex()
                                        .gap_2()
                                        .child(
                                            Button::new("btn-export-csv")
                                                .outline()
                                                .small()
                                                .label("Export Account CSV")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    match this.backend.export_accounts_csv() {
                                                        Ok(csv) => {
                                                            if let Some(path) = rfd::FileDialog::new()
                                                                .set_file_name(
                                                                    "outlook-accounts-redacted.csv",
                                                                )
                                                                .save_file()
                                                                && std::fs::write(&path, csv).is_ok()
                                                            {
                                                                window.push_notification(
                                                                    Notification::success(
                                                                        "Redacted CSV exported",
                                                                    ),
                                                                    cx,
                                                                );
                                                            }
                                                        }
                                                        Err(e) => {
                                                            window.push_notification(
                                                                Notification::error(e),
                                                                cx,
                                                            );
                                                        }
                                                    }
                                                })),
                                        )
                                        .child(
                                            Button::new("btn-copy-diag")
                                                .outline()
                                                .small()
                                                .label("Copy Diagnostics")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    if let Ok(diag) = this.backend.export_diagnostics() {
                                                        cx.write_to_clipboard(ClipboardItem::new_string(diag));
                                                        window.push_notification(
                                                            Notification::success("Redacted diagnostics copied"),
                                                            cx,
                                                        );
                                                    }
                                                })),
                                        ),
                                ),
                        ),
                ),
                ),
        )
        .into_any_element()
}

fn notifications_card(
    view: &OutlookAppView,
    border: Hsla,
    muted: Hsla,
    cx: &mut Context<OutlookAppView>,
) -> impl IntoElement {
    div()
        .v_flex()
        .p_4()
        .rounded_xl()
        .border_1()
        .border_color(border)
        .gap_3()
        .child(div().text_sm().font_semibold().child("Notifications"))
        .child(div().text_xs().text_color(muted).child(
            "Get system alerts while Outlook Desktop is running. Verification codes may appear on the lock screen.",
        ))
        .child(
            Switch::new("sw-notifications")
                .checked(view.settings.notifications_enabled)
                .label("Enable desktop notifications")
                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                    this.settings.notifications_enabled = *checked;
                    this.backend.save_settings(&this.settings);
                    if *checked {
                        this.backend.authorize_notifications();
                    }
                    cx.notify();
                })),
        )
        .child(
            Switch::new("sw-notification-otp")
                .checked(view.settings.notify_otp_only)
                .label("Only verification codes and security messages")
                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                    this.settings.notify_otp_only = *checked;
                    this.backend.save_settings(&this.settings);
                    cx.notify();
                })),
        )
        .child(
            Switch::new("sw-notification-sound")
                .checked(view.settings.notify_sound)
                .label("Play notification sound")
                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                    this.settings.notify_sound = *checked;
                    this.backend.save_settings(&this.settings);
                    cx.notify();
                })),
        )
        .child(
            div().child(
                Button::new("btn-test-notification")
                    .small()
                    .outline()
                    .label("Send Test Notification")
                    .on_click(cx.listener(|this, _, _, _| {
                        this.backend.send_test_notification(this.settings.notify_sound);
                    })),
            ),
        )
}
