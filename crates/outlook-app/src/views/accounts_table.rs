use gpui_kit::component::button::*;
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::table::{Column, ColumnSort, TableDelegate, TableState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use outlook_core::{Account, AccountStatus};

use crate::bridge::BackendHandle;
use crate::state::OutlookAppView;
use crate::views::{format_relative_ts, status_tag};

/// Below this window width the table drops to its compact layout.
pub const COMPACT_BELOW: f32 = 1000.;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Col {
    Email,
    Status,
    Proto,
    Unread,
    Checked,
    Actions,
}

/// Columns for the window width. `None` shows everything; `Some(width)` is the
/// compact layout with that much room for the address, without the protocol
/// column so that Actions never needs a horizontal scroll.
fn layout(email_width: Option<f32>) -> Vec<(Col, Column)> {
    let compact = email_width.is_some();
    let pick = |full: f32, narrow: f32| px(if compact { narrow } else { full });
    let mut columns = vec![
        (
            Col::Email,
            Column::new("email", "Account Email")
                .width(px(email_width.unwrap_or(200.)))
                .min_width(px(150.))
                .sortable(),
        ),
        (
            Col::Status,
            Column::new("status", "Status")
                .width(pick(122., 116.))
                .min_width(px(100.))
                .sortable(),
        ),
        (
            Col::Proto,
            Column::new("proto", "Proto")
                .width(px(64.))
                .min_width(px(56.))
                .sortable(),
        ),
        (
            Col::Unread,
            Column::new("unread", "Unread")
                .width(pick(76., 74.))
                .min_width(px(68.))
                .text_right()
                .sortable(),
        ),
        (
            Col::Checked,
            Column::new("checked", "Last Checked")
                .width(pick(138., 108.))
                .min_width(px(100.))
                .sortable(),
        ),
        (
            Col::Actions,
            Column::new("actions", "Actions")
                .width(pick(164., 104.))
                .min_width(pick(156., 104.))
                .resizable(false),
        ),
    ];
    if compact {
        columns.retain(|(col, _)| *col != Col::Proto);
    }
    columns
}

/// The address width of the compact layout, or `None` when the window is wide
/// enough for every column. `taken` is the sidebar, padding and other columns.
pub fn compact_email_width(window_width: f32) -> Option<f32> {
    let taken = 212. + 24. + 116. + 74. + 108. + 104.;
    (window_width < COMPACT_BELOW).then(|| (window_width - taken).clamp(150., 260.))
}

pub struct AccountsTableDelegate {
    rows: Vec<Account>,
    columns: Vec<(Col, Column)>,
    email_width: Option<f32>,
    backend: BackendHandle,
    view: WeakEntity<OutlookAppView>,
    sort_col: Option<(Col, ColumnSort)>,
}

impl AccountsTableDelegate {
    pub fn new(
        rows: Vec<Account>,
        backend: BackendHandle,
        view: WeakEntity<OutlookAppView>,
    ) -> Self {
        Self {
            rows,
            columns: layout(None),
            email_width: None,
            backend,
            view,
            sort_col: None,
        }
    }

    pub fn set_rows(&mut self, mut rows: Vec<Account>) {
        if let Some((col, sort)) = self.sort_col {
            sort_accounts(&mut rows, col, sort);
        }
        self.rows = rows;
    }

    pub fn account_id_at(&self, row_ix: usize) -> Option<i64> {
        self.rows.get(row_ix).map(|a| a.id)
    }

    pub fn rows_len(&self) -> usize {
        self.rows.len()
    }

    /// Returns whether the columns changed and the table has to be rebuilt.
    pub fn set_email_width(&mut self, email_width: Option<f32>) -> bool {
        if self.email_width == email_width {
            return false;
        }
        self.email_width = email_width;
        self.columns = layout(email_width);
        if let Some((col, sort)) = self.sort_col {
            for (c, column) in &mut self.columns {
                if *c == col {
                    *column = column.clone().sort(sort);
                }
            }
        }
        true
    }

    fn col(&self, col_ix: usize) -> Option<Col> {
        self.columns.get(col_ix).map(|(col, _)| *col)
    }
}

impl TableDelegate for AccountsTableDelegate {
    fn columns_count(&self, _cx: &App) -> usize {
        self.columns.len()
    }

    fn rows_count(&self, _cx: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col_ix: usize, _cx: &App) -> Column {
        self.columns[col_ix].1.clone()
    }

    fn row_key(&self, row_ix: usize, _cx: &App) -> Option<SelectionKey> {
        self.rows
            .get(row_ix)
            .map(|a| SelectionKey::from(a.id as u64))
    }

    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: ColumnSort,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        for (i, (_, c)) in self.columns.iter_mut().enumerate() {
            if i == col_ix {
                *c = c.clone().sort(sort);
            } else if c.sort.is_some() {
                *c = c.clone().sort(ColumnSort::Default);
            }
        }
        let Some(col) = self.col(col_ix) else {
            return;
        };
        self.sort_col = match sort {
            ColumnSort::Default => None,
            other => Some((col, other)),
        };
        sort_accounts(&mut self.rows, col, sort);
        cx.notify();
    }

    fn cell_label(&self, row_ix: usize, col_ix: usize, _cx: &App) -> Option<SharedString> {
        let acct = self.rows.get(row_ix)?;
        match self.col(col_ix)? {
            Col::Email => Some(acct.email.clone().into()),
            Col::Status => Some(acct.status.label().into()),
            Col::Proto => Some(acct.protocol.label().into()),
            Col::Unread => Some(acct.unread_count.to_string().into()),
            Col::Checked => Some(format_relative_ts(acct.last_checked_at).into()),
            Col::Actions => None,
        }
    }

    fn cell_text(&self, row_ix: usize, col_ix: usize, _cx: &App) -> String {
        let Some(acct) = self.rows.get(row_ix) else {
            return String::new();
        };
        match self.col(col_ix) {
            Some(Col::Email) => acct.email.clone(),
            Some(Col::Status) => acct.status.label().to_owned(),
            Some(Col::Proto) => acct.protocol.label().to_owned(),
            Some(Col::Unread) => acct.unread_count.to_string(),
            Some(Col::Checked) => format_relative_ts(acct.last_checked_at),
            Some(Col::Actions) | None => String::new(),
        }
    }

    fn context_menu(
        &mut self,
        row_ix: usize,
        mut menu: PopupMenu,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        let Some(acct) = self.rows.get(row_ix) else {
            return menu;
        };
        let id = acct.id;
        let has_token = acct.has_refresh_token;
        let has_pw = acct.has_stored_password;
        let backend = self.backend.clone();
        let view = self.view.clone();

        if has_token {
            let b_open = view.clone();
            menu = menu.item(
                PopupMenuItem::new("Open Mailbox")
                    .icon(Icon::empty().path("icons/mail.svg"))
                    .on_click(move |_, _, cx| {
                        let _ = b_open.update(cx, |v, cx| v.open_mailbox_for_account(id, cx));
                    }),
            );
            let b_chk = backend.clone();
            menu = menu.item(
                PopupMenuItem::new("Check Account Now")
                    .icon(Icon::empty().path("icons/refresh-cw.svg"))
                    .on_click(move |_, _, _| {
                        b_chk.trigger_check_account(id);
                    }),
            );
        } else {
            let b_login = backend.clone();
            menu = menu.item(
                PopupMenuItem::new("Sign In (Browser)")
                    .icon(Icon::empty().path("icons/log-in.svg"))
                    .on_click(move |_, _, _| {
                        b_login.start_browser_login(id);
                    }),
            );
            let b_dev = backend.clone();
            menu = menu.item(PopupMenuItem::new("Sign In (Device Code)").on_click(
                move |_, _, _| {
                    b_dev.start_device_code_login(id);
                },
            ));
        }

        if has_pw {
            let b_pw = backend.clone();
            menu = menu.item(
                PopupMenuItem::new("Copy Password")
                    .icon(Icon::empty().path("icons/key-round.svg"))
                    .on_click(move |_, window, cx| {
                        if let Some(pw) = b_pw.get_stored_password(id) {
                            cx.write_to_clipboard(ClipboardItem::new_string(
                                pw.expose().to_owned(),
                            ));
                            window.push_notification(
                                Notification::info("Password copied to clipboard"),
                                cx,
                            );
                        }
                    }),
            );
        }
        if has_token {
            let b_so = backend.clone();
            menu = menu.item(
                PopupMenuItem::new("Sign Out")
                    .icon(Icon::empty().path("icons/log-out.svg"))
                    .on_click(move |_, _, _| {
                        b_so.sign_out_account(id);
                    }),
            );
        }

        menu = menu.separator();
        let b_del = backend;
        menu.item(
            PopupMenuItem::new("Delete Account")
                .icon(Icon::empty().path("icons/trash.svg"))
                .danger()
                .on_click(move |_, _, _| {
                    b_del.delete_account(id);
                }),
        )
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let (Some(acct), Some(col)) = (self.rows.get(row_ix), self.col(col_ix)) else {
            return div().into_any_element();
        };
        let muted = cx.theme().muted_foreground;
        let id = acct.id;
        let compact = self.email_width.is_some();

        match col {
            // The hover text keeps the full address and the protocol reachable
            // when the compact layout cuts the one and drops the other.
            Col::Email => {
                let hover: SharedString =
                    format!("{}  |  Protocol: {}", acct.email, acct.protocol.label()).into();
                div()
                    .id(("account-email", acct.id as usize))
                    .h_flex()
                    .items_center()
                    .size_full()
                    .min_w_0()
                    .text_sm()
                    .child(div().min_w_0().truncate().child(acct.email.clone()))
                    .when(compact, |cell| {
                        cell.tooltip(move |window, cx| {
                            Tooltip::new(hover.clone()).build(window, cx)
                        })
                    })
                    .into_any_element()
            }
            Col::Status => div()
                .h_flex()
                .items_center()
                .size_full()
                .child(status_tag(acct.status))
                .into_any_element(),
            Col::Proto => div()
                .h_flex()
                .items_center()
                .size_full()
                .text_xs()
                .text_color(muted)
                .child(acct.protocol.label())
                .into_any_element(),
            Col::Unread => div()
                .h_flex()
                .items_center()
                .justify_end()
                .size_full()
                .text_sm()
                .when(acct.unread_count == 0, |el| el.text_color(muted))
                .when(acct.unread_count > 0, |el| el.font_semibold())
                .child(acct.unread_count.to_string())
                .into_any_element(),
            Col::Checked => {
                let detail_text = match &acct.last_error_code {
                    Some(code) if acct.status != AccountStatus::Ok => {
                        format!("{} ({code})", format_relative_ts(acct.last_checked_at))
                    }
                    _ => format_relative_ts(acct.last_checked_at),
                };
                // The cell only fits the code; the full message is shown on hover.
                let message = acct
                    .last_error_message
                    .clone()
                    .filter(|_| acct.status != AccountStatus::Ok);
                div()
                    .id(("last-checked", acct.id as usize))
                    .h_flex()
                    .items_center()
                    .size_full()
                    .min_w_0()
                    .text_xs()
                    .text_color(muted)
                    .child(div().min_w_0().truncate().child(detail_text))
                    .when_some(message, |cell, message| {
                        cell.tooltip(move |window, cx| {
                            let message = message.clone();
                            Tooltip::element(move |_, _| {
                                div().max_w(px(360.)).child(message.clone())
                            })
                            .build(window, cx)
                        })
                    })
                    .into_any_element()
            }
            Col::Actions => {
                // Offer direct Sign in / Device actions whenever the account has no refresh token
                // (including tokenless Error rows after a failed first login) or needs re-auth.
                let needs_login = !acct.has_refresh_token
                    || matches!(
                        acct.status,
                        AccountStatus::NotLoggedIn
                            | AccountStatus::TokenExpired
                            | AccountStatus::LockedNeedsVerification
                    );
                let backend = self.backend.clone();
                let view_weak = self.view.clone();

                let mut actions = div().h_flex().items_center().gap_1().size_full();
                if acct.status == AccountStatus::LoggingIn {
                    let b = backend.clone();
                    actions = actions.child(
                        Button::new(SharedString::from(format!("cancel-{id}")))
                            .small()
                            .secondary()
                            .label("Cancel")
                            .on_click(move |_, _, _| {
                                b.cancel_login(id);
                            }),
                    );
                } else if needs_login {
                    let b1 = backend.clone();
                    let b2 = backend.clone();
                    actions = actions.child(
                        Button::new(SharedString::from(format!("login-{id}")))
                            .small()
                            .secondary()
                            .label("Sign in")
                            .on_click(move |_, _, _| {
                                b1.start_browser_login(id);
                            }),
                    );
                    if !compact {
                        actions = actions.child(
                            Button::new(SharedString::from(format!("dev-{id}")))
                                .small()
                                .ghost()
                                .label("Device")
                                .on_click(move |_, _, _| {
                                    b2.start_device_code_login(id);
                                }),
                        );
                    }
                } else {
                    let b_chk = backend.clone();
                    let v_open = view_weak.clone();
                    actions = actions.child(
                        Button::new(SharedString::from(format!("check-{id}")))
                            .small()
                            .secondary()
                            .label("Check")
                            .on_click(move |_, _, _| {
                                b_chk.trigger_check_account(id);
                            }),
                    );
                    if !compact {
                        actions = actions.child(
                            Button::new(SharedString::from(format!("open-{id}")))
                                .small()
                                .secondary()
                                .label("Open")
                                .on_click(move |_, _, cx| {
                                    let _ = v_open
                                        .update(cx, |v, cx| v.open_mailbox_for_account(id, cx));
                                }),
                        );
                    }
                }

                // What the compact row has no room for.
                let menu_device = compact && needs_login && acct.status != AccountStatus::LoggingIn;
                let menu_open = compact && !needs_login && acct.status != AccountStatus::LoggingIn;
                let has_token = acct.has_refresh_token;
                let has_pw = acct.has_stored_password;
                actions = actions.child(
                    Button::new(SharedString::from(format!("more-{id}")))
                        .small()
                        .ghost()
                        .icon(Icon::empty().path("icons/ellipsis.svg"))
                        .dropdown_menu_with_anchor(
                            Anchor::TopRight,
                            move |mut menu, _window, _cx| {
                                if menu_open {
                                    let v_open = view_weak.clone();
                                    menu = menu.item(
                                        PopupMenuItem::new("Open Mailbox")
                                            .icon(Icon::empty().path("icons/mail.svg"))
                                            .on_click(move |_, _, cx| {
                                                let _ = v_open.update(cx, |v, cx| {
                                                    v.open_mailbox_for_account(id, cx)
                                                });
                                            }),
                                    );
                                }
                                if menu_device {
                                    let b_dev = backend.clone();
                                    menu = menu.item(
                                        PopupMenuItem::new("Sign In (Device Code)").on_click(
                                            move |_, _, _| {
                                                b_dev.start_device_code_login(id);
                                            },
                                        ),
                                    );
                                }
                                if has_pw {
                                    let b_pw = backend.clone();
                                    menu = menu.item(
                                        PopupMenuItem::new("Copy Password")
                                            .icon(Icon::empty().path("icons/key-round.svg"))
                                            .on_click(move |_, window, cx| {
                                                if let Some(pw) = b_pw.get_stored_password(id) {
                                                    cx.write_to_clipboard(
                                                        ClipboardItem::new_string(
                                                            pw.expose().to_owned(),
                                                        ),
                                                    );
                                                    window.push_notification(
                                                        Notification::info(
                                                            "Password copied to clipboard",
                                                        ),
                                                        cx,
                                                    );
                                                }
                                            }),
                                    );
                                }
                                if has_token {
                                    let b_so = backend.clone();
                                    menu = menu.item(
                                        PopupMenuItem::new("Sign Out")
                                            .icon(Icon::empty().path("icons/log-out.svg"))
                                            .on_click(move |_, _, _| {
                                                b_so.sign_out_account(id);
                                            }),
                                    );
                                }
                                if has_pw || has_token {
                                    menu = menu.separator();
                                }
                                let b_del = backend.clone();
                                menu.item(
                                    PopupMenuItem::new("Delete Account")
                                        .icon(Icon::empty().path("icons/trash.svg"))
                                        .danger()
                                        .on_click(move |_, _, _| {
                                            b_del.delete_account(id);
                                        }),
                                )
                            },
                        ),
                );
                actions.into_any_element()
            }
        }
    }

    fn render_empty(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        div()
            .v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .p_8()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child("No accounts match the current filter. Click 'Import List...' or '+ Add / Sign In'.")
            .into_any_element()
    }
}

fn sort_accounts(rows: &mut [Account], col: Col, sort: ColumnSort) {
    let asc = match sort {
        ColumnSort::Ascending | ColumnSort::Default => true,
        ColumnSort::Descending => false,
    };
    rows.sort_by(|a, b| {
        let ord = match col {
            Col::Email | Col::Actions => a.email.cmp(&b.email),
            Col::Status => a.status.label().cmp(b.status.label()),
            Col::Proto => a.protocol.label().cmp(b.protocol.label()),
            Col::Unread => a.unread_count.cmp(&b.unread_count),
            Col::Checked => a.last_checked_at.cmp(&b.last_checked_at),
        };
        if asc { ord } else { ord.reverse() }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn compact_layout_fits_the_narrow_window() {
        assert_eq!(compact_email_width(1000.), None);
        let email = compact_email_width(820.).expect("compact");
        let total: f32 = layout(Some(email))
            .iter()
            .map(|(_, c)| f32::from(c.width))
            .sum();
        assert!(total <= 820. - 212. - 24., "columns take {total}px");
        assert!(layout(None).iter().any(|(col, _)| *col == Col::Proto));
    }
}
