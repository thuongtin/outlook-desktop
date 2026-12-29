//! Dragging a selection in the reader must copy the same text in both
//! directions. These tests drive the real reader with mouse events and compare
//! the clipboard after copying.

use std::sync::Arc;

use gpui_kit::component::Root;
use gpui_kit::{
    AppContext, ClipboardItem, Entity, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent,
    Pixels, Point, TestAppContext, VisualTestContext, point, px, size,
};
use outlook_auth::{OAuthEndpoints, TokenManager};
use outlook_scheduler::{AccountSyncEngine, MailScheduler, SyncBackends};
use outlook_store::Store;
use outlook_store::crypto::{InMemoryKeyProvider, VaultCrypto};

use crate::bridge::BackendHandle;
use crate::state::{LaunchOptions, NavTab, OutlookAppView};
use crate::views::account_column::COLUMN_W;
use crate::views::mailbox::{LIST_W, NARROW_LIST_W};

/// What sits left of the reader on top of a 1024px window without the account
/// column: the column itself and the wider message list.
const SHIFT: f32 = COLUMN_W + LIST_W - NARROW_LIST_W;

enum Body<'a> {
    Html(&'a str),
    Plain(&'a str),
}

/// Opens the app on the demo data, with the mailbox showing.
pub(super) fn open_app(
    cx: &mut TestAppContext,
) -> (Entity<OutlookAppView>, &mut VisualTestContext) {
    open_with_store(cx, |_| {}, None)
}

pub(super) fn open_with_store(
    cx: &mut TestAppContext,
    seed: impl FnOnce(&Store),
    mock: Option<(String, Arc<tokio::runtime::Runtime>)>,
) -> (Entity<OutlookAppView>, &mut VisualTestContext) {
    let crypto = VaultCrypto::from_provider(&InMemoryKeyProvider::from_bytes([0x5A; 32])).unwrap();
    let store = Store::open_in_memory(crypto).unwrap();
    crate::seed_demo_data(&store);
    seed(&store);
    let mut endpoints = OAuthEndpoints::default();
    let (rt, backends) = if let Some((url, rt)) = mock {
        endpoints.token_url = format!("{url}/token");
        let graph = Arc::new(outlook_mail::GraphBackend::new(url).unwrap());
        (
            rt,
            SyncBackends {
                graph: graph.clone(),
                imap: graph,
            },
        )
    } else {
        (
            Arc::new(tokio::runtime::Runtime::new().unwrap()),
            SyncBackends::production().unwrap(),
        )
    };
    let tokens = TokenManager::new(store.clone(), endpoints).unwrap();
    let engine = Arc::new(AccountSyncEngine::new(
        store.clone(),
        tokens.clone(),
        backends,
    ));
    let scheduler = MailScheduler::new(store.clone(), engine, 1);
    let replies = crate::demo_replies::controller(store.clone(), None).unwrap();
    let notifications = crate::notifications::NativeNotifications::new(true, false);
    let backend = BackendHandle::new(rt, store, tokens, scheduler, notifications, replies);
    let opts = LaunchOptions {
        use_test_vault: true,
        demo_seed: true,
        initial_tab: NavTab::Mailbox,
        ..LaunchOptions::default()
    };
    cx.update(gpui_kit::init);
    let mut view = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| OutlookAppView::new(backend, opts, window, cx));
        view = Some(app.clone());
        Root::new(app, window, cx)
    });
    let view = view.unwrap();
    (view, cx)
}

/// Opens the mailbox on a demo message whose body is replaced by `body`. The
/// window is tall enough that nothing scrolls, so both directions see the same
/// layout.
fn open_reader<'a>(cx: &'a mut TestAppContext, body: Body<'_>) -> &'a mut VisualTestContext {
    let (view, cx) = open_app(cx);
    // Every x below is measured in a 1024px window and moved right by `SHIFT`,
    // so the reader keeps the same width.
    cx.simulate_resize(size(px(1024. + SHIFT), px(1200.)));
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            let id = view.messages.first().unwrap().id;
            view.selected_message_id = Some(id);
            view.selected_detail = view.backend.get_message_detail(id);
            let detail = view.selected_detail.as_mut().unwrap();
            // The one-time code banner has a button, and a drag that starts
            // on a button is a press, not a selection.
            detail.summary.otp_code = None;
            match body {
                Body::Html(html) => detail.body_html_sanitized = Some(html.to_owned()),
                Body::Plain(text) => {
                    detail.body_html_sanitized = None;
                    detail.body_text = Some(text.to_owned());
                }
            }
            cx.notify();
        });
    });
    cx.run_until_parked();
    draw(cx);
    cx
}

fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.run_until_parked();
}

/// Presses at `from` as the `clicks`-th click, drags to `to`, then copies.
fn drag_copy(
    cx: &mut VisualTestContext,
    from: Point<Pixels>,
    to: Point<Pixels>,
    clicks: usize,
) -> String {
    // A plain click elsewhere drops the previous selection.
    cx.simulate_click(point(px(1000. + SHIFT), px(1190.)), Modifiers::default());
    cx.write_to_clipboard(ClipboardItem::new_string(String::new()));
    draw(cx);
    for click_count in 1..=clicks {
        cx.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position: from,
            modifiers: Modifiers::default(),
            click_count,
            first_mouse: false,
        });
        draw(cx);
        if click_count < clicks {
            cx.simulate_mouse_up(from, MouseButton::Left, Modifiers::default());
            draw(cx);
        }
    }
    for step in 1..=4 {
        let t = step as f32 / 4.;
        let at = from + point((to.x - from.x) * t, (to.y - from.y) * t);
        cx.simulate_mouse_move(at, Some(MouseButton::Left), Modifiers::default());
        draw(cx);
    }
    cx.simulate_event(MouseUpEvent {
        button: MouseButton::Left,
        position: to,
        modifiers: Modifiers::default(),
        click_count: clicks,
    });
    draw(cx);
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-c"
    } else {
        "ctrl-c"
    });
    cx.read_from_clipboard()
        .and_then(|item| item.text())
        .unwrap_or_default()
}

/// Drags between every pair of grid points both ways and returns the text of
/// the downward drags.
fn assert_symmetric(
    cx: &mut VisualTestContext,
    clicks: usize,
    columns: &[f32],
    rows: &[f32],
) -> Vec<String> {
    let mut points: Vec<Point<Pixels>> = columns
        .iter()
        .flat_map(|&x| rows.iter().map(move |&y| point(px(x + SHIFT), px(y))))
        .collect();
    if clicks > 1 {
        // Keep the points that are inside a word. Between two words a double
        // click and a drag may round to different neighbours, and so may the
        // blank space past the end of a line, where a point far to the right
        // still copies the same single word.
        points.retain(|&at| {
            let mut word = |dx: f32| drag_copy(cx, at + point(px(dx), px(0.)), at, 2);
            let here = word(0.);
            !here.trim().is_empty() && word(-6.) == here && word(6.) == here && word(120.) != here
        });
        assert!(points.len() >= 6, "{clicks} clicks: {points:?}");
    }
    let mut copied = Vec::new();
    for (i, &a) in points.iter().enumerate() {
        for &b in &points[i + 1..] {
            let (top, bottom) = if (a.y, a.x) <= (b.y, b.x) {
                (a, b)
            } else {
                (b, a)
            };
            if top.y == bottom.y {
                continue;
            }
            let down = drag_copy(cx, top, bottom, clicks);
            let up = drag_copy(cx, bottom, top, clicks);
            assert_eq!(
                down, up,
                "drag between {top:?} and {bottom:?} with {clicks} click(s)"
            );
            copied.push(down);
        }
    }
    copied
}

fn some_selection_spans(copied: &[String], first: &str, last: &str) -> bool {
    copied
        .iter()
        .any(|text| text.contains(first) && text.contains(last))
}

const LAYOUT_TABLE: &str = "<p>Intro line</p>\
<table><tr><td><p>One in cell</p><p>Two in cell</p></td></tr>\
<tr><td><p>Three in cell</p></td></tr></table>\
<p>Outro line</p>";

const MIXED: &str = "<table><tr><td><table><tr><td><p>Xin chào, đây là thư thử nghiệm 🎉</p></td>\
</tr></table></td></tr><tr><td>\
<p>Đoạn này đủ dài để tự xuống dòng trong khung đọc thư, có dấu tiếng Việt và emoji 👩‍💻 ở giữa câu văn.</p>\
<p><br></p><ul><li>Mục thứ nhất</li><li>Mục thứ hai</li></ul>\
<blockquote><p>Dòng trích dẫn</p></blockquote>\
<p>Xem <a href=\"https://example.com/docs\">tài liệu mẫu</a> nhé.</p></td></tr></table>\
<p>Kết thư</p>";

