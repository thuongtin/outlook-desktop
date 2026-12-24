//! `Esc` closes one layer at a time, and accounts are only deleted after the
//! question about exactly those accounts is answered.

use gpui_kit::{
    Entity, Focusable as _, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, TestAppContext,
    VisualTestContext, point, px, size,
};

use super::selection_direction_tests::open_app;
use crate::state::{NavTab, OutlookAppView};

fn open_accounts(cx: &mut TestAppContext) -> (Entity<OutlookAppView>, &mut VisualTestContext) {
    let (view, cx) = open_app(cx);
    cx.update(|_, cx| crate::keybindings::register_keybindings(cx));
    cx.simulate_resize(size(px(1024.), px(700.)));
    cx.update(|_, cx| view.update(cx, |view, cx| view.show_tab(NavTab::Accounts, cx)));
    cx.run_until_parked();
    (view, cx)
}

fn press(keys: &str, cx: &mut VisualTestContext) {
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
}

fn menu_open(view: &Entity<OutlookAppView>, cx: &mut VisualTestContext) -> bool {
    cx.read(|cx| view.read(cx).row_menu.is_some())
}

fn selected(view: &Entity<OutlookAppView>, cx: &mut VisualTestContext) -> Vec<i64> {
    cx.read(|cx| view.read(cx).selected_account_ids(cx))
}

fn ids(view: &Entity<OutlookAppView>, cx: &mut VisualTestContext) -> Vec<i64> {
    cx.read(|cx| view.read(cx).accounts.iter().map(|a| a.id).collect())
}

fn right_click_a_row(view: &Entity<OutlookAppView>, cx: &mut VisualTestContext) {
    for y in (100..700).step_by(10) {
        let position = point(px(500.), px(y as f32));
        cx.simulate_event(MouseDownEvent {
            position,
            modifiers: Modifiers::default(),
            button: MouseButton::Right,
            click_count: 1,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            position,
            modifiers: Modifiers::default(),
            button: MouseButton::Right,
            click_count: 1,
        });
        cx.run_until_parked();
        if menu_open(view, cx) {
            return;
        }
    }
    panic!("no account row found");
}

#[gpui_kit::test]
fn escape_closes_the_row_menu_before_the_selection(cx: &mut TestAppContext) {
    let (view, cx) = open_accounts(cx);

    right_click_a_row(&view, cx);
    let row = selected(&view, cx);
    assert_eq!(row.len(), 1);
    // The menu keeps the focus the right click gave it.
    cx.update(|window, cx| {
        let menu = &view.read(cx).row_menu.as_ref().unwrap().menu;
        assert!(menu.focus_handle(cx).is_focused(window));
    });
    press("escape", cx);
    assert!(!menu_open(&view, cx));
    assert_eq!(selected(&view, cx), row);
    press("escape", cx);
    assert!(selected(&view, cx).is_empty());

    press("down", cx);
    press("shift-f10", cx);
    assert!(menu_open(&view, cx));
    press("escape", cx);
    assert!(!menu_open(&view, cx));
    assert_eq!(selected(&view, cx).len(), 1);
}

#[gpui_kit::test]
fn cancelling_a_delete_keeps_accounts_and_selection(cx: &mut TestAppContext) {
    let (view, cx) = open_accounts(cx);
    let all = ids(&view, cx);
    press("down shift-down", cx);
    let chosen = selected(&view, cx);
    assert_eq!(chosen.len(), 2);

    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.ask_delete_accounts(chosen.clone(), window, cx)
        })
    });
    cx.run_until_parked();
    // No button has the focus, and the screen behind gets no keys.
    press("enter", cx);
    press("secondary-a", cx);
    press("secondary-k", cx);
    cx.read(|cx| {
        assert!(view.read(cx).pending_delete.is_some());
        assert!(!view.read(cx).palette.open);
    });
    press("escape", cx);

    cx.read(|cx| assert!(view.read(cx).pending_delete.is_none()));
    assert_eq!(ids(&view, cx), all);
    assert_eq!(selected(&view, cx), chosen);
}

#[gpui_kit::test]
fn confirming_deletes_the_accounts_asked_about(cx: &mut TestAppContext) {
    let (view, cx) = open_accounts(cx);
    let all = ids(&view, cx);
    press("down shift-down", cx);
    let asked = selected(&view, cx);

    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.ask_delete_accounts(asked.clone(), window, cx);
            // The selection moving afterwards changes nothing.
            view.select_all_accounts(cx);
            view.confirm_delete(window, cx);
        })
    });
    cx.run_until_parked();
    cx.update(|_, cx| view.update(cx, |view, cx| view.refresh_from_store(cx)));

    let left = ids(&view, cx);
    let expected: Vec<i64> = all.into_iter().filter(|id| !asked.contains(id)).collect();
    assert_eq!(left, expected);
}

#[gpui_kit::test]
fn escape_clears_the_account_filter_then_leaves_it(cx: &mut TestAppContext) {
    let (view, cx) = open_accounts(cx);
    for tab in [NavTab::Accounts, NavTab::Mailbox] {
        let input = cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.show_tab(tab, cx);
                view.focus_search_or_filter(window, cx);
                if tab == NavTab::Accounts {
                    view.account_filter_input.clone()
                } else {
                    view.mailbox_account_search_input.clone()
                }
            })
        });
        cx.run_until_parked();
        cx.simulate_input("abc");
        cx.run_until_parked();

        press("escape", cx);
        cx.update(|window, cx| {
            assert_eq!(input.read(cx).value().as_ref(), "", "{tab:?}");
            assert!(input.focus_handle(cx).is_focused(window), "{tab:?}");
        });
        press("escape", cx);
        cx.update(|window, cx| {
            assert!(!input.focus_handle(cx).is_focused(window), "{tab:?}");
        });
    }
}
