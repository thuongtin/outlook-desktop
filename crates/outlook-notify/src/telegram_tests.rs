use std::time::Duration;

use outlook_core::SecretString;
use serde_json::json;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;

const TOKEN: &str = "123456789:AAsampleTOKENvalue_for_tests-only";

async fn outcome_for(response: ResponseTemplate) -> TelegramOutcome {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(format!("/bot{TOKEN}/sendMessage")))
        .respond_with(response)
        .mount(&server)
        .await;
    TelegramClient::for_test(server.uri(), Duration::from_millis(500))
        .send_message(&SecretString::new(TOKEN), "42", "hello")
        .await
}

fn api_error(status: u16, body: serde_json::Value) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_json(body)
}

#[tokio::test]
async fn success_sends_plain_text_without_link_preview() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(body_partial_json(json!({
            "chat_id": "42",
            "text": "hello",
            "link_preview_options": { "is_disabled": true },
        })))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"ok": true, "result": {"message_id": 7}})),
        )
        .mount(&server)
        .await;
    let outcome = TelegramClient::for_test(server.uri(), Duration::from_secs(5))
        .send_message(&SecretString::new(TOKEN), "42", "hello")
        .await;
    assert_eq!(outcome, TelegramOutcome::Sent { message_id: 7 });
    let sent = &server.received_requests().await.unwrap()[0];
    assert!(!String::from_utf8_lossy(&sent.body).contains("parse_mode"));
}

#[tokio::test]
async fn each_error_reply_maps_to_its_outcome() {
    assert_eq!(
        outcome_for(api_error(
            429,
            json!({"ok": false, "error_code": 429, "parameters": {"retry_after": 9}})
        ))
        .await,
        TelegramOutcome::RateLimited { retry_after_s: 9 }
    );
    assert_eq!(
        outcome_for(api_error(
            400,
            json!({"ok": false, "error_code": 400,
                   "parameters": {"migrate_to_chat_id": -1005}})
        ))
        .await,
        TelegramOutcome::Migrated { chat_id: -1005 }
    );
    assert_eq!(
        outcome_for(api_error(502, json!({"ok": false, "error_code": 502}))).await,
        TelegramOutcome::RetryLater {
            code: "http_502".into()
        }
    );
    assert_eq!(
        outcome_for(ResponseTemplate::new(502).set_body_string("<html>bad gateway</html>")).await,
        TelegramOutcome::Unknown {
            code: "http_502".into()
        }
    );
    assert_eq!(
        outcome_for(api_error(401, json!({"ok": false, "error_code": 401}))).await,
        TelegramOutcome::InvalidToken
    );
    for status in [400u16, 403] {
        let outcome = outcome_for(api_error(
            status,
            json!({"ok": false, "error_code": status,
                   "description": format!("chat not found {TOKEN}")}),
        ))
        .await;
        let TelegramOutcome::Rejected { code } = outcome else {
            panic!("expected rejected, got {outcome:?}");
        };
        assert!(code.contains("chat not found") && !code.contains("sample"));
    }
}

#[tokio::test]
async fn timeout_is_unknown_and_refused_connection_is_retried() {
    let slow = ResponseTemplate::new(200).set_delay(Duration::from_secs(3));
    assert_eq!(
        outcome_for(slow).await,
        TelegramOutcome::Unknown {
            code: "timeout".into()
        }
    );
    // A port that was just released refuses connections.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let outcome =
        TelegramClient::for_test(format!("http://127.0.0.1:{port}"), Duration::from_secs(5))
            .send_message(&SecretString::new(TOKEN), "42", "hello")
            .await;
    assert_eq!(
        outcome,
        TelegramOutcome::RetryLater {
            code: "connect".into()
        }
    );
    assert!(!format!("{outcome:?}").contains("sample"));
}

#[tokio::test]
async fn malformed_token_never_reaches_the_network() {
    for bad in ["", "abc", "12:ab/../x", "12:ab?x=1", ":abc"] {
        assert!(!is_bot_token(bad), "{bad}");
        let outcome = TelegramClient::for_test("http://127.0.0.1:9".into(), Duration::from_secs(1))
            .send_message(&SecretString::new(bad), "42", "hello")
            .await;
        assert_eq!(outcome, TelegramOutcome::InvalidToken);
    }
    assert!(is_bot_token(TOKEN));
}
