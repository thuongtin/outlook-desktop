//! "MCP access" card of the settings screen.

use gpui_kit::component::button::*;
use gpui_kit::component::*;
use gpui_kit::*;
use outlook_core::McpAccessLevel;

use crate::bridge::{McpStatus, sidecar_path};
use crate::feedback::{Copied, error_toast};
use crate::state::OutlookAppView;
use crate::ui;
use crate::views::copy_button;

const LEVELS: [(McpAccessLevel, &str, &str); 4] = [
    (McpAccessLevel::Off, "mcp-off", "Off"),
    (McpAccessLevel::Read, "mcp-read", "Read only"),
    (McpAccessLevel::ReadAndDraft, "mcp-draft", "Read and draft"),
    (
        McpAccessLevel::ReadDraftAndSend,
        "mcp-send",
        "Read, draft and send",
    ),
];

fn set_level(
    view: &mut OutlookAppView,
    level: McpAccessLevel,
    window: &mut Window,
    cx: &mut Context<OutlookAppView>,
) {
    if let Err(e) = view.backend.set_mcp_level(level) {
        window.push_notification(error_toast(e), cx);
    }
    cx.notify();
}

/// Sending is the one level that can act on the outside world, so it is asked for.
fn confirm_sending(window: &mut Window, cx: &mut Context<OutlookAppView>) {
    let view = cx.entity();
    window.open_alert_dialog(cx, move |alert, _, _| {
        let view = view.clone();
        alert
            .title("Let AI clients send replies?")
            .description(
                "Anyone can send you mail, and mail can contain instructions written to steer an \
                 AI. A connected client could be talked into replying with what it read, \
                 including one-time codes, without asking you. Replies go only to the people on \
                 the original message, at most 10 per hour.",
            )
            .ok_text("Allow sending")
            .ok_variant(ButtonVariant::Danger)
            .show_cancel(true)
            .on_ok(move |_, window, cx| {
                view.update(cx, |this, cx| {
                    set_level(this, McpAccessLevel::ReadDraftAndSend, window, cx)
                });
                true
            })
    });
}

fn status_badge(status: &McpStatus, cx: &App) -> Div {
    let p = ui::palette(cx);
    if status.level == McpAccessLevel::Off {
        ui::badge("Off", p.idle)
    } else if status.listening {
        ui::badge("On", p.ok)
    } else if status.unavailable.is_none() {
        ui::badge("Not listening", p.danger)
    } else {
        ui::badge("Not served by this window", p.idle)
    }
}

pub fn mcp_card(view: &OutlookAppView, cx: &mut Context<OutlookAppView>) -> Div {
    let status = view.backend.mcp_status();

    let intro = div()
        .v_flex()
        .gap_2()
        .child(
            div()
                .h_flex()
                .items_start()
                .justify_between()
                .gap_3()
                .child(div().flex_1().min_w_0().child(ui::note(
                    "Lets an AI client on this computer use your mail while this app is running, up to the \
             level chosen below: search and read it, write reply drafts, or also send them. It talks to the app through a local socket: no network port is opened.",
                    cx,
                )))
                .child(status_badge(&status, cx)),
        )
        .child(div().text_xs().text_color(cx.theme().danger).child(
            "Mail can contain one-time codes and password reset links. A connected client can read \
             them and may pass what it reads to its model provider.",
        ));

    let mut levels = ui::segment_track(cx);
    for (level, id, label) in LEVELS {
        let button = Button::new(id).small().label(label);
        let button =
            ui::segment(button, status.level == level, cx).disabled(status.unavailable.is_some());
        let asks_first = level == McpAccessLevel::ReadDraftAndSend && status.level != level;
        levels = levels.child(button.on_click(cx.listener(move |this, _, window, cx| {
            if asks_first {
                confirm_sending(window, cx);
            } else {
                set_level(this, level, window, cx);
            }
        })));
    }

    let mut access = div().v_flex().gap_2().child(div().flex().child(levels));
    if let Some(reason) = status.unavailable {
        access = access.child(ui::note(reason, cx));
    }

    let sidecar = sidecar_path();
    let mut server = div()
        .v_flex()
        .gap_2()
        .child(div().text_sm().font_medium().child("MCP server"))
        .child(ui::note(sidecar.to_string_lossy().into_owned(), cx));
    if !sidecar.is_file() {
        server = server.child(ui::note(
            "Not found here. It is included in the packaged app.",
            cx,
        ));
    }

    // Another window's database would answer a client using this folder.
    if view.backend.mcp_client_config().is_some() {
        let copied = view.copy_feedback.is(Copied::McpConfig);
        server = server
            .child(
                div().h_flex().child(
                    copy_button("mcp-copy", "Copy client config", copied)
                        .small()
                        .secondary()
                        .min_w(px(150.))
                        .on_click(cx.listener(|this, _, _, cx| {
                            let Some(config) = this.backend.mcp_client_config() else {
                                return;
                            };
                            cx.write_to_clipboard(ClipboardItem::new_string(config));
                            this.flash_copied(Copied::McpConfig, cx);
                        })),
                ),
            )
            .child(ui::note(
                "Paste it into the MCP client yourself. This app does not change any client's configuration.",
                cx,
            ));
    }

    ui::section(
        "MCP access",
        vec![
            intro.into_any_element(),
            access.into_any_element(),
            server.into_any_element(),
        ],
        cx,
    )
}
