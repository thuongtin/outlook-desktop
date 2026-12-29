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

#[gpui_kit::test]
fn mailbox_pages_past_150_and_resets_when_the_scope_changes(cx: &mut TestAppContext) {
    let (view, cx) = history_fixture(cx, 205);
    cx.simulate_resize(size(px(1024.), px(700.)));
    cx.run_until_parked();
    let click = |button: &'static str, cx: &mut VisualTestContext| {
        let pos = cx.debug_bounds(button).unwrap().center();
        cx.simulate_click(pos, Modifiers::default());
        cx.run_until_parked();
    };
    let ids = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            view.read(cx)
                .messages
                .iter()
                .map(|m| m.id)
                .collect::<Vec<_>>()
        })
    };
    let first = ids(cx);
    assert_eq!(first.len(), 100);
    click("mb-next", cx);
    let second = ids(cx);
    assert_eq!(second.len(), 100);
    assert!(first.iter().all(|id| !second.contains(id)));
    click("mb-next", cx);
    cx.read(|cx| {
        let view = view.read(cx);
        assert!(!view.pages.more);
        assert_eq!(view.messages.last().unwrap().remote_id, "history-0");
    });
    click("mb-prev", cx);
    assert_eq!(ids(cx), second);
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.mailbox_otp_only = true;
            view.refresh_mailbox_data();
            assert!(view.pages.before.is_empty());
            assert!(
                view.messages
                    .iter()
                    .all(|m| m.otp_code.is_some() || m.priority == "high")
            );
            cx.notify();
        })
    });
}

#[gpui_kit::test]
fn load_older_retries_the_failed_page_and_displays_message_26(cx: &mut TestAppContext) {
    use serde_json::json;
    use wiremock::{Mock, MockServer, ResponseTemplate, matchers::path};
    // Wake GPUI on its test thread, including while delivering a Tokio event.
    let rt = std::sync::Arc::new(
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap(),
    );
    let server =
        rt.block_on(async {
            let server = MockServer::start().await;
            Mock::given(path("/token"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "access_token":"mock", "expires_in":3600, "scope":"Mail.ReadWrite"
                })))
                .mount(&server)
                .await;
            let rows: Vec<_> = (1..=25)
                .map(|i| json!({"id":format!("demo-{i}")}))
                .collect();
            Mock::given(path("/me/mailFolders/inbox/messages"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "value":rows,"@odata.nextLink":format!("{}/next",server.uri())
                })))
                .expect(1)
                .mount(&server)
                .await;
            Mock::given(path("/next"))
                .respond_with(ResponseTemplate::new(500))
                .up_to_n_times(1)
                .expect(1)
                .mount(&server)
                .await;
            Mock::given(path("/next"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "value":[{"id":"demo-26","subject":"Message 26"}]
                })))
                .expect(1)
                .mount(&server)
                .await;
            Mock::given(path("/me/messages/demo-26/$value"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                "Subject: Message 26\r\nContent-Type: text/plain\r\n\r\nBody from the second page"
            )).expect(1).mount(&server).await;
            server
        });
    let (view, cx) = super::selection_direction_tests::open_with_store(
        cx,
        |_| {},
        Some((server.uri(), rt.clone())),
    );
    cx.simulate_resize(size(px(1024.), px(700.)));
    cx.run_until_parked();
    let load = |button: Option<&'static str>, cx: &mut VisualTestContext| {
        if let Some(button) = button {
            let pos = cx.debug_bounds(button).unwrap().center();
            cx.simulate_click(pos, Modifiers::default());
        } else {
            scroll_to(&view, cx, 18);
            cx.read(|cx| assert_eq!(view.read(cx).pages.loading.len(), 1));
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            cx.run_until_parked();
            if cx.read(|cx| view.read(cx).pages.loading.is_empty()) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for {button:?}"
            );
            rt.block_on(async { tokio::time::sleep(std::time::Duration::from_millis(5)).await });
        }
    };
    load(Some("load-older"), cx);
    assert_eq!(cx.read(|cx| view.read(cx).messages.len()), 25);
    // A real list prepaint triggers exactly one request near the tail.
    load(None, cx);
    assert_eq!(cx.read(|cx| view.read(cx).messages.len()), 25);
    for _ in 0..3 {
        scroll_to(&view, cx, 18);
    }
    cx.read(|cx| {
        let state = view.read(cx);
        assert!(state.pages.loading.is_empty());
        assert_eq!(state.pages.failed.len(), 1);
    });
    load(Some("retry-older"), cx);
    scroll_to(&view, cx, 0);
    cx.read(|cx| {
        let state = view.read(cx);
        assert_eq!(state.messages.len(), 26);
        assert!(state.messages.iter().any(|m| m.subject == "Message 26"));
        assert!(state.backend.history_complete(
            state.selected_account_id.unwrap(),
            state.selected_folder_id.unwrap()
        ));
    });
    // These fixtures have no Date header. The latest insert wins the
    // timestamp tie, so the second page's new message is the first row.
    let id = cx.read(|cx| {
        let first = &view.read(cx).messages[0];
        assert_eq!(first.remote_id, "demo-26");
        first.id
    });
    let bounds = cx.debug_bounds("message-list").unwrap();
    let position = point(bounds.center().x, bounds.origin.y + px(30.));
    cx.simulate_click(position, Modifiers::default());
    cx.run_until_parked();
    cx.read(|cx| assert_eq!(view.read(cx).selected_message_id, Some(id)));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        cx.run_until_parked();
        if cx.read(|cx| {
            view.read(cx)
                .selected_detail
                .as_ref()
                .is_some_and(|detail| {
                    detail.summary.id == id
                        && detail
                            .body_text
                            .as_deref()
                            .is_some_and(|body| body.contains("Body from the second page"))
                })
        }) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "Message 26 did not open"
        );
        rt.block_on(async { tokio::time::sleep(std::time::Duration::from_millis(5)).await });
    }
}

