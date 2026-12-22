//! Where transient feedback goes: toast placement, sticky errors and the
//! short "Copied" state shown on the button that was pressed.

use std::time::Duration;

use gpui_kit::component::notification::Notification;
use gpui_kit::component::*;
use gpui_kit::*;

use crate::state::OutlookAppView;

/// Toasts sit bottom-left, inside the sidebar, above the status bar.
const TOAST_WIDTH: f32 = 196.;
const TOAST_LEFT: f32 = 8.;
/// The 28px status bar plus a small gap.
const TOAST_BOTTOM: f32 = 36.;

/// Toasts stay inside the sidebar (212px) so they never cover working content.
const _: () = assert!(TOAST_LEFT + TOAST_WIDTH <= 212.);

const COPIED_FOR: Duration = Duration::from_millis(1600);

struct ErrorToast;

/// Call once after `gpui_kit::init`.
pub fn configure_toasts(cx: &mut App) {
    let settings = &mut Theme::global_mut(cx).notification;
    settings.placement = Anchor::BottomLeft;
    settings.width = px(TOAST_WIDTH);
    settings.margins.left = px(TOAST_LEFT);
    settings.margins.bottom = px(TOAST_BOTTOM);
}

/// An error stays until it is closed; the same message is not stacked twice.
pub fn error_toast(message: impl Into<SharedString>) -> Notification {
    let message = message.into();
    Notification::error(message.clone())
        .id1::<ErrorToast>(message)
        .autohide(false)
}

/// The thing that was just copied, specific enough that another message or
/// account does not inherit the confirmation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Copied {
    Message(i64),
    Otp(i64),
    SearchOtp(i64),
    DeviceCode(i64),
    Diagnostics,
    McpConfig,
}

#[derive(Debug, Default)]
pub struct CopyFeedback {
    current: Option<(Copied, u64)>,
    generation: u64,
}

impl CopyFeedback {
    fn mark(&mut self, what: Copied) -> u64 {
        self.generation += 1;
        self.current = Some((what, self.generation));
        self.generation
    }

    /// Clears the confirmation unless a newer copy replaced it.
    fn expire(&mut self, generation: u64) -> bool {
        let expired = self.current.is_some_and(|(_, g)| g == generation);
        if expired {
            self.current = None;
        }
        expired
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn is(&self, what: Copied) -> bool {
        self.current.is_some_and(|(c, _)| c == what)
    }
}

impl OutlookAppView {
    /// Shows "Copied" on the matching button for a moment.
    pub fn flash_copied(&mut self, what: Copied, cx: &mut Context<Self>) {
        let generation = self.copy_feedback.mark(what);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED_FOR).await;
            let _ = this.update(cx, |view, cx| {
                if view.copy_feedback.expire(generation) {
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn an_older_timer_does_not_clear_a_newer_copy() {
        let mut feedback = CopyFeedback::default();
        let first = feedback.mark(Copied::Otp(1));
        let second = feedback.mark(Copied::Message(1));
        assert!(!feedback.expire(first));
        assert!(feedback.is(Copied::Message(1)));
        assert!(!feedback.is(Copied::Otp(1)));
        assert!(feedback.expire(second));
        assert!(!feedback.is(Copied::Message(1)));
    }
}
