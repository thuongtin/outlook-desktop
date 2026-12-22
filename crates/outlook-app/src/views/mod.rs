pub mod accounts;
pub mod accounts_table;
pub mod command_palette;
pub mod compose;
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
pub mod sidebar;
pub mod telegram_settings;

use gpui_kit::component::Icon;
use gpui_kit::component::button::Button;
use gpui_kit::*;
use outlook_core::AccountStatus;

use crate::ui::StatusBadge;

/// A copy action that confirms on itself instead of raising a toast.
pub fn copy_button(id: &'static str, label: &'static str, copied: bool) -> Button {
    let (icon, label) = if copied {
        ("icons/check.svg", "Copied")
    } else {
        ("icons/copy.svg", label)
    };
    Button::new(id).icon(Icon::empty().path(icon)).label(label)
}

pub fn status_tag(status: AccountStatus) -> impl IntoElement {
    StatusBadge(status)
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
mod file_dialog_tests;
#[cfg(test)]
mod overlay_blocking_tests;
#[cfg(test)]
mod selection_direction_tests;
