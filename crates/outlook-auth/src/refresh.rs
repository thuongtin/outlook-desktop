use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use outlook_core::{
    AccountEvent, AccountStateSnapshot, AccountStatus, ProtocolKind, SecretString, apply_transition,
};
use outlook_store::Store;
use serde::Deserialize;
use tokio::sync::Mutex as AsyncMutex;

use crate::config::{OAuthEndpoints, OUTLOOK_USER_AGENT};
use crate::error::{
    AuthError, classify_oauth_error, clean_oauth_description, detect_protocol_from_token,
};

pub const ACCESS_TOKEN_REFRESH_MARGIN_MS: i64 = 5 * 60 * 1000;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone)]
pub struct TokenBundle {
    pub access_token: SecretString,
    pub refresh_token: Option<SecretString>,
    pub expires_in_secs: i64,
    pub scope: String,
    pub detected_protocol: Option<ProtocolKind>,
}

#[derive(Debug, Clone)]
pub struct ValidAccessToken {
    pub access_token: SecretString,
    pub protocol: ProtocolKind,
    pub scope: String,
    pub refreshed: bool,
}

#[derive(Deserialize)]
struct OAuthTokenResponse {
    access_token: Option<String>,
    refresh_token: Option<String>,
    expires_in: Option<i64>,
    scope: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
    #[serde(default)]
    error_codes: Vec<i64>,
}

#[derive(Clone)]
pub struct TokenManager {
    client: reqwest::Client,
    endpoints: OAuthEndpoints,
    store: Store,
    locks: Arc<Mutex<HashMap<i64, Arc<AsyncMutex<()>>>>>,
}

