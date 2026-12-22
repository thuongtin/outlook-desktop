//! Native file dialogs, opened so that the app is never borrowed while one is up.
//!
//! A synchronous dialog runs a nested message loop on the UI thread. Called from
//! an event handler, it lets the rules refresh timer and window callbacks run
//! while GPUI still holds the app, which panics. `rfd::AsyncFileDialog` runs on
//! its own thread on Windows and as a sheet on macOS. macOS opens the sheet as
//! soon as `pick_*` is called, not when it is first polled, so that call has to
//! happen inside the spawned task too.
//!
//! GPUI's own path prompts are not used: they take no file type filter.

use std::future::Future;

use gpui_kit::{Context, Window};

use crate::state::OutlookAppView;

/// Allows one file dialog at a time, so repeated clicks do not stack dialogs.
#[derive(Debug, Default)]
pub struct FileDialogGate {
    busy: bool,
}

impl FileDialogGate {
    fn try_open(&mut self) -> bool {
        !std::mem::replace(&mut self.busy, true)
    }

    fn finish(&mut self) {
        self.busy = false;
    }
}

impl OutlookAppView {
    /// Shows the dialog built by `pick` and hands its result to `then`.
    ///
    /// `then` does not run on Cancel, or if the window is gone by the time the
    /// dialog closes. Does nothing while another file dialog is open. `then`
    /// has to check that whatever asked for the path is still there.
    pub(crate) fn pick_then<T: 'static, F>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        pick: impl FnOnce(rfd::AsyncFileDialog) -> F + 'static,
        then: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) where
        F: Future<Output = Option<T>> + 'static,
    {
        if !self.file_dialog.try_open() {
            return;
        }
        let dialog = rfd::AsyncFileDialog::new().set_parent(window);
        cx.spawn_in(window, async move |this, cx| {
            // Outside any `update`: nothing is borrowed while the dialog is up.
            let picked = pick(dialog).await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.file_dialog.finish();
                if let Some(picked) = picked {
                    then(view, picked, window, cx);
                }
            });
        })
        .detach();
    }
}
