pub mod account_column;
pub mod accounts;
pub mod accounts_actions;
pub mod accounts_rows;
pub mod command_palette;
pub mod compose;
pub mod confirm_delete;
pub mod import_modal;
pub mod mailbox;
pub mod mailbox_reader;
pub mod mcp_settings;
pub mod rule_editor;
pub mod rule_test;
pub mod rules;
pub mod search;
pub mod search_autocomplete;
pub mod selectable_text;
pub mod settings;
pub mod shell;
pub mod telegram_settings;

use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, Icon, StyledExt as _};
use gpui_kit::*;

use crate::ui;

/// A copy action that confirms on itself instead of raising a toast.
pub fn copy_button(id: &'static str, label: &'static str, copied: bool) -> Button {
    let (icon, label) = if copied {
        ("icons/check.svg", "Copied")
    } else {
        ("icons/copy.svg", label)
    };
    Button::new(id).icon(Icon::empty().path(icon)).label(label)
}

/// The verification code of a message, large, with the button that copies it.
pub fn code_strip(code: &str, copy: Button, cx: &App) -> Div {
    let tone = ui::palette(cx).code;
    let text = ui::color(tone.text);
    div()
        .h_flex()
        .flex_wrap()
        .items_center()
        .px_4()
        .py_3()
        .gap_3()
        .rounded(px(ui::theme::RADIUS_LG as f32))
        .bg(ui::color(tone.fill))
        .child(
            Icon::empty()
                .path("icons/shield-check.svg")
                .size(px(26.))
                .text_color(text),
        )
        .child(
            div()
                .v_flex()
                .flex_1()
                .min_w(px(160.))
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(text)
                        .child("Verification code"),
                )
                .child(
                    div()
                        .text_size(px(36.))
                        .line_height(px(42.))
                        .font_semibold()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_color(text)
                        .child(code.to_owned()),
                ),
        )
        .child(copy.h(px(40.)).min_w(px(128.)).flex_shrink_0())
}

pub fn format_relative_ts(ts_ms: Option<i64>) -> String {
    let Some(ms) = ts_ms else {
        return "Never".into();
    };
    let now = outlook_scheduler::scheduler::now_epoch_ms();
    let diff_s = (now - ms).max(0) / 1000;
    if diff_s < 60 {
        format!("{diff_s}s ago")
    } else if diff_s < 3600 {
        format!("{}m ago", diff_s / 60)
    } else if diff_s < 86_400 {
        format!("{}h ago", diff_s / 3600)
    } else {
        format!("{}d ago", diff_s / 86_400)
    }
}

#[cfg(test)]
mod acceptance_tests;
#[cfg(test)]
mod file_dialog_tests;
#[cfg(test)]
mod overlay_blocking_tests;
#[cfg(all(test, target_os = "macos"))]
mod quit_tests;
#[cfg(test)]
mod selection_direction_tests;
