use crate::keybindings::{
    AccountNext, AccountPrevious, FindMail, MailDown, MailOpen, MailUp, primary_mod_label,
};
use crate::mailbox_window::{PAGE, ROW};
use gpui_kit::component::button::*;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use outlook_core::MessageSummary;

use crate::state::OutlookAppView;
use crate::ui;
use crate::views::account_column::{COLUMN_FROM, COLUMN_W, render_account_column, short_email};
use crate::views::format_relative_ts;
use crate::views::mailbox_reader::render_message_reader;

pub(crate) const LIST_W: f32 = 380.;
pub(crate) const NARROW_LIST_W: f32 = 300.;

pub fn render_mailbox_view(
    view: &OutlookAppView,
    window: &mut Window,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    let width = f32::from(window.viewport_size().width);
    let wide = width >= COLUMN_FROM;
    let compact = width < 780.;
    let reading = compact
        && view.compact_reader
        && !view.mailbox_picker_open
        && view.selected_message_id.is_some();
    if reading {
        return div()
            .v_flex()
            .size_full()
            .min_h_0()
            .child(
                div()
                    .h_flex()
                    .px_3()
                    .py_1()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        Button::new("mb-back")
                            .ghost()
                            .small()
                            .label("‹  Messages")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.compact_reader = false;
                                this.focus_handle.focus(window, cx);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(render_message_reader(view, window, cx)),
            )
            .into_any_element();
    }
    let border = cx.theme().border;
    // A narrow window shows the accounts where the messages are.
    let picking = !wide && view.mailbox_picker_open;
    let list_w = if compact {
        (width - super::shell::RAIL_W).max(0.)
    } else if width >= 1180. {
        LIST_W
    } else {
        NARROW_LIST_W
    };

    let left = if picking {
        render_account_column(view, true, cx)
            .w(px(list_w))
            .into_any_element()
    } else {
        div()
            .v_flex()
            .w(px(list_w))
            .flex_shrink_0()
            .h_full()
            .min_h_0()
            .border_r_1()
            .border_color(border)
            .child(list_header(view, !wide, cx))
            .child(message_list(view, window, cx))
            .child(page_controls(view, cx))
            .into_any_element()
    };
    if compact {
        return left;
    }
    let reader = render_message_reader(view, window, cx);

    div()
        .h_flex()
        .items_stretch()
        .size_full()
        .min_h_0()
        .overflow_hidden()
        .when(wide, |el| {
            el.child(render_account_column(view, false, cx).w(px(COLUMN_W)))
        })
        .child(left)
        .child(
            div()
                .flex_1()
                .h_full()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .child(reader),
        )
        .into_any_element()
}

fn folder_name(view: &OutlookAppView) -> String {
    if view.selected_account_id.is_none() {
        return "Unified Inbox".into();
    }
    view.selected_folder_id
        .and_then(|fid| view.folders.iter().find(|f| f.id == fid))
        .map(|f| f.display_name.clone())
        .unwrap_or_else(|| {
            if view.mailbox_all_folders {
                "All Folders".into()
            } else {
                "Inbox".into()
            }
        })
}

/// The folder title, turned into a menu when the account has more than one.
fn folder_title(view: &OutlookAppView, cx: &mut Context<OutlookAppView>) -> AnyElement {
    let name = folder_name(view);
    let Some(aid) = view.selected_account_id.filter(|_| view.folders.len() > 1) else {
        return div()
            .text_base()
            .font_semibold()
            .truncate()
            .child(name)
            .into_any_element();
    };
    let active = view.selected_folder_id;
    let weak = cx.entity().downgrade();
    Button::new("mb-folder-dropdown")
        .small()
        .ghost()
        .label(name)
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _window, cx| {
            let Some(entity) = weak.upgrade() else {
                return menu;
            };
            let view = entity.read(cx);
            let all = weak.clone();
            menu = menu.item(
                PopupMenuItem::new("All Folders")
                    .checked(view.mailbox_all_folders)
                    .on_click(move |_, _, cx| {
                        let _ = all.update(cx, |this, cx| {
                            if this.selected_account_id != Some(aid) {
                                return;
                            }
                            this.mailbox_all_folders = true;
                            this.selected_folder_id = None;
                            this.selected_message_id = None;
                            this.selected_detail = None;
                            this.refresh_mailbox_data();
                            cx.notify();
                        });
                    }),
            );
            for f in &view.folders {
                let fid = f.id;
                let label = if f.unread_count > 0 {
                    format!("{} ({})", f.display_name, f.unread_count)
                } else {
                    f.display_name.clone()
                };
                let weak = weak.clone();
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .checked(active == Some(fid))
                        .on_click(move |_, _, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                if this.selected_account_id != Some(aid) {
                                    return;
                                }
                                this.mailbox_all_folders = false;
                                this.selected_folder_id = Some(fid);
                                this.selected_message_id = None;
                                this.selected_detail = None;
                                this.refresh_mailbox_data();
                                if this.history_key() == Some((aid, fid)) {
                                    this.backend.trigger_sync_folder(aid, fid);
                                }
                                cx.notify();
                            });
                        }),
                );
            }
            menu
        })
        .into_any_element()
}

