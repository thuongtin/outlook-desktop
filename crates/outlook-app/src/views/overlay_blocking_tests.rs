//! The Import modal, the delete dialog and the command palette cover the app,
//! so the mouse must not reach anything behind them. Every check first shows
//! that the same event does reach the app while nothing is open.
//!
//! Where the app draws the window controls, the title bar must stay reachable:
//! Windows asks which control is under the pointer, and a layer that blocks the
//! mouse over the title bar makes it answer "none".

use std::cell::Cell;

use gpui_kit::component::WindowExt as _;
use gpui_kit::{
    Entity, HitboxBehavior, IntoElement, Modifiers, MouseMoveEvent, Pixels, Point, ScrollDelta,
    ScrollEvent, Styled as _, TestAppContext, VisualTestContext, canvas, point, px, size,
};

use super::selection_direction_tests::open_app;
use crate::account_view::StatusFilter;
use crate::palette::PaletteMode;
use crate::state::{NavTab, OutlookAppView};

const WIDTH: f32 = 1024.;
const HEIGHT: f32 = 500.;

thread_local! {
    static TITLE_BAR_REACHED: Cell<bool> = const { Cell::new(false) };
}

/// Sits in the title bar and notes whether the pointer gets there. It reads the
/// same list of hit areas that Windows' window control lookup reads.
pub(super) fn title_bar_probe() -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        |_, hitbox, window, _| {
            window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, _| {
                if phase.bubble() {
                    TITLE_BAR_REACHED.set(hitbox.should_handle_scroll(window));
                }
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

#[derive(Clone, Copy, Debug)]
enum Overlay {
    Import,
    Palette,
    Delete,
}

const OVERLAYS: [Overlay; 3] = [Overlay::Import, Overlay::Palette, Overlay::Delete];

impl Overlay {
    fn set(self, view: &Entity<OutlookAppView>, open: bool, cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            view.update(cx, |view, cx| match (self, open) {
                (Overlay::Import, true) => view.open_import_modal(window, cx),
                (Overlay::Import, false) => view.close_import_modal(window, cx),
                (Overlay::Palette, true) => view.open_command_palette(PaletteMode::All, window, cx),
                (Overlay::Palette, false) => view.close_command_palette(window, cx),
                (Overlay::Delete, true) => {
                    let first = view.accounts.first().unwrap().id;
                    view.ask_delete_accounts(vec![first], window, cx);
                }
                (Overlay::Delete, false) => {
                    view.pending_delete = None;
                    cx.notify();
                }
            });
        });
        cx.run_until_parked();
    }

    fn is_open(self, view: &Entity<OutlookAppView>, cx: &mut VisualTestContext) -> bool {
        cx.read(|cx| match self {
            Overlay::Import => view.read(cx).import_modal.open,
            Overlay::Palette => view.read(cx).palette.open,
            Overlay::Delete => view.read(cx).pending_delete.is_some(),
        })
    }
}

fn open_sized(cx: &mut TestAppContext) -> (Entity<OutlookAppView>, &mut VisualTestContext) {
    let (view, cx) = open_app(cx);
    cx.simulate_resize(size(px(WIDTH), px(HEIGHT)));
    // Holds the file dialog gate, so a stray click on a file button in here
    // cannot open a real system dialog.
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.pick_then(
                window,
                cx,
                |_| std::future::pending::<Option<()>>(),
                |_, _, _, _| {},
            );
        });
    });
    cx.run_until_parked();
    (view, cx)
}

fn show_tab(view: &Entity<OutlookAppView>, tab: NavTab, cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.active_tab = tab;
            cx.notify();
        })
    });
    cx.run_until_parked();
}

fn click(position: Point<Pixels>, cx: &mut VisualTestContext) {
    cx.simulate_click(position, Modifiers::default());
    cx.run_until_parked();
}

fn scroll_down(position: Point<Pixels>, cx: &mut VisualTestContext) {
    cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(-120.))),
        ..Default::default()
    });
    cx.run_until_parked();
}

/// Points in one column where a click changes the Accounts screen behind: the
/// icon rail switches tab, the status column changes the filter.
fn navigation_points(
    view: &Entity<OutlookAppView>,
    x: f32,
    cx: &mut VisualTestContext,
) -> Vec<Point<Pixels>> {
    let mut points = Vec::new();
    for y in (60..HEIGHT as u32).step_by(12) {
        reset_accounts(view, cx);
        let position = point(px(x), px(y as f32));
        click(position, cx);
        if changed(view, cx) {
            points.push(position);
        }
    }
    reset_accounts(view, cx);
    points
}