fn history_fixture(
    cx: &mut TestAppContext,
    count: usize,
) -> (Entity<OutlookAppView>, &mut VisualTestContext) {
    history_fixture_with_server(cx, count, None)
}

fn history_fixture_with_server(
    cx: &mut TestAppContext,
    count: usize,
    mock: Option<(String, std::sync::Arc<tokio::runtime::Runtime>)>,
) -> (Entity<OutlookAppView>, &mut VisualTestContext) {
    super::selection_direction_tests::open_with_store(
        cx,
        |store| {
            let account = store.list_accounts().unwrap()[0].id;
            let folder = store
                .list_folders(account)
                .unwrap()
                .into_iter()
                .find(|f| f.well_known_role.as_deref() == Some("inbox"))
                .unwrap()
                .id;
            let rows = (0..count)
                .map(|i| outlook_store::NewStoredMessage {
                    account_id: account,
                    folder_id: folder,
                    remote_id: format!("history-{i}"),
                    internet_message_id: String::new(),
                    received_at: 2,
                    first_seen_at: 1,
                    subject: format!("Old mail {i}"),
                    sender_name: String::new(),
                    sender_email: String::new(),
                    to_recipients: vec![],
                    cc_recipients: vec![],
                    snippet: String::new(),
                    otp_code: None,
                    priority: "normal".into(),
                    is_read: true,
                    has_attachments: false,
                    size_bytes: 1,
                })
                .collect::<Vec<_>>();
            store.store_history_page(&rows).unwrap();
        },
        mock,
    )
}

