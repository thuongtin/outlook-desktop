use gpui_kit::component::button::*;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use outlook_core::{ProtocolKind, THUNDERBIRD_CLIENT_ID};

use crate::feedback::{Copied, error_toast};
use crate::state::OutlookAppView;
use crate::ui;
use crate::views::copy_button;
use crate::views::mcp_settings::mcp_card;
use crate::views::telegram_settings::telegram_card;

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

/// Below this window width the section list is dropped.
const SECTION_NAV_FROM: f32 = 900.;
/// In the order the sections are laid out.
const SECTIONS: [&str; 7] = [
    "Notifications",
    "Telegram",
    "Mail access (MCP)",
    "Sync & concurrency",
    "Sign-in & protocol",
    "Security & export",
    "Keyboard shortcuts",
];

const THREAD_PRESETS: &[usize] = &[1, 4, 8, 16, 32, 64];
const SYNC_TOP_PRESETS: &[usize] = &[10, 25, 50, 100];

pub fn render_settings_view(
    view: &mut OutlookAppView,
    window: &mut Window,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    let chat_id = view.backend.telegram_status().chat_id;
    view.telegram.sync_chat_id(&chat_id, window, cx);

    let mut interval_row = ui::segment_track(cx);
    for &(mins, label) in INTERVAL_PRESETS {
        let active = view.settings.check_interval_minutes == mins;
        let b = Button::new(SharedString::from(format!("int-{mins}")))
            .small()
            .label(label);
        let b = ui::segment(b, active, cx);
        interval_row = interval_row.child(b.on_click(cx.listener(move |this, _, _, cx| {
            this.settings.check_interval_minutes = mins;
            this.backend.save_settings(&this.settings);
            cx.notify();
        })));
    }

    let mut thread_row = ui::segment_track(cx);
    thread_row = thread_row.child(
        Button::new("thr-minus")
            .small()
            .ghost()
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
        let b = Button::new(SharedString::from(format!("thr-{n}")))
            .small()
            .label(n.to_string());
        let b = ui::segment(b, active, cx);
        thread_row = thread_row.child(b.on_click(cx.listener(move |this, _, _, cx| {
            this.settings.max_concurrent_threads = n;
            this.max_threads = n;
            this.backend.save_settings(&this.settings);
            cx.notify();
        })));
    }
    thread_row = thread_row.child(Button::new("thr-plus").small().ghost().label("+").on_click(
        cx.listener(|this, _, _, cx| {
            this.settings.max_concurrent_threads =
                (this.settings.max_concurrent_threads + 1).min(64);
            this.max_threads = this.settings.max_concurrent_threads;
            this.backend.save_settings(&this.settings);
            cx.notify();
        }),
    ));

    let mut top_row = ui::segment_track(cx);
    for &top in SYNC_TOP_PRESETS {
        let active = view.settings.sync_top == top;
        let b = Button::new(SharedString::from(format!("top-{top}")))
            .small()
            .label(format!("{top} per page"));
        let b = ui::segment(b, active, cx);
        top_row = top_row.child(b.on_click(cx.listener(move |this, _, _, cx| {
            this.settings.sync_top = top;
            this.backend.save_settings(&this.settings);
            cx.notify();
        })));
    }

    let is_graph = view.settings.default_interactive_protocol != ProtocolKind::Imap;

    let graph = ui::segment(
        Button::new("proto-graph").small().label("Microsoft Graph"),
        is_graph,
        cx,
    )
    .on_click(cx.listener(|this, _, _, cx| {
        this.settings.default_interactive_protocol = ProtocolKind::Graph;
        this.backend.save_settings(&this.settings);
        cx.notify();
    }));
    let imap = ui::segment(
        Button::new("proto-imap").small().label("IMAP XOAUTH2"),
        !is_graph,
        cx,
    )
    .on_click(cx.listener(|this, _, _, cx| {
        this.settings.default_interactive_protocol = ProtocolKind::Imap;
        this.backend.save_settings(&this.settings);
        cx.notify();
    }));
    let keepalive = Switch::new("sw-keepalive")
        .checked(view.settings.daily_keepalive_enabled)
        .label("Keep-Alive")
        .on_click(cx.listener(|this, checked: &bool, _, cx| {
            this.settings.daily_keepalive_enabled = *checked;
            this.backend.save_settings(&this.settings);
            cx.notify();
        }));
    let export_csv = Button::new("btn-export-csv")
        .secondary()
        .small()
        .label("Export Account CSV")
        .on_click(cx.listener(|this, _, window, cx| {
            match this.backend.export_accounts_csv() {
                Ok(csv) => this.pick_then(
                    window,
                    cx,
                    // Written here so the export still happens if the window
                    // closes before the dialog does.
                    |dialog| async move {
                        let file = dialog
                            .set_file_name("outlook-accounts-redacted.csv")
                            .save_file()
                            .await?;
                        std::fs::write(file.path(), csv).ok()
                    },
                    |_, (), window, cx| {
                        window
                            .push_notification(Notification::success("Redacted CSV exported"), cx);
                    },
                ),
                Err(e) => {
                    window.push_notification(error_toast(e), cx);
                }
            }
        }));
    let diagnostics = copy_button(
        "btn-copy-diag",
        "Copy Diagnostics",
        view.copy_feedback.is(Copied::Diagnostics),
    )
    .secondary()
    .small()
    .min_w(px(150.))
    .on_click(cx.listener(
        |this, _, window, cx| match this.backend.export_diagnostics() {
            Ok(diag) => {
                cx.write_to_clipboard(ClipboardItem::new_string(diag));
                this.flash_copied(Copied::Diagnostics, cx);
            }
            Err(e) => {
                window.push_notification(error_toast(e), cx);
            }
        },
    ));

    let notifications = notifications_section(view, cx);
    let telegram = telegram_card(view, cx).into_any_element();
    let mcp = mcp_card(view, cx).into_any_element();
    let sync = ui::section(
        "Sync & concurrency",
        vec![
            ui::setting_row(
                "Periodic Check Interval",
                "Automatically check enabled OK accounts on a staggered timer.",
                interval_row,
                cx,
            ),
            ui::setting_row(
                format!(
                    "Max Concurrent Threads (Current: {})",
                    view.settings.max_concurrent_threads
                ),
                "Global semaphore cap for parallel account checks and server searches (1 to 64).",
                thread_row,
                cx,
            ),
            ui::setting_row(
                "Messages Per Sync & Daily Token Keep-Alive",
                "Checks fetch the first page. Use Load older in a folder for more. Keep-Alive refreshes stale tokens every 24h.",
                div()
                    .h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .child(top_row)
                    .child(keepalive),
                cx,
            ),
        ],
        cx,
    );
    let oauth = ui::section(
        "Sign-in & protocol",
        vec![
            ui::setting_row(
                "Default Protocol for Interactive Sign-In",
                "Imported tokens auto-detect Graph vs IMAP XOAUTH2 from granted scopes.",
                ui::segment_track(cx).child(graph).child(imap),
                cx,
            ),
            ui::setting_row(
                "OAuth Public Client ID",
                format!("{THUNDERBIRD_CLIENT_ID} (Mozilla Thunderbird)"),
                ready_badge("PKCE S256 Ready", cx),
                cx,
            ),
        ],
        cx,
    );
    let security = ui::section(
        "Security & export",
        vec![
            ui::setting_row(
                "Credential Vault",
                view.backend.vault_label(),
                ready_badge("AES-256-GCM Protected", cx),
                cx,
            ),
            ui::setting_row(
                "Redacted Export & Diagnostics",
                "Exports never include refresh tokens, access tokens, or passwords.",
                div()
                    .h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(export_csv)
                    .child(diagnostics),
                cx,
            ),
        ],
        cx,
    );

    let wide = f32::from(window.viewport_size().width) >= SECTION_NAV_FROM;
    // Room under the last section, so each nav entry can bring its own to the top.
    let tail = (window.viewport_size().height - px(280.)).max(px(0.));

    div()
        .v_flex()
        .size_full()
        .min_h_0()
        .overflow_hidden()
        .child(ui::page_header(cx).child(ui::page_title("Settings")))
        .child(
            div()
                .h_flex()
                .items_stretch()
                .flex_1()
                .min_h_0()
                .when(wide, |el| el.child(section_nav(view, cx)))
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .vertical_scrollbar(&view.settings_scroll)
                        .child(
                            div()
                                .id("settings-scroll")
                                .v_flex()
                                .size_full()
                                .max_w(px(760. + 48.))
                                .px_6()
                                .py_4()
                                .gap_6()
                                .overflow_y_scroll()
                                .track_scroll(&view.settings_scroll)
                                .child(notifications)
                                .child(telegram)
                                .child(mcp)
                                .child(sync)
                                .child(oauth)
                                .child(security)
                                .child(shortcuts(cx))
                                .child(div().h(tail).flex_shrink_0()),
                        ),
                ),
        )
        .into_any_element()
}