impl TokenManager {
    pub fn new(store: Store, endpoints: OAuthEndpoints) -> Result<Self, AuthError> {
        let client = reqwest::Client::builder()
            .user_agent(OUTLOOK_USER_AGENT)
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|e| AuthError::Network(e.to_string()))?;
        Ok(Self {
            client,
            endpoints,
            store,
            locks: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    pub fn http_client(&self) -> &reqwest::Client {
        &self.client
    }

    pub fn endpoints(&self) -> &OAuthEndpoints {
        &self.endpoints
    }

    fn account_lock(&self, account_id: i64) -> Arc<AsyncMutex<()>> {
        let mut map = self.locks.lock().expect("token lock map poisoned");
        map.entry(account_id)
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }

    /// Returns a valid access token for `account_id`, refreshing under a per-account async lock
    /// when expired or `force_refresh` is true. Concurrent callers coalesce onto a single refresh.
    pub async fn get_valid_access_token(
        &self,
        account_id: i64,
        now_ms: i64,
        force_refresh: bool,
    ) -> Result<ValidAccessToken, AuthError> {
        let account = self
            .store
            .get_account(account_id)?
            .ok_or(AuthError::AccountNotFound(account_id))?;

        if !force_refresh
            && let Some((access_token, scope)) = self.store.get_cached_access_token(
                account_id,
                now_ms,
                ACCESS_TOKEN_REFRESH_MARGIN_MS,
            )?
        {
            let proto = resolve_protocol(account.protocol, &scope, access_token.expose());
            return Ok(ValidAccessToken {
                access_token,
                protocol: proto,
                scope,
                refreshed: false,
            });
        }

        let initial_refresh_at = account.last_refresh_at;
        let lock = self.account_lock(account_id);
        let _guard = lock.lock().await;

        // Re-read after acquiring lock: another task may have rotated the token while we waited.
        let latest = self
            .store
            .get_account(account_id)?
            .ok_or(AuthError::AccountNotFound(account_id))?;
        let rotated_while_waiting = latest.last_refresh_at != initial_refresh_at;
        if (!force_refresh || rotated_while_waiting)
            && let Some((access_token, scope)) = self.store.get_cached_access_token(
                account_id,
                now_ms,
                ACCESS_TOKEN_REFRESH_MARGIN_MS,
            )?
        {
            let proto = resolve_protocol(latest.protocol, &scope, access_token.expose());
            return Ok(ValidAccessToken {
                access_token,
                protocol: proto,
                scope,
                refreshed: false,
            });
        }

        let (refresh_token, initial_refresh_enc) = self
            .store
            .get_refresh_token_with_ciphertext(account_id)?
            .ok_or(AuthError::NoRefreshToken(account_id))?;

        match exchange_refresh_token(
            &self.client,
            &self.endpoints.token_url,
            &latest.client_id,
            &refresh_token,
        )
        .await
        {
            Ok(bundle) => {
                let next_refresh = bundle.refresh_token.unwrap_or(refresh_token);
                let expires_at = now_ms + bundle.expires_in_secs.max(60) * 1000;
                let proto =
                    resolve_protocol(latest.protocol, &bundle.scope, bundle.access_token.expose());
                let persist_proto = if latest.protocol == ProtocolKind::Auto {
                    bundle.detected_protocol.or(Some(proto))
                } else {
                    None
                };
                self.store.save_rotated_tokens_if_unchanged(
                    &outlook_store::RotateTokensInput {
                        account_id,
                        email: &latest.email,
                        refresh_token: &next_refresh,
                        access_token: &bundle.access_token,
                        access_expires_at: expires_at,
                        scope: &bundle.scope,
                        detected_protocol: persist_proto,
                        client_id: None,
                        now_ms,
                    },
                    &initial_refresh_enc,
                )?;
                Ok(ValidAccessToken {
                    access_token: bundle.access_token,
                    protocol: proto,
                    scope: bundle.scope,
                    refreshed: true,
                })
            }
            Err(err) => {
                if self
                    .store
                    .get_refresh_token_with_ciphertext(account_id)
                    .ok()
                    .flatten()
                    .is_some_and(|(_, enc)| enc == initial_refresh_enc)
                {
                    self.record_auth_failure(&latest, &err, now_ms);
                }
                Err(err)
            }
        }
    }

    fn record_auth_failure(&self, account: &outlook_core::Account, err: &AuthError, now_ms: i64) {
        let current = AccountStateSnapshot {
            status: account.status,
            previous_status: account.status,
            has_refresh_token: account.has_refresh_token,
            consecutive_errors: account.consecutive_errors,
            next_retry_at: account.next_retry_at,
            last_error_code: account.last_error_code.clone(),
            last_error_message: account.last_error_message.clone(),
        };
        let event = match err {
            AuthError::OAuth {
                status: AccountStatus::TokenExpired,
                code,
                message,
                ..
            } => AccountEvent::TokenExpired {
                code: code.clone(),
                message: message.clone(),
            },
            AuthError::OAuth {
                status: AccountStatus::LockedNeedsVerification,
                code,
                message,
                ..
            } => AccountEvent::AccountLocked {
                code: code.clone(),
                message: message.clone(),
            },
            AuthError::OAuth {
                status: AccountStatus::RateLimited,
                code,
                message,
                retry_after_ms,
            } => AccountEvent::RateLimited {
                retry_after_ms: *retry_after_ms,
                code: code.clone(),
                message: message.clone(),
            },
            _ => AccountEvent::TransientError {
                code: err.code(),
                message: err.to_string(),
            },
        };
        let transition = apply_transition(&current, event, now_ms, 0);
        let _ = self
            .store
            .update_account_state(account.id, &transition.next, now_ms);
    }
}

fn resolve_protocol(configured: ProtocolKind, scope: &str, access_token: &str) -> ProtocolKind {
    if configured != ProtocolKind::Auto {
        return configured;
    }
    detect_protocol_from_token(scope, access_token).unwrap_or(ProtocolKind::Graph)
}

/// Exchanges a Thunderbird refresh token at Microsoft's v2.0 token endpoint.
/// Deliberately omits `scope` so Microsoft preserves the original grant scopes
/// (sending narrow scopes causes `invalid_grant` / `AADSTS70000` on existing Thunderbird grants).
pub async fn exchange_refresh_token(
    client: &reqwest::Client,
    token_url: &str,
    client_id: &str,
    refresh_token: &SecretString,
) -> Result<TokenBundle, AuthError> {
    let params = [
        ("grant_type", "refresh_token"),
        ("client_id", client_id),
        ("refresh_token", refresh_token.expose()),
    ];
    post_token_form(client, token_url, &params).await
}

pub(crate) async fn post_token_form(
    client: &reqwest::Client,
    token_url: &str,
    params: &[(&str, &str)],
) -> Result<TokenBundle, AuthError> {
    let resp = client
        .post(token_url)
        .header("Accept", "application/json")
        .form(params)
        .send()
        .await
        .map_err(|e| AuthError::Network(e.to_string()))?;

    let status_code = resp.status().as_u16();
    let retry_after_ms = parse_retry_after_ms(resp.headers().get("retry-after"));
    let body_text = resp
        .text()
        .await
        .map_err(|e| AuthError::Network(e.to_string()))?;

    let parsed: Option<OAuthTokenResponse> = serde_json::from_str(&body_text).ok();

    if !(200..300).contains(&status_code) {
        let err_code = parsed
            .as_ref()
            .and_then(|p| p.error.as_deref())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("http_{status_code}"));
        let fallback = if status_code >= 500 {
            "Microsoft token endpoint unavailable"
        } else {
            "token request rejected"
        };
        let desc = clean_oauth_description(
            parsed.as_ref().and_then(|p| p.error_description.as_deref()),
            fallback,
        );
        let codes = parsed
            .as_ref()
            .map(|p| p.error_codes.as_slice())
            .unwrap_or(&[]);
        let acct_status = classify_oauth_error(status_code, &err_code, &desc, codes);
        return Err(AuthError::OAuth {
            status: acct_status,
            code: err_code,
            message: desc,
            retry_after_ms,
        });
    }

    let payload = parsed.ok_or_else(|| AuthError::OAuth {
        status: AccountStatus::Error,
        code: "invalid_json".into(),
        message: "Token endpoint returned non-JSON body".into(),
        retry_after_ms: None,
    })?;
    let access_raw = payload
        .access_token
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AuthError::OAuth {
            status: AccountStatus::Error,
            code: "missing_access_token".into(),
            message: "Token response missing access_token".into(),
            retry_after_ms: None,
        })?;
    let scope = payload.scope.unwrap_or_default();
    let detected_protocol = detect_protocol_from_token(&scope, &access_raw);
    let expires_in_secs = payload.expires_in.filter(|&v| v > 0).unwrap_or(3600);
    let refresh_token = payload
        .refresh_token
        .filter(|s| !s.is_empty())
        .map(SecretString::new);

