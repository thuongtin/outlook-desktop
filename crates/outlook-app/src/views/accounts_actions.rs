//! State changes of the Accounts screen: visible order, selection, keyboard and
//! the row menu.

use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::*;
use gpui_kit::*;
use outlook_core::{Account, AccountStatus};

use crate::account_view::{self, needs_sign_in};
use crate::state::OutlookAppView;

pub const CTX_ACCOUNTS: &str = "OutlookAccounts";

actions!(
    outlook_accounts,
    [
        AccountUp,
        AccountDown,
        AccountExtendUp,
        AccountExtendDown,
        AccountSelectAll,
        AccountPrimary,
        AccountOpenMailbox,
        AccountMenu,
    ]
);

pub fn register_keybindings(cx: &mut App) {
    let context = Some(CTX_ACCOUNTS);
    cx.bind_keys([
        KeyBinding::new("up", AccountUp, context),
        KeyBinding::new("down", AccountDown, context),
        KeyBinding::new("shift-up", AccountExtendUp, context),
        KeyBinding::new("shift-down", AccountExtendDown, context),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-a", AccountSelectAll, context),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-a", AccountSelectAll, context),
        KeyBinding::new("enter", AccountPrimary, context),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-enter", AccountOpenMailbox, context),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-enter", AccountOpenMailbox, context),
        KeyBinding::new("shift-f10", AccountMenu, context),
    ]);
}

/// The row menu while it is open.
pub struct RowMenu {
    pub menu: Entity<PopupMenu>,
    pub position: Point<Pixels>,
    _dismiss: Subscription,
}

impl OutlookAppView {
    /// The shown accounts in two groups, in the order the screen draws them.
    pub fn account_groups(&self, cx: &App) -> (Vec<&Account>, Vec<&Account>) {
        let text = self.account_filter_input.read(cx).value();
        let mut rows = account_view::filtered(&self.accounts, self.status_filter, &text);
        account_view::sort(&mut rows, self.account_sort);
        account_view::group(&rows)
    }

    pub fn account_order(&self, cx: &App) -> Vec<i64> {
        let (needs, healthy) = self.account_groups(cx);
        needs.iter().chain(&healthy).map(|a| a.id).collect()
    }

    /// Drops rows that are no longer shown from the selection.
    pub fn sync_account_selection(&mut self, cx: &mut Context<Self>) {
        let order = self.account_order(cx);
        self.account_selection.retain(&order);
        cx.notify();
    }

    /// The selected accounts, top to bottom.
    pub fn selected_account_ids(&self, cx: &App) -> Vec<i64> {
        self.account_selection.in_order(&self.account_order(cx))
    }

    pub fn account_clicked(
        &mut self,
        id: i64,
        modifiers: Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if modifiers.shift {
            let order = self.account_order(cx);
            self.account_selection
                .extend(id, modifiers.secondary(cx), &order);
        } else if modifiers.secondary(cx) {
            self.account_selection.toggle(id);
        } else {
            self.account_selection.only(id);
        }
        self.accounts_focus.focus(window, cx);
        cx.notify();
    }

    pub fn step_account(&mut self, delta: isize, extend: bool, cx: &mut Context<Self>) {
        let order = self.account_order(cx);
        if let Some(id) = self.account_selection.step(delta, extend, &order) {
            crate::views::accounts_rows::scroll_to_account(self, id, cx);
        }
        cx.notify();
    }

    pub fn select_all_accounts(&mut self, cx: &mut Context<Self>) {
        let order = self.account_order(cx);
        self.account_selection.select_all(&order);
        cx.notify();
    }

    fn cursor_account(&self) -> Option<&Account> {
        let id = self.account_selection.cursor()?;
        self.accounts.iter().find(|a| a.id == id)
    }

    /// Enter: the button the row shows.
    pub fn run_primary_account_action(&mut self, cx: &mut Context<Self>) {
        let Some(account) = self.cursor_account() else {
            return;
        };
        let id = account.id;
        if account.status == AccountStatus::LoggingIn {
            self.backend.cancel_login(id);
        } else if needs_sign_in(account) {
            self.backend.start_browser_login(id);
        } else {
            self.backend.trigger_check_account(id);
        }
        cx.notify();
    }