#[gpui_kit::test]
fn one_scroll_past_500_cached_messages_reaches_the_next_graph_page(cx: &mut TestAppContext) {
    use serde_json::json;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{path, query_param},
    };
    let rt = std::sync::Arc::new(
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap(),
    );
    let server = rt.block_on(async {
        let server = MockServer::start().await;
        Mock::given(path("/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token":"mock", "expires_in":3600, "scope":"Mail.ReadWrite"
            })))
            .mount(&server)
            .await;
        for n in 0..=20 {
            let route = if n == 0 {
                Mock::given(path("/me/mailFolders/inbox/messages")).and(query_param("$top", "25"))
            } else {
                Mock::given(path(format!("/history/{n}")))
            };
            let rows: Vec<_> = (n * 25..(n + 1) * 25)
                .map(|i| {
                    let id = if i < 3 {
                        format!("demo-{}", i + 1)
                    } else {
                        format!("history-{}", i - 3)
                    };
                    json!({"id":id,"receivedDateTime":"1970-01-01T00:00:00.001Z"})
                })
                .collect();
            let mut body = json!({"value":rows});
            if n < 20 {
                body["@odata.nextLink"] = json!(format!("{}/history/{}", server.uri(), n + 1));
            }
            route
                .respond_with(ResponseTemplate::new(200).set_body_json(body))
                .expect(1)
                .mount(&server)
                .await;
        }
        server
    });
    // The three built-in messages and 497 synthetic rows precede a new session.
    let (view, cx) = history_fixture_with_server(cx, 497, Some((server.uri(), rt.clone())));
    cx.simulate_resize(size(px(1024.), px(700.)));
    cx.run_until_parked();
    for i in [90, 190, 290, 290, 290] {
        scroll_to(&view, cx, i);
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        if cx.read(|cx| view.read(cx).pages.loading.is_empty()) {
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        rt.block_on(async { tokio::time::sleep(std::time::Duration::from_millis(5)).await });
    }
    cx.read(|cx| {
        let state = view.read(cx);
        assert!(state.pages.failed.is_empty());
        let (account, folder) = state.history_key().unwrap();
        assert!(state.backend.history_complete(account, folder));
        assert!(state.messages.iter().any(|m| m.remote_id == "history-521"));
    });
}

// Set OUTLOOK_BENCH=1 and run this test alone with --nocapture for comparable measurements.
#[gpui_kit::test]
fn large_mailbox_profile(cx: &mut TestAppContext) {
    if std::env::var_os("OUTLOOK_BENCH").is_none() {
        return;
    }
    let (view, cx) = history_fixture(cx, 20_000);
    cx.simulate_resize(size(px(1280.), px(800.)));
    cx.run_until_parked();
    let mut measure = |label: &str| {
        let mut us = Vec::new();
        for _ in 0..31 {
            let start = std::time::Instant::now();
            cx.update(|window, cx| {
                view.update(cx, |_, cx| cx.notify());
                let _ = window.draw(cx);
            });
            cx.run_until_parked();
            us.push(start.elapsed().as_micros());
        }
        us.sort_unstable();
        println!("{label} median={}us p95={}us", us[15], us[29]);
        cx.update(|window, cx| {
            view.update(cx, |state, cx| {
                state.active_tab = NavTab::Search;
                state.search_input.update(cx, |input, cx| {
                    input.replace_all("Old".to_string(), window, cx)
                });
            })
        });
        cx.run_until_parked();
    };
    measure("mailbox");
    let start = std::time::Instant::now();
    for _ in 0..10 {
        cx.update(|_, cx| view.update(cx, |state, cx| state.refresh_local_search(cx)));
        cx.run_until_parked();
    }
    println!("search+draw avg={}us", start.elapsed().as_micros() / 10);
    cx.read(|cx| assert_eq!(view.read(cx).search_results.len(), 150));
    #[cfg(windows)]
    {
        let stats = std::process::Command::new("powershell.exe").args(["-NoProfile","-Command",&format!("Get-Process -Id {} | Select-Object WorkingSet64,PeakWorkingSet64,PrivateMemorySize64",std::process::id())]).output().unwrap();
        println!("{}", String::from_utf8_lossy(&stats.stdout));
    }
}