/// Jumps to a section; the one at the top of the page is highlighted.
fn section_nav(view: &OutlookAppView, cx: &mut Context<OutlookAppView>) -> Div {
    let current = view.settings_scroll.top_item().min(SECTIONS.len() - 1);
    let border = cx.theme().border;
    div()
        .v_flex()
        .w(px(200.))
        .flex_shrink_0()
        .p_2()
        .gap_0p5()
        .border_r_1()
        .border_color(border)
        .children(SECTIONS.iter().enumerate().map(|(index, label)| {
            ui::list_row(
                div().id(SharedString::from(format!("settings-nav-{index}"))),
                index == current,
                cx,
            )
            .px_3()
            .py_1p5()
            .text_sm()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.settings_scroll.scroll_to_top_of_item(index);
                cx.notify();
            }))
            .child(*label)
        }))
}

fn ready_badge(label: &'static str, cx: &App) -> Div {
    let tone = ui::palette(cx).ok;
    div()
        .px_1p5()
        .py_0p5()
        .rounded_md()
        .bg(ui::color(tone.fill))
        .text_xs()
        .font_medium()
        .text_color(ui::color(tone.text))
        .child(label)
}

fn notifications_section(view: &OutlookAppView, cx: &mut Context<OutlookAppView>) -> Div {
    let enabled = Switch::new("sw-notifications")
        .checked(view.settings.notifications_enabled)
        .on_click(cx.listener(|this, checked: &bool, _, cx| {
            this.settings.notifications_enabled = *checked;
            this.backend.save_settings(&this.settings);
            if *checked {
                this.backend.authorize_notifications();
            }
            cx.notify();
        }));
    let codes_only = Switch::new("sw-notification-otp")
        .checked(view.settings.notify_otp_only)
        .on_click(cx.listener(|this, checked: &bool, _, cx| {
            this.settings.notify_otp_only = *checked;
            this.backend.save_settings(&this.settings);
            cx.notify();
        }));
    let sound = Switch::new("sw-notification-sound")
        .checked(view.settings.notify_sound)
        .on_click(cx.listener(|this, checked: &bool, _, cx| {
            this.settings.notify_sound = *checked;
            this.backend.save_settings(&this.settings);
            cx.notify();
        }));
    let test = Button::new("btn-test-notification")
        .small()
        .secondary()
        .label("Send Test Notification")
        .on_click(cx.listener(|this, _, _, _| {
            this.backend
                .send_test_notification(this.settings.notify_sound);
        }));
    ui::section(
        "Notifications",
        vec![
            ui::setting_row(
                "Enable desktop notifications",
                "Get system alerts while Outlook Desktop is running. Verification codes may appear on the lock screen.",
                enabled,
                cx,
            ),
            ui::setting_row(
                "Only verification codes and security messages",
                "Skip everything else.",
                codes_only,
                cx,
            ),
            ui::setting_row(
                "Play notification sound",
                "Applies to new mail alerts and to the test notification.",
                div()
                    .h_flex()
                    .gap_3()
                    .items_center()
                    .child(test)
                    .child(sound),
                cx,
            ),
        ],
        cx,
    )
}

fn shortcuts(cx: &App) -> Div {
    use crate::keybindings::primary_mod_label;
    let entries = [
        ("Commands and account switcher", primary_mod_label("K")),
        (
            "Focus the account filter or search box",
            primary_mod_label("F"),
        ),
        (
            "Search saved mail for this account",
            primary_mod_label("Shift+F"),
        ),
        ("Focus search results", "F6".into()),
        ("Move through messages or results", "↑ / ↓".into()),
        ("Open on a narrow screen", "Enter".into()),
        ("Switch between visible accounts", "Alt+↑ / Alt+↓".into()),
        ("Check current account", primary_mod_label("R")),
        ("Reply", primary_mod_label("Shift+R")),
        ("Copy the message", primary_mod_label("Shift+C")),
        ("Close a menu or leave a filter", "Esc".into()),
    ];
    let rows = entries
        .into_iter()
        .map(|(label, key)| {
            div()
                .h_flex()
                .flex_wrap()
                .justify_between()
                .items_center()
                .text_sm()
                .child(label)
                .child(ui::keycap(key, cx))
                .into_any_element()
        })
        .collect();
    ui::section("Keyboard shortcuts", rows, cx)
}