    Ok(TokenBundle {
        access_token: SecretString::new(access_raw),
        refresh_token,
        expires_in_secs,
        scope,
        detected_protocol,
    })
}

pub(crate) fn parse_retry_after_ms(header: Option<&reqwest::header::HeaderValue>) -> Option<i64> {
    let raw = header?.to_str().ok()?.trim();
    if let Ok(secs) = raw.parse::<i64>() {
        return Some(secs.saturating_mul(1000));
    }
    None
}

#[cfg(test)]
mod tests {
    use outlook_core::THUNDERBIRD_CLIENT_ID;
    use outlook_core::import::{ImportParseOptions, parse_import_text};
    use outlook_store::{InMemoryKeyProvider, VaultCrypto};
    use wiremock::matchers::{body_string_contains, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    fn test_store_with_account() -> (Store, i64) {
        let crypto = VaultCrypto::from_provider(&InMemoryKeyProvider::from_bytes([9u8; 32]))
            .expect("crypto");
        let store = Store::open_in_memory(crypto).expect("store");
        let tok = "M.C501_BAY_initial_refresh_token_0123456789abcdefg";
        let parsed = parse_import_text(
            &format!("alice@outlook.com|pw|{tok}|{THUNDERBIRD_CLIENT_ID}|al"),
            ImportParseOptions::default(),
        );
        store
            .import_accounts(&parsed.accounts, false, 1000)
            .unwrap();
        let id = store
            .get_account_by_email("alice@outlook.com")
            .unwrap()
            .unwrap()
            .id;
        (store, id)
    }

    #[tokio::test]
    async fn refresh_omits_scope_persists_rotated_token_and_coalesces_concurrent_callers() {
        let server = MockServer::start().await;
        let rotated = "M.C501_BAY_rotated_refresh_token_0123456789abcdefg";

        Mock::given(method("POST"))
            .and(path("/token"))
            .and(body_string_contains("grant_type=refresh_token"))
            .and(body_string_contains(THUNDERBIRD_CLIENT_ID))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(Duration::from_millis(40))
                    .set_body_json(serde_json::json!({
                        "access_token": "acc_token_v1",
                        "refresh_token": rotated,
                        "expires_in": 3600,
                        "scope": "https://graph.microsoft.com/Mail.ReadWrite offline_access"
                    })),
            )
            .expect(1) // 10 concurrent tasks MUST coalesce into 1 HTTP refresh!
            .mount(&server)
            .await;

        let (store, id) = test_store_with_account();
        let endpoints = OAuthEndpoints {
            token_url: format!("{}/token", server.uri()),
            ..Default::default()
        };
        let mgr = TokenManager::new(store.clone(), endpoints).unwrap();

        let mut handles = Vec::new();
        for _ in 0..10 {
            let m = mgr.clone();
            handles.push(tokio::spawn(async move {
                m.get_valid_access_token(id, 5_000, false).await
            }));
        }
        for h in handles {
            let tok = h.await.unwrap().unwrap();
            assert_eq!(tok.access_token.expose(), "acc_token_v1");
            assert_eq!(tok.protocol, ProtocolKind::Graph);
        }

        // Verify no `scope=` was sent in the refresh POST body.
        let reqs = server.received_requests().await.unwrap();
        assert_eq!(reqs.len(), 1);
        let body = String::from_utf8_lossy(&reqs[0].body);
        assert!(
            !body.contains("scope="),
            "refresh must not send scope: {body}"
        );

        // Verify rotated refresh token was persisted.
        assert_eq!(
            store.get_refresh_token(id).unwrap().unwrap().expose(),
            rotated
        );
    }