fn scroll_to(view: &Entity<OutlookAppView>, cx: &mut VisualTestContext, i: usize) {
    cx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.pages
                .scroll
                .scroll_to_item_strict(i, gpui_kit::ScrollStrategy::Top);
            cx.notify();
        });
        let _ = window.draw(cx);
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn virtual_mail_preserves_anchor_in_both_directions(cx: &mut TestAppContext) {
    let (view, cx) = history_fixture(cx, 630);
    cx.simulate_resize(size(px(1024.), px(700.)));
    cx.run_until_parked();
    let first = cx.read(|cx| view.read(cx).messages[0].id);
    for (index, len, skipped) in [
        (90, 200, 0),
        (190, 300, 0),
        (290, 300, 1),
        (290, 300, 2),
        (290, 300, 3),
        (3, 300, 2),
        (3, 300, 1),
        (3, 300, 0),
    ] {
        let id = cx.read(|cx| view.read(cx).messages[index].id);
        scroll_to(&view, cx, index);
        cx.read(|cx| {
            let v = view.read(cx);
            assert_eq!(v.messages.len(), len);
            assert_eq!(v.pages.before.len(), skipped);
            let top = (-f32::from(v.pages.scroll.0.borrow().base_handle.offset().y)
                / crate::mailbox_window::ROW)
                .round() as usize;
            assert_eq!(v.messages[top].id, id);
            assert!(
                v.messages
                    .windows(2)
                    .all(|p| (p[0].received_at, p[0].id) > (p[1].received_at, p[1].id))
            );
            assert_eq!(v.selected_message_id, Some(first));
        });
    }
}

#[gpui_kit::test]
fn cached_search_reaches_tail_and_rejects_stale_scopes(cx: &mut TestAppContext) {
    let (view, cx) = history_fixture(cx, 600);
    cx.simulate_resize(size(px(1024.), px(700.)));
    cx.run_until_parked();
    let accounts = ids(&view, cx);
    cx.update(|window, cx| {
        view.update(cx, |v, cx| {
            assert!(v.messages.iter().all(|m| m.subject != "Old mail 0"));
            v.run_mail_search_query("subject:0".into(), false, window, cx);
            v.run_mail_search_query(r#"subject:"Old mail 0""#.into(), false, window, cx);
            v.change_search_account(Some(accounts[0]), cx);
        })
    });
    cx.run_until_parked();
    cx.read(|cx| {
        let v = view.read(cx);
        assert!(!v.search_pending);
        assert_eq!(v.search_results.len(), 1);
        assert_eq!(v.search_results[0].remote_id, "history-0");
    });
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.server_search_hits = v.search_results.clone();
            v.refresh_local_search(cx);
            v.change_search_account(Some(accounts[1]), cx);
            assert!(v.search_results.is_empty());
            assert!(v.server_search_hits.is_empty());
        })
    });
    cx.run_until_parked();
    cx.read(|cx| {
        let v = view.read(cx);
        assert!(!v.search_failed && !v.search_pending);
        assert!(v.search_results.is_empty());
        assert!(v.search_selected_id.is_none());
    });
}

#[gpui_kit::test]
fn compact_reply_shortcut_reveals_and_focuses_new_and_saved_drafts(cx: &mut TestAppContext) {
    let rt = std::sync::Arc::new(
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap(),
    );
    let server = rt.block_on(wiremock::MockServer::start());
    let (view, cx) = super::selection_direction_tests::open_with_store(
        cx,
        |_| {},
        Some((server.uri(), rt.clone())),
    );
    cx.update(|_, cx| crate::keybindings::register_keybindings(cx));
    cx.simulate_resize(size(px(640.), px(700.)));
    cx.run_until_parked();
    for expected in ["", "saved draft"] {
        assert!(cx.debug_bounds("message-list").is_some());
        press("secondary-shift-r", cx);
        rt.block_on(tokio::task::yield_now());
        cx.run_until_parked();
        cx.update(|window, cx| {
            let v = view.read(cx);
            let draft = v.compose.session.as_ref().expect("draft opened");
            assert_eq!(Some(draft.message_id), v.selected_message_id);
            assert_eq!(draft.input.read(cx).value().as_ref(), expected);
            assert!(draft.input.focus_handle(cx).is_focused(window));
        });
        assert!(
            cx.debug_bounds("message-list").is_none(),
            "list still hides the editor"
        );
        let editor = cx
            .debug_bounds("reply-editor")
            .expect("visible reply editor");
        assert!(editor.size.height > px(0.) && editor.bottom() <= px(700.));
        if expected.is_empty() {
            cx.simulate_input("saved draft");
            cx.run_until_parked();
            press("escape escape", cx);
        }
    }
}

