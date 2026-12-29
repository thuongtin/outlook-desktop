//! A sliding window of summaries. Older windows cost one keyset cursor per page.
//! Scroll offsets are relative to the first visible message, including partial rows.
use std::{collections::HashSet, ops::Range};

use gpui_kit::*;
use outlook_core::{MessageSummary, pagination};

use crate::state::OutlookAppView;

pub(crate) type Scope = (Option<i64>, Option<i64>, bool);
type Cursor = (i64, i64);
pub(crate) const PAGE: usize = 100;
const MAX_ROWS: usize = 3 * PAGE;
pub(crate) const ROW: f32 = 76.;

#[derive(Default)]
pub(crate) struct MailboxPages {
    pub scope: Scope,
    pub before: Vec<Cursor>,
    pub capacity: usize,
    pub local_only: bool,
    pub more: bool,
    pub loading: HashSet<(i64, i64)>,
    pub failed: HashSet<(i64, i64)>,
    pub scroll: UniformListScrollHandle,
    pub read_failed: bool,
    pub reading: bool,
    pub revision: u64,
    pub last_auto: Option<(Cursor, usize)>,
    pub continuous: bool,
}

fn cursor(row: &MessageSummary) -> Cursor {
    (row.received_at, row.id)
}

impl OutlookAppView {
    pub fn in_scope(&self, m: &MessageSummary) -> bool {
        self.accounts.iter().any(|a| a.id == m.account_id)
            && self.selected_account_id.is_none_or(|a| a == m.account_id)
            && self.selected_folder_id.is_none_or(|f| f == m.folder_id)
            && (!self.mailbox_otp_only || m.otp_code.is_some() || m.priority == "high")
    }

    fn anchor(&self) -> Option<(i64, f32)> {
        let y = -f32::from(self.pages.scroll.0.borrow().base_handle.offset().y);
        let index = (y / ROW) as usize;
        self.messages.get(index).map(|row| (row.id, y % ROW))
    }

    fn restore_anchor(&self, anchor: Option<(i64, f32)>) {
        if let Some((id, within)) = anchor
            && let Some(i) = self.messages.iter().position(|m| m.id == id)
        {
            self.pages
                .scroll
                .0
                .borrow()
                .base_handle
                .set_offset(point(px(0.), px(-(i as f32 * ROW + within))));
        }
    }

    pub fn reset_position(&mut self) {
        self.pages.scroll = UniformListScrollHandle::new();
        self.pages.capacity = PAGE;
        self.pages.continuous = false;
        self.pages.last_auto = None;
    }

    pub fn reload_window(&mut self, scope: Scope) {
        if self.pages.scope != scope {
            self.pages.scope = scope;
            self.pages.before.clear();
            self.messages.clear();
            self.pages.more = false;
            self.reset_position();
        }
        self.pages.revision = self.pages.revision.wrapping_add(1);
        self.pages.reading = false;
        let anchor = self
            .anchor()
            .filter(|_| self.pages.scroll.0.borrow().base_handle.offset().y < px(0.));
        match self.backend.mailbox_page(
            scope,
            self.pages.before.last().copied(),
            self.pages.capacity,
        ) {
            Ok((rows, more)) => {
                self.messages = rows;
                self.pages.more = more;
                self.pages.read_failed = false;
                self.restore_anchor(anchor);
            }
            Err(_) => self.pages.read_failed = true,
        }
    }

    pub fn history_key(&self) -> Option<(i64, i64)> {
        if self.pages.local_only {
            return None;
        }
        let key = (self.selected_account_id?, self.selected_folder_id?);
        let eligible = self
            .accounts
            .iter()
            .any(|a| a.id == key.0 && a.enabled && a.has_refresh_token)
            && self
                .folders
                .iter()
                .any(|f| f.id == key.1 && f.account_id == key.0 && f.remote_id != "__search__");
        eligible.then_some(key)
    }

    pub fn load_history(&mut self, key: (i64, i64), restart: bool, cx: &mut Context<Self>) {
        if self.history_key() == Some(key) && self.pages.loading.insert(key) {
            self.pages.last_auto = self
                .messages
                .last()
                .map(|m| (cursor(m), self.messages.len()));
            self.backend.trigger_load_older(key.0, key.1, restart);
            cx.notify();
        }
    }

    /// Called in prepaint. Never mutate the list being laid out. Measurement
    /// calls render 0..1, even when the user is far down the list.
    pub fn visible_mail(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        if self.pages.reading || self.pages.read_failed || range.is_empty() {
            return;
        }
        let Some(tail) = self.messages.last().map(cursor) else {
            return;
        };
        let backward = self.pages.continuous
            && !self.pages.before.is_empty()
            && range.start <= 5
            && range.end > 1;
        let remote = !backward && !self.pages.more;
        let key = if remote { self.history_key() } else { None };
        // Rattle proves the gate for the supplied range and flags. GPUI
        // computes them here. One gate can skip a bounded run of cached
        // pages, then last_auto blocks a new request for the same tail.
        if !backward
            && !pagination::prefetch(
                range.start,
                range.end,
                self.messages.len(),
                key.is_some_and(|k| self.pages.loading.contains(&k)),
                key.is_some_and(|k| self.pages.failed.contains(&k)),
                remote && self.pages.last_auto == Some((tail, self.messages.len())),
            )
        {
            return;
        }
        if remote {
            if let Some(k) = key
                && !self.backend.history_complete(k.0, k.1)
            {
                self.load_history(k, false, cx);
            }
            return;
        }

        let scope = self.pages.scope;
        let revision = self.pages.revision;
        let (before, limit) = if backward {
            (self.pages.before.iter().rev().nth(1).copied(), MAX_ROWS)
        } else {
            (Some(tail), PAGE)
        };
        self.pages.reading = true;
        let backend = self.backend.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { backend.mailbox_page(scope, before, limit) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.pages.revision != revision {
                    return;
                }
                view.pages.reading = false;
                cx.notify();
                let Ok((rows, more)) = result else {
                    view.pages.read_failed = true;
                    return;
                };
                let anchor = view.anchor();
                // A fast drag can move out of the portion that would be kept.
                if backward {
                    if anchor.is_some_and(|(id, _)| !rows.iter().any(|m| m.id == id)) {
                        return;
                    }
                    view.pages.before.pop();
                    view.messages = rows;
                } else {
                    if view.messages.len() + rows.len() > MAX_ROWS {
                        if anchor
                            .is_some_and(|(id, _)| view.messages[..PAGE].iter().any(|m| m.id == id))
                        {
                            return;
                        }
                        view.pages.before.push(cursor(&view.messages[PAGE - 1]));
                        view.messages.drain(..PAGE);
                    }
                    view.messages.extend(rows);
                }
                view.pages.capacity = view.messages.len().div_ceil(PAGE).clamp(1, 3) * PAGE;
                view.pages.continuous = true;
                view.pages.more = more;
                view.restore_anchor(anchor);
            });
        })
        .detach();
    }
}
