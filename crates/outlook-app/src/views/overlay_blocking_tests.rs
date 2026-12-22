//! The Import modal and the command palette cover the app, so the mouse must
//! not reach anything behind them. Every check first shows that the same event
//! does reach the app while nothing is open.

use gpui_kit::{
    Entity, Modifiers, Pixels, Point, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext,
    point, px, size,
};

use super::selection_direction_tests::open_app;
use crate::palette::PaletteMode;
use crate::state::{NavTab, OutlookAppView};

const WIDTH: f32 = 1024.;
const HEIGHT: f32 = 500.;

#[derive(Clone, Copy, Debug)]
enum Overlay {
    Import,
    Palette,
}

impl Overlay {
    fn set(self, view: &Entity<OutlookAppView>, open: bool, cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            view.update(cx, |view, cx| match (self, open) {
                (Overlay::Import, true) => view.open_import_modal(window, cx),
                (Overlay::Import, false) => view.close_import_modal(window, cx),
                (Overlay::Palette, true) => view.open_command_palette(PaletteMode::All, window, cx),
                (Overlay::Palette, false) => view.close_command_palette(window, cx),
            });
        });
        cx.run_until_parked();
    }

    fn is_open(self, view: &Entity<OutlookAppView>, cx: &mut VisualTestContext) -> bool {
        cx.read(|cx| match self {
            Overlay::Import => view.read(cx).import_modal.open,
            Overlay::Palette => view.read(cx).palette.open,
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

fn active_tab(view: &Entity<OutlookAppView>, cx: &mut VisualTestContext) -> NavTab {
    cx.read(|cx| view.read(cx).active_tab)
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

/// Points in the sidebar column where a click switches away from Accounts.
fn navigation_points(
    view: &Entity<OutlookAppView>,
    x: f32,
    cx: &mut VisualTestContext,
) -> Vec<Point<Pixels>> {
    let mut points = Vec::new();
    for y in (10..HEIGHT as u32).step_by(12) {
        show_tab(view, NavTab::Accounts, cx);
        let position = point(px(x), px(y as f32));
        click(position, cx);
        if active_tab(view, cx) != NavTab::Accounts {
            points.push(position);
        }
    }
    show_tab(view, NavTab::Accounts, cx);
    points
}

fn clicks_stay_in_the_overlay(overlay: Overlay, cx: &mut TestAppContext) {
    let (view, cx) = open_sized(cx);
    // x = 60 is on the backdrop. x = 190 is inside either dialog's box.
    let backdrop = navigation_points(&view, 60., cx);
    let inside = navigation_points(&view, 190., cx);
    assert!(!backdrop.is_empty() && !inside.is_empty());

    for position in backdrop.into_iter().chain(inside) {
        overlay.set(&view, true, cx);
        click(position, cx);
        assert_eq!(
            active_tab(&view, cx),
            NavTab::Accounts,
            "{overlay:?}: click at {position:?} reached the sidebar"
        );
        overlay.set(&view, false, cx);
    }
}

fn scrolling_stays_in_the_overlay(overlay: Overlay, cx: &mut TestAppContext) {
    let (view, cx) = open_sized(cx);
    show_tab(&view, NavTab::Settings, cx);
    let offset = |cx: &mut VisualTestContext| cx.read(|cx| view.read(cx).settings_scroll.offset());

    // On the backdrop beside the dialog, and on the dialog's top edge.
    for position in [point(px(990.), px(300.)), point(px(512.), px(70.))] {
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