#[gpui_kit::test]
fn rule_body_failure_stays_with_the_expanded_mail_and_retry_reruns_the_test(
    cx: &mut TestAppContext,
) {
    use outlook_core::rules::{RULE_VERSION, RuleDefinition, RuleField, RuleNode, RuleOp, Truth};
    use wiremock::{Mock, MockServer, ResponseTemplate, matchers::path};
    let rt = std::sync::Arc::new(
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap(),
    );
    let server = rt.block_on(async {
        let server = MockServer::start().await;
        Mock::given(path("/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token":"mock", "expires_in":3600, "scope":"Mail.ReadWrite"
            })))
            .mount(&server)
            .await;
        let body = "/me/messages/history-0/$value";
        Mock::given(path(body))
            .respond_with(ResponseTemplate::new(404))
            .up_to_n_times(2)
            .expect(2)
            .mount(&server)
            .await;
        Mock::given(path(body))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string("Subject: Test\r\nContent-Type: text/plain\r\n\r\nneedle"),
            )
            .expect(1)
            .mount(&server)
            .await;
        server
    });
    let (view, cx) = history_fixture_with_server(cx, 1, Some((server.uri(), rt.clone())));
    cx.simulate_resize(size(px(1100.), px(1000.)));
    let (mail, other) = cx.update(|window, cx| {
        view.update(cx, |v, cx| {
            let mail = v.selected_message_id.unwrap();
            let other = v
                .messages
                .iter()
                .find(|m| m.remote_id == "history-0")
                .unwrap()
                .id;
            assert_ne!(mail, other);
            let rule = RuleDefinition {
                version: RULE_VERSION,
                root: RuleNode::Condition {
                    field: RuleField::Body,
                    op: RuleOp::Contains,
                    value: "needle".into(),
                },
            };
            let id = v.backend.save_rule(None, "Body", &rule, None).unwrap();
            v.show_tab(NavTab::Rules, cx);
            v.rules_test_saved(id, window, cx);
            v.rules.test.as_mut().unwrap().selected = Some(other);
            (mail, other)
        })
    });
    cx.run_until_parked();
    let click = |cx: &mut VisualTestContext| {
        let pos = cx.debug_bounds("rule-load-body").unwrap().center();
        cx.simulate_click(pos, Modifiers::default());
        cx.run_until_parked();
    };
    let complete = |cx: &mut VisualTestContext| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while cx.read(|cx| {
            matches!(
                view.read(cx).rules.test.as_ref().unwrap().body_load,
                crate::rules_state::BodyLoad::Loading(_)
            )
        }) {
            assert!(std::time::Instant::now() < deadline, "body load timed out");
            rt.block_on(async { tokio::time::sleep(std::time::Duration::from_millis(5)).await });
            cx.run_until_parked();
        }
    };
    click(cx);
    complete(cx);
    assert!(
        cx.debug_bounds("rule-body-error").is_some(),
        "missing inline error"
    );
    cx.read(|cx| {
        let v = view.read(cx);
        assert_eq!(v.selected_message_id, Some(mail));
        assert!(v.body_error.is_none());
    });
    click(cx);
    assert!(cx.debug_bounds("rule-body-error").is_none());
    // Leave before driving the Tokio runtime. The late failure for this same
    // card must not satisfy a new request or affect another mailbox.
    let account = ids(&view, cx)[1];
    cx.update(|_, cx| view.update(cx, |v, cx| v.open_mailbox_for_account(account, cx)));
    cx.run_until_parked();
    cx.update(|_, cx| view.update(cx, |v, cx| v.show_tab(NavTab::Rules, cx)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("rule-body-error").is_none(), "stale retry");
    click(cx);
    complete(cx);
    cx.read(|cx| {
        let v = view.read(cx);
        let test = v.rules.test.as_ref().unwrap();
        let row = test
            .rows
            .iter()
            .find(|row| row.message_id == other)
            .unwrap();
        assert!(row.has_body && row.truth == Truth::True);
        assert_eq!(test.selected, Some(other));
        assert_eq!(v.selected_account_id, Some(account));
        assert!(v.selected_message_id.is_none());
        assert!(v.body_error.is_none());
    });
    let source = cx.read(|cx| view.read(cx).accounts[0].id);
    cx.read(|cx| view.read(cx).backend.delete_accounts(&[source]));
    cx.run_until_parked();
    cx.read(|cx| {
        let test = view.read(cx).rules.test.as_ref().unwrap();
        assert!(test.selected.is_none());
        assert!(test.rows.iter().all(|row| row.account_id != source));
    });
}

