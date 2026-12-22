use std::sync::Mutex;

use async_trait::async_trait;
use outlook_core::{McpAccessLevel, OutgoingState, ReplyHeaders, ReplyMode};
use outlook_store::{DraftContent, NewOutgoing, Store};
use serde_json::{Value, json};

use super::tests::{SECRETS, call, code, endpoint, fixture, set_level};
use crate::auth::Endpoint;
use crate::replies::ReplyActions;

pub(super) struct FakeReplies {
    store: Store,
    /// State and error code a send ends in. `Sending` leaves it unfinished.
    outcome: Mutex<(OutgoingState, Option<&'static str>)>,
    sends: Mutex<Vec<i64>>,
    notified: Mutex<Vec<OutgoingState>>,
    /// Level to switch to while the reply is being composed.
    lower_on_compose: Mutex<Option<McpAccessLevel>>,
}

impl FakeReplies {
    pub(super) fn new(store: Store) -> Self {
        Self {
            store,
            outcome: Mutex::new((OutgoingState::Sent, None)),
            sends: Mutex::default(),
            notified: Mutex::default(),
            lower_on_compose: Mutex::default(),
        }
    }

    fn sends(&self) -> usize {
        self.sends.lock().unwrap().len()
    }

    fn end_in(&self, state: OutgoingState, code: Option<&'static str>) {
        *self.outcome.lock().unwrap() = (state, code);
    }
}

#[async_trait]
impl ReplyActions for FakeReplies {
    async fn compose(&self, message_id: i64, mode: ReplyMode) -> Result<NewOutgoing, ()> {
        if let Some(level) = *self.lower_on_compose.lock().unwrap() {
            set_level(&self.store, level);
        }
        let detail = self
            .store
            .get_message_detail(message_id)
            .unwrap()
            .ok_or(())?;
        Ok(NewOutgoing {
            account_id: detail.summary.account_id,
            source_message_id: message_id,
            source_remote_id: detail.summary.remote_id,
            source_internet_id: detail.summary.internet_message_id,
            content: DraftContent {
                mode,
                to: vec![outlook_core::EmailAddress {
                    name: detail.summary.sender_name,
                    address: detail.summary.sender_email,
                }],
                cc: vec![],
                subject: "Re: Invoice".into(),
                body_text: String::new(),
            },
            quoted_text: String::new(),
            headers: ReplyHeaders::default(),
        })
    }

    async fn send(&self, draft_id: i64, revision: i64) {
        if !self.store.begin_send(draft_id, revision, 1).unwrap() {
            return;
        }
        self.sends.lock().unwrap().push(draft_id);
        let (state, code) = *self.outcome.lock().unwrap();
        if state != OutgoingState::Sending {
            self.store.finish_send(draft_id, state, code, 2).unwrap();
        }
    }

