use gpui_kit::component::button::*;
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::table::{Column, ColumnSort, TableDelegate, TableState};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::*;
use gpui_kit::*;
use outlook_core::{Account, AccountStatus};

use crate::bridge::BackendHandle;
use crate::state::OutlookAppView;
use crate::views::{format_relative_ts, status_tag};

pub struct AccountsTableDelegate {
    rows: Vec<Account>,
    columns: Vec<Column>,
    backend: BackendHandle,
    view: WeakEntity<OutlookAppView>,
    sort_col: Option<(usize, ColumnSort)>,
}

impl AccountsTableDelegate {
    pub fn new(
        rows: Vec<Account>,
        backend: BackendHandle,
        view: WeakEntity<OutlookAppView>,
    ) -> Self {
        let columns = vec![
            Column::new("email", "Account Email")
                .width(px(200.))
                .min_width(px(150.))
                .sortable(),
            Column::new("status", "Status")
                .width(px(122.))
                .min_width(px(100.))
                .sortable(),
            Column::new("proto", "Proto")
                .width(px(64.))
                .min_width(px(56.))
                .sortable(),
            Column::new("unread", "Unread")
                .width(px(76.))
                .min_width(px(68.))
                .text_right()
                .sortable(),
            Column::new("checked", "Last Checked")
                .width(px(138.))
                .min_width(px(100.))
                .sortable(),
            Column::new("actions", "Actions")
                .width(px(164.))
                .min_width(px(156.))
                .resizable(false),
        ];
        Self {
            rows,
            columns,
            backend,
            view,
            sort_col: None,
        }
    }

    pub fn set_rows(&mut self, mut rows: Vec<Account>) {
        if let Some((col_ix, sort)) = self.sort_col {
            sort_accounts(&mut rows, col_ix, sort);
        }
        self.rows = rows;
    }

    pub fn account_id_at(&self, row_ix: usize) -> Option<i64> {
        self.rows.get(row_ix).map(|a| a.id)
    }

    pub fn rows_len(&self) -> usize {
        self.rows.len()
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
        self.columns[col_ix].clone()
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
        for (i, c) in self.columns.iter_mut().enumerate() {
            if i == col_ix {
                *c = c.clone().sort(sort);
            } else if c.sort.is_some() {
                *c = c.clone().sort(ColumnSort::Default);
            }
        }
        self.sort_col = match sort {
            ColumnSort::Default => None,
            other => Some((col_ix, other)),
        };
        sort_accounts(&mut self.rows, col_ix, sort);
        cx.notify();
    }

    fn cell_label(&self, row_ix: usize, col_ix: usize, _cx: &App) -> Option<SharedString> {
        let acct = self.rows.get(row_ix)?;
        match col_ix {
            0 => Some(acct.email.clone().into()),
            1 => Some(acct.status.label().into()),
            2 => Some(acct.protocol.label().into()),
            3 => Some(acct.unread_count.to_string().into()),
            4 => Some(format_relative_ts(acct.last_checked_at).into()),
            _ => None,
        }
    }

    fn cell_text(&self, row_ix: usize, col_ix: usize, _cx: &App) -> String {
        let Some(acct) = self.rows.get(row_ix) else {
            return String::new();
        };
        match col_ix {
            0 => acct.email.clone(),
            1 => acct.status.label().to_owned(),
            2 => acct.protocol.label().to_owned(),
            3 => acct.unread_count.to_string(),
            4 => format_relative_ts(acct.last_checked_at),
            _ => String::new(),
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
        let Some(acct) = self.rows.get(row_ix) else {
            return div().into_any_element();
        };
        let muted = cx.theme().muted_foreground;
        let id = acct.id;

        match col_ix {
            0 => div()
                .h_flex()
                .items_center()
                .size_full()
                .min_w_0()
                .text_sm()
                .truncate()
                .child(acct.email.clone())
                .into_any_element(),
            1 => div()
                .h_flex()
                .items_center()
                .size_full()
                .child(status_tag(acct.status))
                .into_any_element(),
            2 => div()
                .h_flex()
                .items_center()
                .size_full()
                .child(Tag::secondary().child(acct.protocol.label()))
                .into_any_element(),
            3 => div()
                .h_flex()
                .items_center()
                .justify_end()
                .size_full()
                .text_xs()
                .font_medium()
                .child(acct.unread_count.to_string())
                .into_any_element(),
            4 => {
                let detail_text = match &acct.last_error_code {
                    Some(code) if acct.status != AccountStatus::Ok => {
                        format!("{} ({code})", format_relative_ts(acct.last_checked_at))
                    }
                    _ => format_relative_ts(acct.last_checked_at),
                };
                div()
                    .h_flex()
                    .items_center()
                    .size_full()
                    .min_w_0()
                    .text_xs()
                    .text_color(muted)
                    .truncate()
                    .child(detail_text)
                    .into_any_element()
            }
            _ => {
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
                            .xsmall()
                            .outline()
                            .label("Cancel")
                            .on_click(move |_, _, _| {
                                b.cancel_login(id);
                            }),
                    );
                } else if needs_login {
                    let b1 = backend.clone();
                    let b2 = backend.clone();
                    actions = actions
                        .child(
                            Button::new(SharedString::from(format!("login-{id}")))
                                .xsmall()
                                .primary()
                                .label("Sign in")
                                .on_click(move |_, _, _| {
                                    b1.start_browser_login(id);
                                }),
                        )
                        .child(
                            Button::new(SharedString::from(format!("dev-{id}")))
                                .xsmall()
                                .outline()
                                .label("Device")
                                .on_click(move |_, _, _| {
                                    b2.start_device_code_login(id);
                                }),
                        );
                } else {
                    let b_chk = backend.clone();
                    let v_open = view_weak.clone();
                    actions = actions
                        .child(
                            Button::new(SharedString::from(format!("check-{id}")))
                                .xsmall()
                                .outline()
                                .label("Check")
                                .on_click(move |_, _, _| {
                                    b_chk.trigger_check_account(id);
                                }),
                        )
                        .child(
                            Button::new(SharedString::from(format!("open-{id}")))
                                .xsmall()
                                .outline()
                                .label("Open")
                                .on_click(move |_, _, cx| {
                                    let _ = v_open
                                        .update(cx, |v, cx| v.open_mailbox_for_account(id, cx));
                                }),
                        );
                }

                let has_token = acct.has_refresh_token;
                let has_pw = acct.has_stored_password;
                actions = actions.child(
                    Button::new(SharedString::from(format!("more-{id}")))
                        .xsmall()
                        .ghost()
                        .icon(Icon::empty().path("icons/ellipsis.svg"))
                        .dropdown_menu_with_anchor(
                            Anchor::TopRight,
                            move |mut menu, _window, _cx| {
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

fn sort_accounts(rows: &mut [Account], col_ix: usize, sort: ColumnSort) {
    let asc = match sort {
        ColumnSort::Ascending | ColumnSort::Default => true,
        ColumnSort::Descending => false,
    };
    rows.sort_by(|a, b| {
        let ord = match col_ix {
            0 => a.email.cmp(&b.email),
            1 => a.status.label().cmp(b.status.label()),
            2 => a.protocol.label().cmp(b.protocol.label()),
            3 => a.unread_count.cmp(&b.unread_count),
            4 => a.last_checked_at.cmp(&b.last_checked_at),
            _ => a.email.cmp(&b.email),
        };
        if asc { ord } else { ord.reverse() }
    });
}