fn check_button(view: &OutlookAppView, cx: &mut Context<OutlookAppView>) -> Button {
    let button = Button::new("mb-check")
        .ghost()
        .small()
        .icon(Icon::empty().path("icons/refresh-cw.svg"));
    match view.selected_account_id {
        Some(aid) => {
            button
                .tooltip("Check Account")
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.backend.trigger_check_account(aid);
                    window
                        .push_notification(Notification::info("Checking selected account..."), cx);
                }))
        }
        None => button
            .tooltip("Check All")
            .on_click(cx.listener(|this, _, window, cx| {
                this.backend.trigger_check_all();
                window
                    .push_notification(Notification::info("Checking all eligible accounts..."), cx);
            })),
    }
}

fn list_header(
    view: &OutlookAppView,
    picker_button: bool,
    cx: &mut Context<OutlookAppView>,
) -> Div {
    let border = cx.theme().border;
    let muted = cx.theme().muted_foreground;
    let count = view.messages.len();
    let account = view
        .selected_account_id
        .and_then(|id| view.accounts.iter().find(|a| a.id == id));
    let scope = match account {
        Some(a) => format!("{} · {}", a.email, a.protocol.label()),
        None => format!("{} accounts", view.accounts.len()),
    };
    let segments = ui::segment_track(cx)
        .flex_nowrap()
        .flex_shrink_0()
        .child(
            ui::segment(
                Button::new("mb-filter-all").xsmall().label("All"),
                !view.mailbox_otp_only,
                cx,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.mailbox_otp_only = false;
                this.refresh_mailbox_data();
                cx.notify();
            })),
        )
        .child(
            ui::segment(
                Button::new("mb-filter-otp").xsmall().label("OTP Only"),
                view.mailbox_otp_only,
                cx,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.mailbox_otp_only = true;
                this.refresh_mailbox_data();
                cx.notify();
            })),
        );

    div()
        .v_flex()
        .flex_shrink_0()
        .border_b_1()
        .border_color(border)
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_1()
                .h(px(46.))
                .px_3()
                .when(picker_button, |el| {
                    el.child(
                        Button::new("mb-account-picker-trigger")
                            .ghost()
                            .small()
                            .icon(Icon::empty().path("icons/users.svg"))
                            .tooltip("Choose account")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.focus_handle.focus(window, cx);
                                this.mailbox_picker_open = true;
                                cx.notify();
                            })),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_flex()
                        .child(folder_title(view, cx)),
                )
                .child(
                    Button::new("mb-find")
                        .small()
                        .ghost()
                        .icon(Icon::empty().path("icons/search.svg"))
                        .tooltip(format!(
                            "Search saved mail · {}",
                            primary_mod_label("Shift+F")
                        ))
                        .on_click(cx.listener(|this, _, window, cx| this.find_mail(window, cx))),
                )
                .child(check_button(view, cx)),
        )
        .child(
            div()
                .px_4()
                .pb_1p5()
                .text_xs()
                .text_color(muted)
                .truncate()
                .child(scope),
        )
        .child(
            div()
                .h_flex()
                .items_center()
                .justify_between()
                .px_3()
                .pb_2()
                .child(segments)
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(format!("{count} shown")),
                ),
        )
}