const PLAIN: &str = "Xin chào, đây là thư thử nghiệm 🎉\n\n\
Đoạn này đủ dài để tự xuống dòng trong khung đọc thư, có dấu tiếng Việt và emoji 👩‍💻 ở giữa câu văn.\n\
- Mục thứ nhất\n- Mục thứ hai\n> Dòng trích dẫn\n\
Xem https://example.com/docs nhé.\n\nKết thư";

/// Left margin, mid line and past the end of a line.
const HTML_COLUMNS: [f32; 3] = [388., 450., 900.];
/// A textarea only selects when the drag starts inside it, so no margin here.
const PLAIN_COLUMNS: [f32; 3] = [400., 450., 900.];
/// Rows from the message header down to the blank space below a short body.
const HTML_ROWS: [f32; 7] = [230., 285., 320., 340., 395., 460., 540.];
/// Rows inside the plain text view.
const PLAIN_ROWS: [f32; 7] = [245., 285., 320., 340., 395., 460., 540.];

/// A double or triple click needs a word under it, so these points all sit
/// inside a block of long lines that wrap. The words are ASCII because the test
/// text system counts glyph positions in characters, not bytes.
const WORD_COLUMNS: [f32; 3] = [465., 545., 625.];
const WORD_ROWS: [f32; 4] = [275., 315., 355., 395.];
const SENTENCE: &str = "alpha bravo charlie delta echo foxtrot golf hotel india juliett \
kilo lima mike november oscar papa quebec romeo sierra tango uniform victor whiskey";

#[gpui_kit::test]
fn layout_table_drag_copies_the_same_text_both_ways(cx: &mut TestAppContext) {
    let cx = open_reader(cx, Body::Html(LAYOUT_TABLE));
    let copied = assert_symmetric(cx, 1, &HTML_COLUMNS, &HTML_ROWS);
    assert!(some_selection_spans(&copied, "in cell", "Outro"));
}

#[gpui_kit::test]
fn html_drag_copies_the_same_text_both_ways(cx: &mut TestAppContext) {
    let cx = open_reader(cx, Body::Html(MIXED));
    let copied = assert_symmetric(cx, 1, &HTML_COLUMNS, &HTML_ROWS);
    assert!(some_selection_spans(&copied, "chào", "Mục thứ hai"));
}

#[gpui_kit::test]
fn html_word_and_line_drag_copies_the_same_text_both_ways(cx: &mut TestAppContext) {
    let html = format!(
        "<table><tr><td><p>{}</p></td></tr></table>",
        [SENTENCE; 6].join("<br>")
    );
    let cx = open_reader(cx, Body::Html(&html));
    for clicks in 2..=3 {
        let copied = assert_symmetric(cx, clicks, &WORD_COLUMNS, &WORD_ROWS);
        assert!(
            copied.iter().all(|text| !text.is_empty()),
            "{clicks} clicks"
        );
    }
}

/// A body long enough to fill the reader, so every grid row is inside the view.
fn long_plain(body: &str) -> String {
    format!("{body}{}", "\nfiller line".repeat(20))
}

#[gpui_kit::test]
fn plain_text_drag_copies_the_same_text_both_ways(cx: &mut TestAppContext) {
    let text = long_plain(PLAIN);
    let cx = open_reader(cx, Body::Plain(&text));
    let copied = assert_symmetric(cx, 1, &PLAIN_COLUMNS, &PLAIN_ROWS);
    assert!(some_selection_spans(&copied, "chào", "Mục thứ hai"));
}

#[gpui_kit::test]
fn plain_text_word_and_line_drag_copies_the_same_text_both_ways(cx: &mut TestAppContext) {
    // One long line, so no row near the grid is shorter than the columns.
    let text = [SENTENCE; 8].join(" ");
    let cx = open_reader(cx, Body::Plain(&text));
    for clicks in 2..=3 {
        let copied = assert_symmetric(cx, clicks, &WORD_COLUMNS, &WORD_ROWS);
        assert!(
            copied.iter().all(|text| !text.is_empty()),
            "{clicks} clicks"
        );
    }
}