    pub fn open_cursor_mailbox(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.cursor_account().map(|a| a.id) {
            self.open_mailbox_for_account(id, cx);
        }
    }

    /// Shift+F10 opens the menu of the row the keyboard is on.
    pub fn open_cursor_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.account_selection.cursor() else {
            return;
        };
        let viewport = window.viewport_size();
        let position = point(viewport.width * 0.4, viewport.height * 0.3);
        self.open_account_menu(id, position, window, cx);
    }

    pub fn open_account_menu(
        &mut self,
        id: i64,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(account) = self.accounts.iter().find(|a| a.id == id).cloned() else {
            return;
        };
        if !self.account_selection.contains(id) {
            self.account_selection.only(id);
        }
        let view = cx.entity().downgrade();
        let backend = self.backend.clone();
        let menu = PopupMenu::build(window, cx, move |mut menu, _, _| {
            let item = |label: &'static str, icon: &'static str| {
                PopupMenuItem::new(label).icon(Icon::empty().path(icon))
            };
            if account.status == AccountStatus::LoggingIn {
                let b = backend.clone();
                menu = menu.item(
                    item("Cancel Sign-in", "icons/log-out.svg")
                        .on_click(move |_, _, _| b.cancel_login(id)),
                );
            }
            if account.has_refresh_token {
                let v = view.clone();
                menu = menu.item(item("Open Mailbox", "icons/mail.svg").on_click(
                    move |_, _, cx| {
                        let _ = v.update(cx, |v, cx| v.open_mailbox_for_account(id, cx));
                    },
                ));
                let b = backend.clone();
                menu = menu.item(
                    item("Check Account Now", "icons/refresh-cw.svg")
                        .on_click(move |_, _, _| b.trigger_check_account(id)),
                );
            }
            if needs_sign_in(&account) {
                let b = backend.clone();
                menu = menu.item(
                    item("Sign In (Browser)", "icons/log-in.svg")
                        .on_click(move |_, _, _| b.start_browser_login(id)),
                );
                let b = backend.clone();
                menu = menu.item(
                    item("Sign In (Device Code)", "icons/log-in.svg")
                        .on_click(move |_, _, _| b.start_device_code_login(id)),
                );
            }
            if account.has_stored_password {
                let b = backend.clone();
                menu = menu.item(item("Copy Password", "icons/key-round.svg").on_click(
                    move |_, window, cx| {
                        if let Some(pw) = b.get_stored_password(id) {
                            cx.write_to_clipboard(ClipboardItem::new_string(
                                pw.expose().to_owned(),
                            ));
                            window.push_notification(
                                Notification::info("Password copied to clipboard"),
                                cx,
                            );
                        }
                    },
                ));
            }
            if let Some(code) = account.last_error_code.clone() {
                menu = menu.item(
                    item("Copy Error Code", "icons/copy.svg")
                        .on_click(move |_, window, cx| copy_error_code(&code, window, cx)),
                );
            }
            if account.has_refresh_token {
                let b = backend.clone();
                menu = menu.item(
                    item("Sign Out", "icons/log-out.svg")
                        .on_click(move |_, _, _| b.sign_out_account(id)),
                );
            }
            let v = view.clone();
            menu.separator()
                .item(item("Delete Account", "icons/trash.svg").danger().on_click(
                    move |_, window, cx| {
                        let _ = v.update(cx, |v, cx| v.ask_delete_accounts(vec![id], window, cx));
                    },
                ))
        });
        menu.focus_handle(cx).focus(window, cx);
        let dismiss = cx.subscribe_in(&menu, window, |this, _, _: &DismissEvent, window, cx| {
            this.row_menu = None;
            // The delete question opened from this menu keeps the focus.
            if this.active_tab == crate::state::NavTab::Accounts && this.pending_delete.is_none() {
                this.accounts_focus.focus(window, cx);
            }
            cx.notify();
        });
        self.row_menu = Some(RowMenu {
            menu,
            position,
            _dismiss: dismiss,
        });
        cx.notify();
    }
}

pub fn copy_error_code(code: &str, window: &mut Window, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(code.to_owned()));
    window.push_notification(Notification::info("Error code copied to clipboard"), cx);
}