fn page_controls(view: &OutlookAppView, cx: &mut Context<OutlookAppView>) -> Div {
    let controls = div()
        .h_flex()
        .flex_shrink_0()
        .items_center()
        .gap_1()
        .px_2()
        .py_1p5()
        .border_t_1()
        .border_color(cx.theme().border)
        .text_xs()
        .child(
            div().debug_selector(|| "mb-prev".into()).child(
                Button::new("mb-prev")
                    .ghost()
                    .xsmall()
                    .label("Prev")
                    .disabled(view.pages.before.is_empty())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.pages.before.pop();
                        this.reset_position();
                        this.refresh_mailbox_data();
                        cx.notify();
                    })),
            ),
        )
        .child(if view.pages.capacity == PAGE {
            (view.pages.before.len() + 1).to_string()
        } else {
            format!(
                "{}–{}",
                view.pages.before.len() + 1,
                view.pages.before.len() + view.pages.capacity / PAGE
            )
        })
        .child(
            div().debug_selector(|| "mb-next".into()).child(
                Button::new("mb-next")
                    .ghost()
                    .xsmall()
                    .label("Next")
                    .disabled(!view.pages.more)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.pages.more {
                            for page in this.messages.as_chunks::<PAGE>().0 {
                                let last = &page[PAGE - 1];
                                this.pages.before.push((last.received_at, last.id));
                            }
                            this.reset_position();
                            this.refresh_mailbox_data();
                            cx.notify();
                        }
                    })),
            ),
        )
        .child(div().flex_1());
    if view.pages.read_failed {
        return controls.child(
            Button::new("mb-retry-cache")
                .small()
                .label("Retry cache")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.refresh_mailbox_data();
                    cx.notify();
                })),
        );
    }
    if view.pages.reading {
        return controls.child("Loading…");
    }
    let Some(key @ (aid, fid)) = view.history_key() else {
        return controls.child(if view.pages.more {
            "Cached mail"
        } else {
            "End of cache"
        });
    };
    let loading = view.pages.loading.contains(&key);
    let failed = view.pages.failed.contains(&key);
    let complete = view.backend.history_complete(aid, fid);
    let button = |restart: bool, label: &'static str, cx: &mut Context<OutlookAppView>| {
        Button::new(if restart { "mb-restart" } else { "mb-older" })
            .small()
            .ghost()
            .label(label)
            .disabled(loading)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.load_history(key, restart, cx);
            }))
    };
    if loading {
        controls.child("Loading…")
    } else if failed {
        controls
            .child(
                div()
                    .debug_selector(|| "retry-older".into())
                    .child(button(false, "Retry", cx)),
            )
            .child(button(true, "Restart", cx))
    } else if complete {
        controls.child("End").child(button(true, "Rescan", cx))
    } else {
        controls.child(div().debug_selector(|| "load-older".into()).child(button(
            false,
            "Load older",
            cx,
        )))
    }
}

fn message_list(
    view: &OutlookAppView,
    window: &mut Window,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    let p = ui::palette(cx);
    if view.focus_handle.is_focused(window) {
        view.mail_focus.focus(window, cx);
    }
    let focused = view.mail_focus.is_focused(window);
    let list = div()
        .id("mailbox-list")
        .debug_selector(|| "message-list".into())
        .key_context("MailList")
        .track_focus(&view.mail_focus)
        .on_action(cx.listener(|this, _: &MailUp, window, cx| this.step_mail(-1, window, cx)))
        .on_action(cx.listener(|this, _: &MailDown, window, cx| this.step_mail(1, window, cx)))
        .on_action(cx.listener(|this, _: &MailOpen, window, cx| this.step_mail(0, window, cx)))
        .on_action(cx.listener(|this, _: &AccountPrevious, _, cx| this.step_mail_account(-1, cx)))
        .on_action(cx.listener(|this, _: &AccountNext, _, cx| this.step_mail_account(1, cx)))
        .on_action(cx.listener(|this, _: &FindMail, window, cx| this.find_mail(window, cx)))
        .relative()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .border_1()
        .border_color(ui::color(if focused { p.ring } else { p.canvas }));
    if view.messages.is_empty() {
        let hint = if view.pages.read_failed {
            "Could not read saved mail. Retry below."
        } else if view
            .history_key()
            .is_some_and(|k| view.pages.loading.contains(&k))
        {
            "Loading older mail…"
        } else if view.accounts.is_empty() {
            "Add an account in Accounts to get started."
        } else if view.mailbox_otp_only {
            "No saved codes. Try All or load older mail."
        } else {
            "No saved mail here. Check the account or choose another folder."
        };
        return list
            .v_flex()
            .items_center()
            .p_6()
            .gap_3()
            .text_sm()
            .text_color(ui::color(p.text_muted))
            .child(Icon::empty().path("icons/inbox.svg").size_6())
            .child(hint)
            .into_any_element();
    }
    let rows = uniform_list(
        "mail-rows",
        view.messages.len(),
        cx.processor(|view, range: std::ops::Range<usize>, _, cx| {
            view.visible_mail(range.clone(), cx);
            range
                .filter_map(|i| view.messages.get(i))
                .map(|msg| {
                    message_row(
                        msg,
                        view.selected_message_id == Some(msg.id),
                        view.selected_account_id.is_none(),
                        cx,
                    )
                })
                .collect::<Vec<_>>()
        }),
    )
    .track_scroll(&view.pages.scroll)
    .size_full();
    list.child(rows)
        .child(Scrollbar::vertical(&view.pages.scroll))
        .into_any_element()
}