fn reset_accounts(view: &Entity<OutlookAppView>, cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.set_status_filter(StatusFilter::All, cx);
        })
    });
    show_tab(view, NavTab::Accounts, cx);
}

fn changed(view: &Entity<OutlookAppView>, cx: &mut VisualTestContext) -> bool {
    cx.read(|cx| {
        let view = view.read(cx);
        view.active_tab != NavTab::Accounts || view.status_filter != StatusFilter::All
    })
}

fn clicks_stay_in_the_overlay(overlay: Overlay, cx: &mut TestAppContext) {
    let (view, cx) = open_sized(cx);
    // The rail is on the backdrop. x = 190 is inside either dialog's box.
    let backdrop = navigation_points(&view, 30., cx);
    let inside = navigation_points(&view, 190., cx);
    assert!(!backdrop.is_empty() && !inside.is_empty());

    for position in backdrop.into_iter().chain(inside) {
        reset_accounts(&view, cx);
        overlay.set(&view, true, cx);
        click(position, cx);
        assert!(
            !changed(&view, cx),
            "{overlay:?}: click at {position:?} reached the screen behind"
        );
        overlay.set(&view, false, cx);
    }
}

fn scrolling_stays_in_the_overlay(overlay: Overlay, cx: &mut TestAppContext) {
    let (view, cx) = open_sized(cx);
    show_tab(&view, NavTab::Settings, cx);
    let offset = |cx: &mut VisualTestContext| cx.read(|cx| view.read(cx).settings_scroll.offset());

    // On the backdrop beside the dialog, and on the dialog's top edge.
    for position in [point(px(990.), px(300.)), point(px(512.), px(120.))] {
        let reset = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                view.update(cx, |view, cx| {
                    view.settings_scroll.set_offset(point(px(0.), px(0.)));
                    cx.notify();
                })
            });
            cx.run_until_parked();
        };
        reset(cx);
        let top = offset(cx);
        scroll_down(position, cx);
        assert_ne!(offset(cx), top, "control: {position:?} does not scroll");

        reset(cx);
        overlay.set(&view, true, cx);
        scroll_down(position, cx);
        assert_eq!(
            offset(cx),
            top,
            "{overlay:?}: scroll at {position:?} reached Settings"
        );
        overlay.set(&view, false, cx);
    }
}

#[gpui_kit::test]
fn import_modal_blocks_clicks(cx: &mut TestAppContext) {
    clicks_stay_in_the_overlay(Overlay::Import, cx);
}

#[gpui_kit::test]
fn command_palette_blocks_clicks(cx: &mut TestAppContext) {
    clicks_stay_in_the_overlay(Overlay::Palette, cx);
}

#[gpui_kit::test]
fn import_modal_blocks_scrolling(cx: &mut TestAppContext) {
    scrolling_stays_in_the_overlay(Overlay::Import, cx);
}

#[gpui_kit::test]
fn command_palette_blocks_scrolling(cx: &mut TestAppContext) {
    scrolling_stays_in_the_overlay(Overlay::Palette, cx);
}

#[gpui_kit::test]
fn a_backdrop_click_closes_the_palette_but_not_the_import_modal(cx: &mut TestAppContext) {
    let (view, cx) = open_sized(cx);
    for overlay in [Overlay::Palette, Overlay::Import] {
        overlay.set(&view, true, cx);
        click(point(px(20.), px(250.)), cx);
        assert_eq!(
            overlay.is_open(&view, cx),
            matches!(overlay, Overlay::Import),
            "{overlay:?}"
        );
        overlay.set(&view, false, cx);
    }
}

#[gpui_kit::test]
fn lists_inside_the_overlays_still_scroll(cx: &mut TestAppContext) {
    let (view, cx) = open_sized(cx);
    cx.simulate_resize(size(px(WIDTH), px(900.)));

    Overlay::Palette.set(&view, true, cx);
    let palette = |cx: &mut VisualTestContext| cx.read(|cx| view.read(cx).palette_scroll.offset());
    let top = palette(cx);
    scroll_down(point(px(512.), px(400.)), cx);
    assert_ne!(palette(cx), top, "palette list did not scroll");
    Overlay::Palette.set(&view, false, cx);

    Overlay::Import.set(&view, true, cx);
    let lines: String = (0..200)
        .map(|n| format!("user{n}@example.com----password{n}\n"))
        .collect();
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.load_import_raw_text(lines, true, 0, window, cx);
        })
    });
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(500));
    cx.run_until_parked();
    let preview = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let list = view.read(cx).import_modal.preview_scroll.0.borrow();
            list.base_handle.offset()
        })
    };
    let top = preview(cx);
    // Somewhere in the lower half is the preview list.
    let scrolled = (450..800).step_by(25).any(|y| {
        scroll_down(point(px(512.), px(y as f32)), cx);
        preview(cx) != top
    });
    assert!(scrolled, "import preview did not scroll");
}

