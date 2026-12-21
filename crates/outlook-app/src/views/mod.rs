pub mod accounts;
pub mod accounts_table;
pub mod command_palette;
pub mod import_modal;
pub mod mailbox;
pub mod mailbox_reader;
pub mod search;
pub mod search_autocomplete;
pub mod settings;
pub mod sidebar;

use gpui_kit::component::tag::Tag;
use gpui_kit::*;
use outlook_core::AccountStatus;

pub fn status_tag(status: AccountStatus) -> impl IntoElement {
    let label = status.label();
    match status {
        AccountStatus::Ok => Tag::success().rounded_full().child(label),
        AccountStatus::NotLoggedIn => Tag::secondary().rounded_full().child(label),
        AccountStatus::LoggingIn => Tag::info().rounded_full().child(label),
        AccountStatus::TokenExpired => Tag::warning().rounded_full().child(label),
        AccountStatus::LockedNeedsVerification => Tag::danger().rounded_full().child(label),
        AccountStatus::RateLimited => Tag::warning().outline().rounded_full().child(label),
        AccountStatus::Error => Tag::danger().outline().rounded_full().child(label),
    }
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
