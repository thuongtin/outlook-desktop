use std::sync::Mutex;

use wiremock::matchers::{body_string_contains, header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
use crate::reply_mime::tests::request;

#[derive(Default)]
struct Sink(Mutex<Vec<Option<String>>>);

#[async_trait]
impl DraftIdSink for Sink {
    async fn save(&self, remote_draft_id: Option<&str>) -> Result<(), String> {
        self.0
            .lock()
            .unwrap()
            .push(remote_draft_id.map(str::to_owned));
        Ok(())
    }
}

fn draft_json() -> Value {
    json!({
        "id": "draft-1",
        "body": {
            "contentType": "html",
            "content": "<html><body data-x=\"a>b\"><p>quoted</p></body></html>"
        }
    })
}

/// Mounts the three steps. `failing` names the step that answers `status`.
async fn mount(server: &MockServer, failing: &str, status: u16) {
    let answer = |step: &str, ok: ResponseTemplate| {
        if step == failing {
            ResponseTemplate::new(status)
        } else {
            ok
        }
    };
    Mock::given(method("POST"))
        .and(path("/me/messages/remote-1/createReplyAll"))
        .and(header("Prefer", PREFER_IMMUTABLE))
        .respond_with(answer(
            "create",
            ResponseTemplate::new(201).set_body_json(draft_json()),
        ))
        .mount(server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/me/messages/draft-1"))
        .and(body_string_contains("team@example.com"))
        .respond_with(answer("patch", ResponseTemplate::new(200)))
        .mount(server)
        .await;
    Mock::given(method("POST"))
        .and(path("/me/messages/draft-1/send"))
        .and(header("Prefer", PREFER_IMMUTABLE))
        .respond_with(answer("send", ResponseTemplate::new(202)))
        .mount(server)
        .await;
}

async fn send(server: &MockServer, req: &ReplyRequest) -> (SendOutcome, Vec<Option<String>>) {
    let sender = GraphSender::new(server.uri()).unwrap();
    let sink = Sink::default();
    let outcome = sender
        .send_reply(&SecretString::new("token"), req, &sink)
        .await;
    let saved = sink.0.lock().unwrap().clone();
    (outcome, saved)
}

async fn calls(server: &MockServer) -> Vec<String> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| format!("{} {}", r.method, r.url.path()))
        .collect()
}

#[tokio::test]
async fn creates_saves_fills_and_sends() {
    let server = MockServer::start().await;
    mount(&server, "", 0).await;
    let (outcome, saved) = send(&server, &request()).await;
    assert_eq!(outcome, SendOutcome::Accepted);
    assert_eq!(saved, [Some("draft-1".to_owned())]);
    assert_eq!(
        calls(&server).await,
        [
            "POST /me/messages/remote-1/createReplyAll",
            "PATCH /me/messages/draft-1",
            "POST /me/messages/draft-1/send",
        ]
    );
    let patch = &server.received_requests().await.unwrap()[1];
    let body: Value = serde_json::from_slice(&patch.body).unwrap();
    let content = body["body"]["content"].as_str().unwrap();
    assert!(content.starts_with("<html><body data-x=\"a>b\"><div>Cảm ơn bạn<br>"));
    assert!(content.ends_with("</div><p>quoted</p></body></html>"));
}

#[tokio::test]
async fn a_failure_before_send_never_reaches_send() {
    for (step, status, expected) in [
        ("create", 403, SendFailure::MissingPermission),
        (
            "patch",
            503,
            SendFailure::NotSent {
                code: "http_503".into(),
            },
        ),
        (
            "patch",
            400,
            SendFailure::Rejected {
                code: "http_400".into(),
            },
        ),
    ] {
        let server = MockServer::start().await;
        mount(&server, step, status).await;
        let (outcome, saved) = send(&server, &request()).await;
        assert_eq!(outcome, SendOutcome::Failed(expected));
        // An unfilled draft is never recorded as the one to send.
        assert!(saved.is_empty());
        assert!(!calls(&server).await.iter().any(|c| c.ends_with("/send")));
    }
}

#[tokio::test]
async fn send_status_codes_are_classified_without_retrying() {
    let unknown = |code: &str| SendOutcome::Unknown { code: code.into() };
    for (status, expected) in [
        (401, SendOutcome::Failed(SendFailure::Unauthorized)),
        (403, SendOutcome::Failed(SendFailure::MissingPermission)),
        (
            429,
            SendOutcome::Failed(SendFailure::RateLimited {
                retry_after_ms: None,
            }),
        ),
        (500, unknown("http_500")),
        (503, unknown("http_503")),
        (307, unknown("http_307")),
    ] {
        let server = MockServer::start().await;
        mount(&server, "send", status).await;
        let (outcome, _) = send(&server, &request()).await;
        assert_eq!(outcome, expected, "status {status}");
        let sends = calls(&server).await;
        assert_eq!(sends.iter().filter(|c| c.ends_with("/send")).count(), 1);
    }
}

#[tokio::test]
async fn a_send_timeout_is_unknown_and_called_once() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/me/messages/draft-1/send"))
        .respond_with(ResponseTemplate::new(202).set_delay(Duration::from_secs(5)))
        .expect(1)
        .mount(&server)
        .await;
    mount(&server, "", 0).await;
    let sender = GraphSender::with_timeout(server.uri(), Duration::from_millis(500)).unwrap();
    let outcome = sender
        .send_reply(&SecretString::new("token"), &request(), &Sink::default())
        .await;
    assert_eq!(
        outcome,
        SendOutcome::Unknown {
            code: "network".into()
        }
    );
}

