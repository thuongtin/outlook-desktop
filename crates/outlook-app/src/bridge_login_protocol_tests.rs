//! Interactive sign-in must stay on the requested protocol and report failures precisely.

use std::sync::Arc;

use outlook_auth::{TokenBundle, detect_protocol_from_token, scopes_for_protocol};
use outlook_core::{
    Account, AccountStatus, ProtocolKind, SecretString, SendCapability, THUNDERBIRD_CLIENT_ID,
    send_capability,
};
use outlook_scheduler::SyncBackends;
use tokio::sync::mpsc;

use super::tests::{IdentityMockBackend, make_logging_in_store};
use super::{ActiveLoginRegistry, LoginFinalizeCtx, finish_interactive_login};
use crate::bridge::{LoginClient, login_client_id};

const EMAIL: &str = "alice@outlook.com";
const MIXED_SCOPE: &str = "https://graph.microsoft.com/Mail.ReadWrite \
    https://graph.microsoft.com/User.Read \
    https://outlook.office.com/IMAP.AccessAsUser.All";

fn backends(graph_whoami: Result<Vec<String>, String>, imap_ok: bool) -> SyncBackends {
    SyncBackends {
        graph: Arc::new(IdentityMockBackend {
            whoami: graph_whoami,
            imap_folders_ok: false,
            delay_ms: 0,
        }),
        imap: Arc::new(IdentityMockBackend {
            whoami: Ok(vec![]),
            imap_folders_ok: imap_ok,
            delay_ms: 0,
        }),
    }
}

async fn sign_in(
    backends: SyncBackends,
    requested: ProtocolKind,
    scope: &str,
    access_token: &str,
) -> Account {
    let (store, id, logging_in) = make_logging_in_store(EMAIL);
    let registry = ActiveLoginRegistry::default();
    let (generation, _phase_rx, mut cancel_rx) = registry.start(id);
    let (tx, _rx) = mpsc::unbounded_channel();
    let bundle = TokenBundle {
        access_token: SecretString::new(access_token),
        refresh_token: Some(SecretString::new(
            "M.C501_BAY_protocol_test_0123456789abcdefghijklmnop",
        )),
        expires_in_secs: 3600,
        scope: scope.into(),
        detected_protocol: detect_protocol_from_token(scope, access_token),
    };
    finish_interactive_login(
        &mut LoginFinalizeCtx {
            store: &store,
            backends: &backends,
            tx: &tx,
            registry: &registry,
            generation,
            cancel_rx: &mut cancel_rx,
            account_id: id,
            email: EMAIL,
            current_logging_in: &logging_in,
            requested_protocol: requested,
            persist_client_id: None,
        },
        Ok(bundle),
    )
    .await;
    store.get_account(id).unwrap().unwrap()
}

#[tokio::test]
async fn graph_sign_in_with_mixed_scope_and_opaque_token_stays_on_graph() {
    let account = sign_in(
        backends(Ok(vec![EMAIL.into()]), false),
        ProtocolKind::Graph,
        MIXED_SCOPE,
        "opaque_access_token",
    )
    .await;
    assert_eq!(account.status, AccountStatus::Ok);
    assert_eq!(account.protocol, ProtocolKind::Graph);
}

#[tokio::test]
async fn graph_sign_in_never_switches_to_imap_even_with_imap_only_scope() {
    let account = sign_in(
        backends(Ok(vec![EMAIL.into()]), false),
        ProtocolKind::Graph,
        "https://outlook.office.com/IMAP.AccessAsUser.All",
        "opaque_access_token",
    )
    .await;
    assert_eq!(account.status, AccountStatus::Ok);
    assert_eq!(account.protocol, ProtocolKind::Graph);
}

#[tokio::test]
async fn graph_failure_reports_the_graph_error_and_does_not_try_imap() {
    // IMAP would accept the token: saving anything would mean it was consulted.
    let account = sign_in(
        backends(Err("graph says AccessDenied".into()), true),
        ProtocolKind::Graph,
        MIXED_SCOPE,
        "opaque_access_token",
    )
    .await;
    assert!(!account.has_refresh_token);
    assert_eq!(
        account.last_error_code.as_deref(),
        Some("identity_verification_failed")
    );
    let message = account.last_error_message.unwrap();
    assert!(message.contains("graph says AccessDenied"), "{message}");
    assert!(!message.contains("IMAP"), "{message}");
}