    #[tokio::test]
    async fn invalid_grant_marks_account_token_expired() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(400).set_body_json(serde_json::json!({
                "error": "invalid_grant",
                "error_description": "AADSTS700082: refresh token expired",
                "error_codes": [700082]
            })))
            .mount(&server)
            .await;

        let (store, id) = test_store_with_account();
        let mgr = TokenManager::new(
            store.clone(),
            OAuthEndpoints {
                token_url: format!("{}/token", server.uri()),
                ..Default::default()
            },
        )
        .unwrap();

        let err = mgr
            .get_valid_access_token(id, 5_000, false)
            .await
            .unwrap_err();
        assert_eq!(err.account_status(), AccountStatus::TokenExpired);
        let acct = store.get_account(id).unwrap().unwrap();
        assert_eq!(acct.status, AccountStatus::TokenExpired);
        assert_eq!(acct.last_error_code.as_deref(), Some("invalid_grant"));
    }

    #[tokio::test]
    async fn sign_out_during_in_flight_refresh_is_not_undone() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(Duration::from_millis(80))
                    .set_body_json(serde_json::json!({
                        "access_token": "acc_after_signout",
                        "refresh_token": "M.C501_BAY_should_not_be_saved_0123456789abcdef",
                        "expires_in": 3600,
                        "scope": "Mail.ReadWrite"
                    })),
            )
            .mount(&server)
            .await;

        let (store, id) = test_store_with_account();
        let mgr = TokenManager::new(
            store.clone(),
            OAuthEndpoints {
                token_url: format!("{}/token", server.uri()),
                ..Default::default()
            },
        )
        .unwrap();

        let m = mgr.clone();
        let refresh_task =
            tokio::spawn(async move { m.get_valid_access_token(id, 5_000, false).await });

        tokio::time::sleep(Duration::from_millis(20)).await;
        store.clear_account_tokens(id, 6_000).unwrap();

        let res = refresh_task.await.unwrap();
        assert!(res.is_err(), "in-flight refresh must fail after sign-out");
        let acct = store.get_account(id).unwrap().unwrap();
        assert_eq!(acct.status, AccountStatus::NotLoggedIn);
        assert!(!acct.has_refresh_token);
    }

    #[tokio::test]
    async fn refresh_with_mixed_scope_keeps_graph_and_imap_only_import_switches() {
        let mixed = "https://graph.microsoft.com/Mail.ReadWrite \
            https://outlook.office.com/IMAP.AccessAsUser.All";
        let imap_only = "https://outlook.office.com/IMAP.AccessAsUser.All offline_access";
        for (configured, scope, expected) in [
            (ProtocolKind::Auto, mixed, ProtocolKind::Graph),
            (ProtocolKind::Graph, mixed, ProtocolKind::Graph),
            (ProtocolKind::Graph, imap_only, ProtocolKind::Graph),
            (ProtocolKind::Auto, imap_only, ProtocolKind::Imap),
        ] {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/token"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "access_token": "opaque_access_token",
                    "expires_in": 3600,
                    "scope": scope
                })))
                .mount(&server)
                .await;
            let (store, id) = test_store_with_account();
            if configured != ProtocolKind::Auto {
                store
                    .save_rotated_tokens(&outlook_store::RotateTokensInput {
                        account_id: id,
                        email: "alice@outlook.com",
                        refresh_token: &SecretString::new("signed-in-refresh"),
                        access_token: &SecretString::new("signed-in-access"),
                        access_expires_at: 2_000,
                        scope,
                        detected_protocol: Some(configured),
                        client_id: None,
                        now_ms: 1_500,
                    })
                    .unwrap();
            }
            let manager = TokenManager::new(
                store.clone(),
                OAuthEndpoints {
                    token_url: format!("{}/token", server.uri()),
                    ..OAuthEndpoints::default()
                },
            )
            .unwrap();

            // Forced refresh, then the cached path.
            for force in [true, false] {
                let token = manager
                    .get_valid_access_token(id, 5_000, force)
                    .await
                    .unwrap();
                assert_eq!(token.protocol, expected, "{configured:?} {scope}");
            }
            let stored = store.get_account(id).unwrap().unwrap().protocol;
            assert_eq!(stored, expected, "{configured:?} {scope}");
        }
    }
}