impl OutlookAppView {
    fn select_mail(&mut self, id: i64, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.compact_reader = open;
        if open && f32::from(window.viewport_size().width) < 780. {
            self.focus_handle.focus(window, cx);
        } else {
            self.mail_focus.focus(window, cx);
        }
        if self.selected_message_id != Some(id) || self.selected_detail.is_none() {
            self.selected_message_id = Some(id);
            self.selected_detail = None;
            self.body_error = None;
            self.backend.trigger_load_message_body(id, false);
        }
        cx.notify();
    }

    fn step_mail(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.messages.is_empty() {
            return;
        }
        let i = self
            .messages
            .iter()
            .position(|m| Some(m.id) == self.selected_message_id)
            .map(|i| i.saturating_add_signed(delta).min(self.messages.len() - 1))
            .unwrap_or_default();
        self.pages.scroll.scroll_to_item(i, ScrollStrategy::Nearest);
        self.select_mail(self.messages[i].id, delta == 0, window, cx);
    }

    fn step_mail_account(&mut self, delta: isize, cx: &mut Context<Self>) {
        let shown = super::account_column::matching(self, cx);
        let pos = shown
            .iter()
            .position(|&i| Some(self.accounts[i].id) == self.selected_account_id)
            .map(|i| i + 1)
            .unwrap_or(0);
        let next = pos.saturating_add_signed(delta).min(shown.len());
        let id = next.checked_sub(1).map(|i| self.accounts[shown[i]].id);
        if id != self.selected_account_id {
            self.select_mailbox_scope(id, cx);
            self.column_scroll
                .scroll_to_item(next, ScrollStrategy::Nearest);
        }
    }

    fn find_mail(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.active_tab = crate::state::NavTab::Search;
        self.change_search_account(self.selected_account_id, cx);
        self.focus_search_or_filter(window, cx);
    }
}

fn message_row(
    msg: &MessageSummary,
    selected: bool,
    unified: bool,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    let p = ui::palette(cx);
    let muted = cx.theme().muted_foreground;
    let mid = msg.id;
    let unread = !msg.is_read;
    let mut sender = if msg.sender_name.is_empty() {
        msg.sender_email.clone()
    } else {
        msg.sender_name.clone()
    };
    if unified {
        sender = format!("{sender} · {}", short_email(&msg.account_email).0);
    }
    let subject = if msg.subject.is_empty() {
        "(No subject)".to_owned()
    } else {
        msg.subject.clone()
    };
    let dot = div()
        .absolute()
        .left(px(10.))
        .top(px(14.))
        .size(px(7.))
        .rounded_full()
        .bg(ui::color(p.accent_text));

    ui::list_row(
        div().id(SharedString::from(format!("msg-row-{mid}"))),
        selected,
        cx,
    )
    .relative()
    .v_flex()
    .justify_center()
    .w_full()
    .h(px(ROW))
    .flex_shrink_0()
    .mr_1()
    .pl(px(26.))
    .pr_3()
    .gap_0p5()
    .on_click(cx.listener(move |this, _, window, cx| {
        this.select_mail(mid, true, window, cx);
    }))
    .when(selected, |el| {
        el.child(
            div()
                .absolute()
                .left_0()
                .top_2()
                .bottom_2()
                .w(px(3.))
                .rounded_full()
                .bg(ui::color(p.ring)),
        )
    })
    .when(unread, |el| el.child(dot))
    .child(
        div()
            .h_flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .when(unread, |el| el.font_semibold())
                    .truncate()
                    .child(sender),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(muted)
                    .child(format_relative_ts(Some(msg.received_at))),
            ),
    )
    .child(
        div()
            .h_flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .when(unread, |el| el.font_semibold())
                    .truncate()
                    .child(subject),
            )
            .when_some(msg.otp_code.clone(), |el, otp| {
                el.child(ui::code_chip(otp, cx))
            }),
    )
    .child(
        div()
            .text_xs()
            .truncate()
            .text_color(muted)
            .child(if unified {
                msg.account_email.clone()
            } else {
                msg.snippet.clone()
            }),
    )
    .into_any_element()
}