    fn sent_via_mcp(&self, state: OutgoingState) {
        self.notified.lock().unwrap().push(state);
    }
}

fn draft_params(request_id: &str, body: &str) -> Value {
    json!({"message_id": 1, "mode": "reply", "body": body, "request_id": request_id})
}

async fn create(endpoint: &Endpoint, request_id: &str) -> (Value, String) {
    call(
        endpoint,
        "create_reply_draft",
        draft_params(request_id, "Thanks."),
    )
    .await
}

async fn send(endpoint: &Endpoint, draft: &Value) -> (Value, String) {
    let params = json!({
        "draft_id": draft["result"]["draft_id"],
        "revision": draft["result"]["revision"],
    });
    call(endpoint, "send_reply", params).await
}

#[tokio::test]
async fn each_method_needs_its_own_level() {
    let fx = fixture();
    let endpoint = endpoint(&fx);
    set_level(&fx.store, McpAccessLevel::Off);
    let (refused, _) = create(&endpoint, "a").await;
    assert_eq!(code(&refused), "MCP_DISABLED");
    set_level(&fx.store, McpAccessLevel::Read);
    let (refused, _) = create(&endpoint, "a").await;
    assert_eq!(code(&refused), "PERMISSION_DENIED");
    set_level(&fx.store, McpAccessLevel::ReadAndDraft);
    let (draft, _) = create(&endpoint, "a").await;
    assert_eq!(draft["result"]["revision"], 1, "{draft}");
    let (refused, _) = send(&endpoint, &draft).await;
    assert_eq!(code(&refused), "PERMISSION_DENIED");
    assert_eq!(fx.replies.sends(), 0);
    set_level(&fx.store, McpAccessLevel::ReadDraftAndSend);
    let (sent, _) = send(&endpoint, &draft).await;
    assert_eq!(sent["result"]["result"], "accepted");
    // Asking again reports the same outcome without sending again.
    let (again, _) = send(&endpoint, &draft).await;
    assert_eq!(again["result"]["result"], "accepted");
    assert_eq!(fx.replies.sends(), 1);
    assert_eq!(*fx.replies.notified.lock().unwrap(), [OutgoingState::Sent]);
}

#[tokio::test]
async fn lowering_the_level_while_composing_creates_nothing() {
    let fx = fixture();
    let endpoint = endpoint(&fx);
    set_level(&fx.store, McpAccessLevel::ReadDraftAndSend);
    *fx.replies.lower_on_compose.lock().unwrap() = Some(McpAccessLevel::Read);
    let (response, _) = create(&endpoint, "a").await;
    assert_eq!(code(&response), "PERMISSION_DENIED");
    assert!(fx.store.latest_outgoing_for_message(1).unwrap().is_none());
}

#[tokio::test]
async fn request_ids_repeat_safely_and_recipients_cannot_be_chosen() {
    let fx = fixture();
    let endpoint = endpoint(&fx);
    set_level(&fx.store, McpAccessLevel::ReadAndDraft);
    let (first, raw) = create(&endpoint, "a").await;
    let (again, _) = create(&endpoint, "a").await;
    assert_eq!(first["result"]["draft_id"], again["result"]["draft_id"]);
    let marker = first["result"]["marker"].as_str().unwrap();
    assert_eq!(
        first["result"]["to"][0],
        format!("<{marker}>Shop <shop@example.com></{marker}>")
    );
    for secret in SECRETS {
        assert!(!raw.contains(secret), "{raw}");
    }
    let (other_text, _) = call(&endpoint, "create_reply_draft", draft_params("a", "No.")).await;
    assert_eq!(code(&other_text), "REQUEST_ID_REUSED");
    let (second, _) = create(&endpoint, "b").await;
    assert_eq!(code(&second), "DRAFT_EXISTS");
    let mut with_to = draft_params("c", "x");
    with_to["to"] = json!(["other@example.com"]);
    for params in [
        with_to,
        draft_params("", "x"),
        draft_params("d", "   "),
        draft_params("e", &"x".repeat(20_001)),
    ] {
        let (response, _) = call(&endpoint, "create_reply_draft", params).await;
        assert_eq!(code(&response), "INVALID_PARAMS");
    }
}

#[tokio::test]
async fn only_untouched_mcp_drafts_can_be_sent() {
    let fx = fixture();
    let endpoint = endpoint(&fx);
    set_level(&fx.store, McpAccessLevel::ReadDraftAndSend);
    let own = fx.replies.compose(1, ReplyMode::Reply).await.unwrap();
    let own = fx.store.open_outgoing_draft(&own, 1).unwrap();
    let params = json!({"draft_id": own.id, "revision": own.revision});
    let (response, _) = call(&endpoint, "send_reply", params).await;
    assert_eq!(code(&response), "NOT_MCP_DRAFT");
    let (response, _) = create(&endpoint, "a").await;
    assert_eq!(code(&response), "DRAFT_EXISTS");
    fx.store.discard_outgoing(own.id).unwrap();

    let (draft, _) = create(&endpoint, "a").await;
    let id = draft["result"]["draft_id"].as_i64().unwrap();
    let row = fx.store.get_outgoing(id).unwrap().unwrap();
    let mut edited = row.content.clone();
    edited.body_text = "Rewritten by the user.".into();
    fx.store.save_outgoing_draft(id, 1, &edited, 2).unwrap();
    for revision in [1, 2] {
        let params = json!({"draft_id": id, "revision": revision});
        let (response, _) = call(&endpoint, "send_reply", params).await;
        assert_eq!(code(&response), "DRAFT_CHANGED");
    }
    assert_eq!(fx.replies.sends(), 0);
}

#[tokio::test]
async fn failed_and_unknown_are_never_reported_as_sent() {
    let fx = fixture();
    let endpoint = endpoint(&fx);
    set_level(&fx.store, McpAccessLevel::ReadDraftAndSend);
    let (draft, _) = create(&endpoint, "a").await;
    fx.replies
        .end_in(OutgoingState::Failed, Some("server said: secret-ish text"));
    let (failed, raw) = send(&endpoint, &draft).await;
    assert_eq!(failed["result"]["result"], "failed");
    assert_eq!(failed["result"]["reason"], "send_failed");
    assert!(!raw.contains("secret-ish"), "{raw}");
    assert!(fx.replies.notified.lock().unwrap().is_empty());

    // Left in `sending`: the answer is unknown and asking again sends nothing.
    fx.replies.end_in(OutgoingState::Sending, None);
    let (unknown, _) = send(&endpoint, &draft).await;
    assert_eq!(unknown["result"]["result"], "unknown");
    let (unknown, _) = send(&endpoint, &draft).await;
    assert_eq!(unknown["result"]["result"], "unknown");
    assert_eq!(fx.replies.sends(), 2);
}

#[tokio::test]
async fn the_eleventh_send_in_an_hour_is_refused() {
    let fx = fixture();
    let endpoint = endpoint(&fx);
    set_level(&fx.store, McpAccessLevel::ReadDraftAndSend);
    let (draft, _) = create(&endpoint, "a").await;
    fx.replies
        .end_in(OutgoingState::Failed, Some("unauthorized"));
    for _ in 0..10 {
        let (response, _) = send(&endpoint, &draft).await;
        assert_eq!(response["result"]["reason"], "unauthorized");
    }
    let (response, _) = send(&endpoint, &draft).await;
    assert_eq!(code(&response), "RATE_LIMITED");
    assert_eq!(fx.replies.sends(), 10);
}