#[gpui_kit::test]
fn mail_keys_respect_inputs_and_narrow_reader(cx: &mut TestAppContext) {
    let (view, cx) = open_app(cx);
    cx.update(|_, cx| crate::keybindings::register_keybindings(cx));
    cx.simulate_resize(size(px(640.), px(700.)));
    cx.run_until_parked();
    let accounts = ids(&view, cx);
    press("enter", cx);
    assert!(cx.debug_bounds("message-list").is_none());
    press("escape", cx);
    assert!(cx.debug_bounds("message-list").is_some());
    press("secondary-f", cx);
    cx.simulate_input("alex");
    press("down alt-down secondary-shift-f", cx);
    cx.read(|cx| {
        let v = view.read(cx);
        assert_eq!(v.active_tab, NavTab::Mailbox);
        assert_eq!(v.selected_account_id, Some(accounts[0]));
        assert_eq!(v.selected_message_id, Some(v.messages[0].id));
    });
    press("escape escape escape", cx);
    press("alt-down", cx);
    cx.read(|cx| {
        let v = view.read(cx);
        assert_eq!(v.selected_account_id, Some(accounts[1]));
        assert!(v.messages.is_empty() && v.selected_detail.is_none());
    });
    press("secondary-shift-f", cx);
    cx.read(|cx| {
        let v = view.read(cx);
        assert_eq!(v.active_tab, NavTab::Search);
        assert_eq!(v.search_account_id, Some(accounts[1]));
    });
}

#[gpui_kit::test]
fn keyboard_opens_a_saved_result_from_the_correct_account(cx: &mut TestAppContext) {
    // Keep Tokio notifications on the GPUI test scheduler's thread.
    let runtime = std::sync::Arc::new(
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap(),
    );
    let server = runtime.block_on(wiremock::MockServer::start());
    let (view, cx) = super::selection_direction_tests::open_with_store(
        cx,
        |_| {},
        Some((server.uri(), runtime.clone())),
    );
    cx.update(|_, cx| crate::keybindings::register_keybindings(cx));
    cx.simulate_resize(size(px(1200.), px(800.)));
    cx.run_until_parked();
    press("secondary-shift-f", cx);
    let (aid, id) = cx.read(|cx| {
        let v = view.read(cx);
        let msg = &v.search_results[1];
        (msg.account_id, msg.id)
    });
    press("f6 down", cx);
    cx.read(|cx| assert_eq!(view.read(cx).search_selected_id, Some(id)));
    press("enter", cx);
    runtime.block_on(async {
        tokio::task::yield_now().await;
    });
    cx.run_until_parked();
    cx.read(|cx| {
        let v = view.read(cx);
        let detail = v.selected_detail.as_ref().unwrap();
        assert_eq!(detail.summary.account_id, aid);
        assert_eq!(detail.summary.id, id);
        assert!(detail.body_text.as_deref().unwrap().contains("Hello Alex"));
        assert_eq!(v.active_tab, NavTab::Mailbox);
        assert_eq!(v.selected_message_id, Some(id));
        assert_eq!(v.selected_account_id, Some(aid));
    });
}

#[gpui_kit::test]
fn changing_account_invalidates_queued_page(cx: &mut TestAppContext) {
    let (view, cx) = history_fixture(cx, 350);
    cx.run_until_parked();
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.visible_mail(91..99, cx);
            assert!(v.pages.reading);
            v.select_mailbox_scope(Some(v.accounts[1].id), cx);
        })
    });
    cx.run_until_parked();
    cx.read(|cx| {
        let v = view.read(cx);
        assert!(!v.pages.reading);
        assert!(v.messages.is_empty() && v.selected_detail.is_none());
        assert!(v.pages.before.is_empty() && !v.pages.more);
    });
}