#[tokio::test]
async fn graph_failure_is_not_overridden_by_a_matching_jwt_claim() {
    // Payload: {"preferred_username":"alice@outlook.com"}
    let jwt = "e30.eyJwcmVmZXJyZWRfdXNlcm5hbWUiOiJhbGljZUBvdXRsb29rLmNvbSJ9.sig";
    let account = sign_in(
        backends(Err("graph unavailable".into()), true),
        ProtocolKind::Graph,
        MIXED_SCOPE,
        jwt,
    )
    .await;
    assert!(!account.has_refresh_token);
    assert_eq!(
        account.last_error_code.as_deref(),
        Some("identity_verification_failed")
    );
}

#[tokio::test]
async fn graph_mismatch_names_the_actual_primary_address() {
    let account = sign_in(
        backends(Ok(vec!["primary@outlook.com".into()]), true),
        ProtocolKind::Graph,
        MIXED_SCOPE,
        "opaque_access_token",
    )
    .await;
    assert!(!account.has_refresh_token);
    assert_eq!(
        account.last_error_code.as_deref(),
        Some("identity_mismatch")
    );
    assert!(
        account
            .last_error_message
            .unwrap()
            .contains("primary@outlook.com")
    );
}

#[tokio::test]
async fn imap_rejection_is_not_reported_as_wrong_account() {
    let account = sign_in(
        backends(Ok(vec![]), false),
        ProtocolKind::Imap,
        "https://outlook.office.com/IMAP.AccessAsUser.All",
        "opaque_access_token",
    )
    .await;
    assert!(!account.has_refresh_token);
    assert_eq!(
        account.last_error_code.as_deref(),
        Some("imap_access_rejected")
    );
    let message = account.last_error_message.unwrap();
    assert!(message.contains("Forwarding and IMAP"), "{message}");
    assert!(message.contains("NO AUTHENTICATE failed"), "{message}");
}

#[tokio::test]
async fn sign_in_again_for_send_with_mixed_scope_stays_on_graph_and_saves_client() {
    const OLD_CLIENT: &str = "11111111-2222-3333-4444-555555555555";
    let requested_scopes = scopes_for_protocol(ProtocolKind::Graph);
    assert!(
        requested_scopes.contains("/Mail.Send "),
        "{requested_scopes}"
    );
    assert!(
        requested_scopes.contains("/Mail.ReadWrite "),
        "{requested_scopes}"
    );

    let (store, id, logging_in) = make_logging_in_store(EMAIL);
    store
        .save_rotated_tokens(&outlook_store::RotateTokensInput {
            account_id: id,
            email: EMAIL,
            refresh_token: &SecretString::new("old-refresh"),
            access_token: &SecretString::new("old-access"),
            access_expires_at: 2_000,
            scope: "https://graph.microsoft.com/Mail.Read",
            detected_protocol: Some(ProtocolKind::Graph),
            client_id: Some(OLD_CLIENT),
            now_ms: 1_600,
        })
        .unwrap();
    let before = store.get_account(id).unwrap().unwrap();
    assert_eq!(
        send_capability(before.protocol, &before.granted_scope),
        SendCapability::Missing
    );

    // The user picks the app's default client in the confirmation.
    let (_, persist) = login_client_id(&before.client_id, LoginClient::Default);
    let backends = backends(Ok(vec![EMAIL.into()]), true);
    let registry = ActiveLoginRegistry::default();
    let (generation, _phase_rx, mut cancel_rx) = registry.start(id);
    let (tx, _rx) = mpsc::unbounded_channel();
    let scope = format!("{MIXED_SCOPE} https://graph.microsoft.com/Mail.Send");
    finish_interactive_login(
        &mut LoginFinalizeCtx {
            store: &store,
            backends: &backends,
            tx: &tx,
            registry: &registry,
            generation,
            cancel_rx: &mut cancel_rx,
            account_id: id,
            email: EMAIL,
            current_logging_in: &logging_in,
            requested_protocol: before.protocol,
            persist_client_id: persist,
        },
        Ok(TokenBundle {
            access_token: SecretString::new("opaque_access_token"),
            refresh_token: Some(SecretString::new("new-refresh")),
            expires_in_secs: 3600,
            scope: scope.clone(),
            detected_protocol: detect_protocol_from_token(&scope, "opaque_access_token"),
        }),
    )
    .await;

    let account = store.get_account(id).unwrap().unwrap();
    assert_eq!(account.status, AccountStatus::Ok);
    assert_eq!(account.protocol, ProtocolKind::Graph);
    assert_eq!(account.client_id, THUNDERBIRD_CLIENT_ID);
    assert_eq!(
        send_capability(account.protocol, &account.granted_scope),
        SendCapability::Yes
    );
}
