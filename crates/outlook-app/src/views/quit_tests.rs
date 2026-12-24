//! `Cmd+Q` must quit from wherever the focus is, and the app menu must offer it.

use gpui_kit::{Focusable as _, TestAppContext, VisualTestContext};
use outlook_core::ReplyMode;

use super::selection_direction_tests::open_app;
use crate::bridge_send::ReplyController;
use crate::state::{NavTab, OutlookAppView};

const QUIT: &str = "outlook_desktop::Quit";

/// The names of the actions that `cmd-q` ran.
fn press_cmd_q(cx: &mut VisualTestContext) -> Vec<&'static str> {
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sink = seen.clone();
    let observer = cx.update(|_, cx| {
        cx.observe_keystrokes(move |event, _, _| {
            if let Some(action) = &event.action {
                sink.borrow_mut().push(action.name());
            }
        })
    });
    cx.simulate_keystrokes("cmd-q");
    cx.run_until_parked();
    drop(observer);
    seen.take()
}

fn open(cx: &mut TestAppContext) -> (gpui_kit::Entity<OutlookAppView>, &mut VisualTestContext) {
    let (view, cx) = open_app(cx);
    cx.update(|_, cx| crate::keybindings::register_keybindings(cx));
    cx.run_until_parked();
    (view, cx)
}

fn run(
    view: &gpui_kit::Entity<OutlookAppView>,
    cx: &mut VisualTestContext,
    f: impl FnOnce(&mut OutlookAppView, &mut gpui_kit::Window, &mut gpui_kit::Context<OutlookAppView>),
) {
    cx.update(|window, cx| view.update(cx, |view, cx| f(view, window, cx)));
    cx.run_until_parked();
}

#[gpui_kit::test]
fn cmd_q_quits_wherever_the_focus_is(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    assert_eq!(press_cmd_q(cx), [QUIT], "mailbox");

    run(&view, cx, |view, window, cx| {
        view.show_tab(NavTab::Search, cx);
        view.focus_search_or_filter(window, cx);
    });
    cx.update(|window, cx| {
        let input = view.read(cx).search_input.clone();
        assert!(input.focus_handle(cx).is_focused(window));
    });
    assert_eq!(press_cmd_q(cx), [QUIT], "text input");

    run(&view, cx, |view, window, cx| {
        view.open_command_palette(crate::palette::PaletteMode::All, window, cx)
    });
    assert_eq!(press_cmd_q(cx), [QUIT], "command palette");

    run(&view, cx, |view, window, cx| {
        view.close_command_palette(window, cx);
        view.open_import_modal(window, cx);
    });
    assert_eq!(press_cmd_q(cx), [QUIT], "import dialog");

    run(&view, cx, |view, window, cx| {
        view.close_import_modal(window, cx);
        view.show_tab(NavTab::Accounts, cx);
        let first = view.accounts.first().unwrap().id;
        view.ask_delete_accounts(vec![first], window, cx);
    });
    cx.read(|cx| assert!(view.read(cx).pending_delete.is_some()));
    assert_eq!(press_cmd_q(cx), [QUIT], "delete dialog");
}

/// Quitting from the menu, the Dock or `Cmd+Q` all end in `App::shutdown`.
#[gpui_kit::test]
fn shutting_down_saves_the_reply_being_typed(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    let (replies, message_id) = cx.read(|cx| {
        let view = view.read(cx);
        (
            view.backend.replies().clone(),
            view.selected_message_id.unwrap(),
        )
    });
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(replies.prepare(message_id, ReplyMode::Reply))
        .unwrap();
    // Leaving the message and coming back opens its draft.
    run(&view, cx, |view, window, cx| {
        view.show_tab(NavTab::Accounts, cx);
        view.sync_compose(window, cx);
        view.show_tab(NavTab::Mailbox, cx);
        view.sync_compose(window, cx);
    });
    cx.update(|window, cx| {
        let input = view
            .read(cx)
            .compose
            .session
            .as_ref()
            .unwrap()
            .input
            .clone();
        input.update(cx, |input, cx| input.focus(window, cx));
    });
    cx.simulate_input("typed just before quitting");
    cx.run_until_parked();
    assert_eq!(press_cmd_q(cx), [QUIT], "reply box");
    let stored = |replies: &ReplyController| replies.unsent_for(message_id).unwrap().content;
    assert_eq!(stored(&replies).body_text, "", "autosave has not fired yet");

    cx.cx.update(|cx| cx.shutdown());

    assert_eq!(stored(&replies).body_text, "typed just before quitting");
}

#[gpui_kit::test]
fn the_app_menu_offers_quit(cx: &mut TestAppContext) {
    let (_, cx) = open(cx);
    let menus = cx.update(|_, cx| cx.get_menus()).unwrap_or_default();
    let items: Vec<_> = menus
        .iter()
        .flat_map(|menu| &menu.items)
        .filter_map(|item| match item {
            gpui_kit::OwnedMenuItem::Action { name, action, .. } => {
                Some((name.as_str(), action.name()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(menus.len(), 1);
    assert_eq!(items, [("Quit Outlook Desktop", QUIT)]);
}