#[tokio::test]
async fn refused_connection_is_failed() {
    let sender = GraphSender::new("http://127.0.0.1:1").unwrap();
    let outcome = sender
        .send_reply(&SecretString::new("token"), &request(), &Sink::default())
        .await;
    assert_eq!(
        outcome,
        SendOutcome::Failed(SendFailure::NotSent {
            code: "connect".into()
        })
    );
}

#[tokio::test]
async fn an_unusable_source_id_is_found_by_internet_message_id_once() {
    // 404: the message moved. 400: the stored id is an IMAP UID.
    for status in [404, 400] {
        let server = MockServer::start().await;
        let mut req = request();
        req.source_remote_id = "gone".into();
        // IMAP sync stores Message-ID without angle brackets.
        req.source_message_id = "o'brien@example.com".into();
        Mock::given(method("POST"))
            .and(path("/me/messages/gone/createReplyAll"))
            .respond_with(ResponseTemplate::new(status))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/me/messages"))
            .and(query_param(
                "$filter",
                "internetMessageId eq '<o''brien@example.com>'",
            ))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "value": [{ "id": "remote-1" }] })),
            )
            .expect(1)
            .mount(&server)
            .await;
        mount(&server, "", 0).await;
        let (outcome, _) = send(&server, &req).await;
        assert_eq!(outcome, SendOutcome::Accepted);
    }
}

async fn mount_is_draft(server: &MockServer, is_draft: bool) {
    Mock::given(method("GET"))
        .and(path("/me/messages/old-draft"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "isDraft": is_draft })))
        .mount(server)
        .await;
}

#[tokio::test]
async fn retrying_after_a_failure_replaces_the_old_draft() {
    let server = MockServer::start().await;
    mount_is_draft(&server, true).await;
    Mock::given(method("DELETE"))
        .and(path("/me/messages/old-draft"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    mount(&server, "", 0).await;
    let mut req = request();
    req.remote_draft_id = Some("old-draft".into());
    let (outcome, saved) = send(&server, &req).await;
    assert_eq!(outcome, SendOutcome::Accepted);
    assert_eq!(saved, [None, Some("draft-1".to_owned())]);
}

#[tokio::test]
async fn a_draft_that_already_left_drafts_is_not_sent_again() {
    let server = MockServer::start().await;
    mount_is_draft(&server, false).await;
    let mut req = request();
    req.remote_draft_id = Some("old-draft".into());
    let (outcome, _) = send(&server, &req).await;
    assert_eq!(
        outcome,
        SendOutcome::Unknown {
            code: "previous_draft_sent".into()
        }
    );
    req.resend = true;
    let (outcome, _) = send(&server, &req).await;
    assert_eq!(outcome, SendOutcome::Accepted);
    assert!(calls(&server).await.iter().all(|c| c.starts_with("GET")));
}

#[tokio::test]
async fn send_again_posts_the_same_draft() {
    let server = MockServer::start().await;
    mount_is_draft(&server, true).await;
    Mock::given(method("POST"))
        .and(path("/me/messages/old-draft/send"))
        .respond_with(ResponseTemplate::new(202))
        .expect(1)
        .mount(&server)
        .await;
    let mut req = request();
    req.remote_draft_id = Some("old-draft".into());
    req.resend = true;
    let (outcome, saved) = send(&server, &req).await;
    assert_eq!(outcome, SendOutcome::Accepted);
    assert!(saved.is_empty());
}

#[tokio::test]
async fn send_again_without_a_recorded_draft_builds_and_fills_one() {
    // Interrupted before the draft was filled: nothing was ever posted to send.
    let server = MockServer::start().await;
    mount(&server, "", 0).await;
    let mut req = request();
    req.resend = true;
    let (outcome, saved) = send(&server, &req).await;
    assert_eq!(outcome, SendOutcome::Accepted);
    assert_eq!(saved, [Some("draft-1".to_owned())]);
    assert_eq!(
        calls(&server).await,
        [
            "POST /me/messages/remote-1/createReplyAll",
            "PATCH /me/messages/draft-1",
            "POST /me/messages/draft-1/send",
        ]
    );
}

#[tokio::test]
async fn check_status_only_promotes_a_message_that_left_drafts() {
    for (is_draft, expected) in [(false, OutgoingState::Sent), (true, OutgoingState::Unknown)] {
        let server = MockServer::start().await;
        mount_is_draft(&server, is_draft).await;
        let sender = GraphSender::new(server.uri()).unwrap();
        let mut req = request();
        req.remote_draft_id = Some("old-draft".into());
        let state = sender
            .check_unknown(&SecretString::new("token"), &req)
            .await;
        assert_eq!(state, Some(expected));
    }
}

#[test]
fn reply_text_is_escaped_and_goes_inside_body() {
    assert_eq!(
        insert_reply_text("<p>q</p>", "a <b> & \"c\"\n  indented"),
        "<div>a &lt;b&gt; &amp; &quot;c&quot;<br>&nbsp;&nbsp;indented<br><br></div><p>q</p>"
    );
    assert!(insert_reply_text("<BODY>q</BODY>", "x").starts_with("<BODY><div>x"));
}