fn set_window_controls(view: &Entity<OutlookAppView>, drawn: bool, cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.draws_window_controls = drawn;
            cx.notify();
        })
    });
    cx.run_until_parked();
}

fn title_bar_reached(position: Point<Pixels>, cx: &mut VisualTestContext) -> bool {
    TITLE_BAR_REACHED.set(false);
    cx.simulate_mouse_move(position, None, Modifiers::default());
    cx.run_until_parked();
    TITLE_BAR_REACHED.get()
}

/// Empty title bar: the part that drags the window, and the right edge, where
/// the close button is drawn.
fn empty_title_bar() -> [Point<Pixels>; 2] {
    [point(px(150.), px(24.)), point(px(WIDTH - 5.), px(24.))]
}

#[gpui_kit::test]
fn overlays_leave_the_window_controls_reachable(cx: &mut TestAppContext) {
    let (view, cx) = open_sized(cx);
    set_window_controls(&view, true, cx);
    for position in empty_title_bar() {
        assert!(title_bar_reached(position, cx), "control: {position:?}");
    }
    for overlay in OVERLAYS {
        overlay.set(&view, true, cx);
        for position in empty_title_bar() {
            assert!(
                title_bar_reached(position, cx),
                "{overlay:?} covers the title bar at {position:?}"
            );
        }
        overlay.set(&view, false, cx);
    }
}

#[gpui_kit::test]
fn overlays_cover_the_whole_window_under_a_system_title_bar(cx: &mut TestAppContext) {
    let (view, cx) = open_sized(cx);
    set_window_controls(&view, false, cx);
    for overlay in OVERLAYS {
        overlay.set(&view, true, cx);
        for position in empty_title_bar() {
            assert!(!title_bar_reached(position, cx), "{overlay:?} {position:?}");
        }
        overlay.set(&view, false, cx);
    }
}

#[gpui_kit::test]
fn overlays_keep_the_title_bar_buttons_blocked(cx: &mut TestAppContext) {
    let (view, cx) = open_sized(cx);
    set_window_controls(&view, true, cx);
    show_tab(&view, NavTab::Mailbox, cx);
    let command_box = cx.debug_bounds("command-box").unwrap().center();
    let check_all = cx.debug_bounds("check-all").unwrap().center();
    let toasts =
        |cx: &mut VisualTestContext| cx.update(|window, cx| window.notifications(cx).len());
    for overlay in OVERLAYS {
        overlay.set(&view, true, cx);
        click(check_all, cx);
        assert_eq!(toasts(cx), 0, "{overlay:?}: Check all ran");
        overlay.set(&view, true, cx);
        click(command_box, cx);
        // The palette closes on this click, as on any other click outside it.
        assert!(
            !Overlay::Palette.is_open(&view, cx),
            "{overlay:?}: the command box took the click"
        );
        overlay.set(&view, false, cx);
    }

    // The real Check all wakes the app from a tokio thread.
    cx.executor().allow_parking();
    // Check all runs for real below: with no stored account it reaches no server.
    cx.read(|cx| {
        let view = view.read(cx);
        let ids: Vec<i64> = view.accounts.iter().map(|a| a.id).collect();
        view.backend.delete_accounts(&ids);
        assert!(view.backend.list_accounts().is_empty());
    });

    click(check_all, cx);
    assert!(toasts(cx) > 0, "control: Check all does not run");
    click(command_box, cx);
    assert!(Overlay::Palette.is_open(&view, cx), "control: command box");
}

/// The title bar is now under the pointer with a dialog open. A press there
/// must not take the keyboard from the dialog.
#[gpui_kit::test]
fn a_title_bar_press_leaves_the_keyboard_in_the_overlay(cx: &mut TestAppContext) {
    let (view, cx) = open_sized(cx);
    set_window_controls(&view, true, cx);
    for overlay in OVERLAYS {
        overlay.set(&view, true, cx);
        let before = cx.update(|window, cx| window.focused(cx));
        assert!(before.is_some(), "{overlay:?}: nothing holds the keyboard");
        for position in empty_title_bar() {
            click(position, cx);
            let after = cx.update(|window, cx| window.focused(cx));
            assert!(after == before, "{overlay:?}: focus moved at {position:?}");
        }
        assert!(overlay.is_open(&view, cx), "{overlay:?} closed");
        overlay.set(&view, false, cx);
    }
}
