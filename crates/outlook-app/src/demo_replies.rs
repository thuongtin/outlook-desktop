//! Fake sending for `--demo-seed` and `--test-vault`: nothing here touches the network.
//!
//! A keyword in the reply text picks the outcome: `[fail]`, `[permission]`,
//! `[smtp]` or `[unknown]`. Anything else is accepted.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use outlook_auth::{OAuthEndpoints, TokenManager};
use outlook_core::{
    InstanceLock, OutgoingState, ProtocolKind, ReplyRequest, SecretString, SendFailure, SendOutcome,
};
use outlook_mail::{DraftIdSink, MailSender};
use outlook_scheduler::{MailSenders, SendService};
use outlook_store::{RotateTokensInput, Store};

use crate::bridge_send::{HeaderSource, ReplyController};

/// Long enough for the "Sending" state to be seen.
const DEMO_SEND_DELAY: Duration = Duration::from_millis(900);
/// Nothing listens here, so a token refresh can never reach Microsoft.
const DEAD_ENDPOINT: &str = "http://127.0.0.1:9/";
const TOKEN_LIFETIME_MS: i64 = 10 * 365 * 24 * 60 * 60 * 1000;

struct DemoSender;

#[async_trait]
impl MailSender for DemoSender {
    async fn send_reply(
        &self,
        _token: &SecretString,
        req: &ReplyRequest,
        _sink: &dyn DraftIdSink,
    ) -> SendOutcome {
        tokio::time::sleep(DEMO_SEND_DELAY).await;
        let has = |keyword: &str| req.body_text.contains(keyword);
        if has("[fail]") {
            SendOutcome::Failed(SendFailure::Rejected {
                code: "http_400".into(),
            })
        } else if has("[permission]") {
            SendOutcome::Failed(SendFailure::MissingPermission)
        } else if has("[smtp]") {
            SendOutcome::Failed(SendFailure::SmtpDisabled)
        } else if has("[unknown]") {
            SendOutcome::Unknown {
                code: "timeout".into(),
            }
        } else {
            SendOutcome::Accepted
        }
    }

    async fn check_unknown(
        &self,
        _token: &SecretString,
        _req: &ReplyRequest,
    ) -> Option<OutgoingState> {
        None
    }
}

pub fn controller(
    store: Store,
    lock: Option<Arc<InstanceLock>>,
) -> anyhow::Result<ReplyController> {
    let endpoints = OAuthEndpoints {
        authorize_url: DEAD_ENDPOINT.into(),
        token_url: DEAD_ENDPOINT.into(),
        device_code_url: DEAD_ENDPOINT.into(),
    };
    let tokens = TokenManager::new(store.clone(), endpoints)?;
    let service = lock.map(|lock| {
        let senders = MailSenders {
            graph: Arc::new(DemoSender),
            imap: Arc::new(DemoSender),
        };
        Arc::new(SendService::new(store.clone(), tokens, senders, lock))
    });
    Ok(ReplyController::new(
        store,
        service,
        HeaderSource::CacheOnly,
    ))
}

/// Gives a demo account an access token that never needs refreshing.
pub fn seed_token(store: &Store, email: &str, now_ms: i64) {
    let Ok(Some(account)) = store.get_account_by_email(email) else {
        return;
    };
    let token = SecretString::new("demo-access-token".to_owned());
    let _ = store.save_rotated_tokens(&RotateTokensInput {
        account_id: account.id,
        email: &account.email,
        refresh_token: &token,
        access_token: &token,
        access_expires_at: now_ms + TOKEN_LIFETIME_MS,
        scope: "Mail.Read Mail.ReadWrite Mail.Send",
        detected_protocol: Some(ProtocolKind::Graph),
        client_id: None,
        now_ms,
    });
}
