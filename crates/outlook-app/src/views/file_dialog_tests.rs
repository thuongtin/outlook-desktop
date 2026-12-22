//! Drives `pick_then` with a stand-in for the native dialog whose result the
//! test controls.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::{Entity, TestAppContext, VisualTestContext};
use tokio::sync::oneshot;

use super::selection_direction_tests::open_app;
use crate::state::OutlookAppView;

/// What `then` saw: how often it ran, and whether the import modal still
/// accepted the result.
#[derive(Default)]
struct Seen {
    opened: Cell<usize>,
    delivered: Cell<usize>,
    accepted: Cell<bool>,
}

fn click(
    view: &Entity<OutlookAppView>,
    seen: &Rc<Seen>,
    cx: &mut VisualTestContext,
) -> oneshot::Sender<Option<()>> {
    let (answer, result) = oneshot::channel();
    let seen = seen.clone();
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            let session = view.import_modal.session();
            let opened = seen.clone();
            view.pick_then(
                window,
                cx,
                move |_dialog| {
                    opened.opened.set(opened.opened.get() + 1);
                    async move { result.await.ok().flatten() }
                },
                move |view, (), _, _| {
                    seen.delivered.set(seen.delivered.get() + 1);
                    seen.accepted.set(view.import_modal.accepts_pick(session));
                },
            );
        });
    });
    cx.run_until_parked();
    answer
}

#[gpui_kit::test]
fn cancel_changes_nothing_and_allows_another_dialog(cx: &mut TestAppContext) {
    let (view, cx) = open_app(cx);
    let seen = Rc::new(Seen::default());

    click(&view, &seen, cx).send(None).unwrap();
    cx.run_until_parked();
    assert_eq!(seen.delivered.get(), 0);

    let _open = click(&view, &seen, cx);
    assert_eq!(seen.opened.get(), 2);
}

#[gpui_kit::test]
fn clicks_while_a_dialog_is_open_are_ignored(cx: &mut TestAppContext) {
    let (view, cx) = open_app(cx);
    let seen = Rc::new(Seen::default());

    let first = click(&view, &seen, cx);
    let second = click(&view, &seen, cx);
    assert_eq!(seen.opened.get(), 1);
    assert!(second.send(Some(())).is_err());

    first.send(Some(())).unwrap();
    cx.run_until_parked();
    assert_eq!(seen.delivered.get(), 1);
}

#[gpui_kit::test]
fn a_result_after_the_modal_closed_is_rejected(cx: &mut TestAppContext) {
    let (view, cx) = open_app(cx);
    let seen = Rc::new(Seen::default());
    let open_modal = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| view.update(cx, |view, cx| view.open_import_modal(window, cx)));
    };
    let close_modal = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| view.update(cx, |view, cx| view.close_import_modal(window, cx)));
    };

    open_modal(cx);
    let answer = click(&view, &seen, cx);
    answer.send(Some(())).unwrap();
    cx.run_until_parked();
    assert!(seen.accepted.get());

    let answer = click(&view, &seen, cx);
    close_modal(cx);
    answer.send(Some(())).unwrap();
    cx.run_until_parked();
    assert!(!seen.accepted.get());

    // Reopening does not revive a request made before the close.
    open_modal(cx);
    let answer = click(&view, &seen, cx);
    close_modal(cx);
    open_modal(cx);
    seen.accepted.set(true);
    answer.send(Some(())).unwrap();
    cx.run_until_parked();
    assert!(!seen.accepted.get());
}
