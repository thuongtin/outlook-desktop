use std::time::Duration;

use outlook_core::{AccountStatus, ProtocolKind};
use serde::Deserialize;
use tokio::sync::oneshot;

use crate::config::{OAuthEndpoints, scopes_for_protocol};
use crate::error::{AuthError, clean_oauth_description};
use crate::refresh::{TokenBundle, post_token_form};

#[derive(Debug, Clone)]
pub struct DeviceCodeChallenge {
    pub user_code: String,
    pub device_code: String,
    pub verification_uri: String,
    pub expires_in_secs: u64,
    pub interval_secs: u64,
    pub message: String,
}

#[derive(Debug)]
pub enum DevicePollOutcome {
    Pending,
    SlowDown,
    Completed(TokenBundle),
}

#[derive(Deserialize)]
struct DeviceCodeResponse {
    user_code: Option<String>,
    device_code: Option<String>,
    verification_uri: Option<String>,
    expires_in: Option<u64>,
    interval: Option<u64>,
    message: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

pub async fn start_device_code(
    client: &reqwest::Client,
    endpoints: &OAuthEndpoints,
    client_id: &str,
    protocol: ProtocolKind,
) -> Result<DeviceCodeChallenge, AuthError> {
    let scope = scopes_for_protocol(protocol);
    let resp = client
        .post(&endpoints.device_code_url)
        .header("Accept", "application/json")
        .form(&[("client_id", client_id), ("scope", scope)])
        .send()
        .await
        .map_err(|e| AuthError::Network(e.to_string()))?;

    let status = resp.status().as_u16();
    let text = resp
        .text()
        .await
        .map_err(|e| AuthError::Network(e.to_string()))?;
    let parsed: DeviceCodeResponse = serde_json::from_str(&text).map_err(|_| AuthError::OAuth {
        status: AccountStatus::Error,
        code: format!("http_{status}"),
        message: "Device code endpoint returned invalid JSON".into(),
        retry_after_ms: None,
    })?;

    if !(200..300).contains(&status) {
        let code = parsed.error.unwrap_or_else(|| format!("http_{status}"));
        let msg = clean_oauth_description(
            parsed.error_description.as_deref(),
            "device code request failed",
        );
        return Err(AuthError::OAuth {
            status: AccountStatus::Error,
            code,
            message: msg,
            retry_after_ms: None,
        });
    }

    let user_code = parsed.user_code.ok_or_else(|| AuthError::OAuth {
        status: AccountStatus::Error,
        code: "invalid_response".into(),
        message: "Missing user_code".into(),
        retry_after_ms: None,
    })?;
    let device_code = parsed.device_code.ok_or_else(|| AuthError::OAuth {
        status: AccountStatus::Error,
        code: "invalid_response".into(),
        message: "Missing device_code".into(),
        retry_after_ms: None,
    })?;
    let verification_uri = parsed
        .verification_uri
        .unwrap_or_else(|| "https://microsoft.com/devicelogin".into());
    let message = parsed
        .message
        .unwrap_or_else(|| format!("Open {verification_uri} and enter code {user_code}"));

    Ok(DeviceCodeChallenge {
        user_code,
        device_code,
        verification_uri,
        expires_in_secs: parsed.expires_in.unwrap_or(900).max(60),
        interval_secs: parsed.interval.unwrap_or(5).max(1),
        message,
    })
}

pub async fn poll_device_code_once(
    client: &reqwest::Client,
    token_url: &str,
    client_id: &str,
    device_code: &str,
) -> Result<DevicePollOutcome, AuthError> {
    let params = [
        ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
        ("client_id", client_id),
        ("device_code", device_code),
    ];
    match post_token_form(client, token_url, &params).await {
        Ok(bundle) => Ok(DevicePollOutcome::Completed(bundle)),
        Err(AuthError::OAuth { code, .. }) if code == "authorization_pending" => {
            Ok(DevicePollOutcome::Pending)
        }
        Err(AuthError::OAuth { code, .. }) if code == "slow_down" => {
            Ok(DevicePollOutcome::SlowDown)
        }
        Err(AuthError::OAuth { code, .. }) if code == "expired_token" => Err(AuthError::TimedOut),
        Err(other) => Err(other),
    }
}

pub async fn poll_device_code_until_complete(
    client: &reqwest::Client,
    endpoints: &OAuthEndpoints,
    client_id: &str,
    challenge: &DeviceCodeChallenge,
    mut cancel_rx: oneshot::Receiver<()>,
) -> Result<TokenBundle, AuthError> {
    let mut interval = Duration::from_secs(challenge.interval_secs);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(challenge.expires_in_secs);

    loop {
        if tokio::time::Instant::now() >= deadline {
            return Err(AuthError::TimedOut);
        }
        tokio::select! {
            _ = &mut cancel_rx => return Err(AuthError::Cancelled),
            _ = tokio::time::sleep(interval) => {}
        }
        match poll_device_code_once(
            client,
            &endpoints.token_url,
            client_id,
            &challenge.device_code,
        )
        .await?
        {
            DevicePollOutcome::Pending => continue,
            DevicePollOutcome::SlowDown => {
                interval += Duration::from_secs(5);
            }
            DevicePollOutcome::Completed(bundle) => return Ok(bundle),
        }
    }
}

#[cfg(test)]
mod tests {
    use outlook_core::THUNDERBIRD_CLIENT_ID;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    #[tokio::test]
    async fn device_code_start_and_poll_sequence() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/devicecode"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "user_code": "ABCD1234",
                "device_code": "dev_code_xyz",
                "verification_uri": "https://microsoft.com/devicelogin",
                "expires_in": 600,
                "interval": 1
            })))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(400).set_body_json(serde_json::json!({
                "error": "authorization_pending",
                "error_description": "Waiting for user"
            })))
            .up_to_n_times(1)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "acc_dev",
                "refresh_token": "M.C501_BAY_dev_refresh_0123456789abcdefghijk",
                "expires_in": 3600,
                "scope": "https://outlook.office.com/IMAP.AccessAsUser.All offline_access"
            })))
            .mount(&server)
            .await;

        let endpoints = OAuthEndpoints {
            device_code_url: format!("{}/devicecode", server.uri()),
            token_url: format!("{}/token", server.uri()),
            ..Default::default()
        };
        let client = reqwest::Client::new();
        let ch = start_device_code(
            &client,
            &endpoints,
            THUNDERBIRD_CLIENT_ID,
            ProtocolKind::Imap,
        )
        .await
        .unwrap();
        assert_eq!(ch.user_code, "ABCD1234");

        let p1 = poll_device_code_once(
            &client,
            &endpoints.token_url,
            THUNDERBIRD_CLIENT_ID,
            &ch.device_code,
        )
        .await
        .unwrap();
        assert!(matches!(p1, DevicePollOutcome::Pending));

        let p2 = poll_device_code_once(
            &client,
            &endpoints.token_url,
            THUNDERBIRD_CLIENT_ID,
            &ch.device_code,
        )
        .await
        .unwrap();
        match p2 {
            DevicePollOutcome::Completed(b) => {
                assert_eq!(b.access_token.expose(), "acc_dev");
                assert_eq!(b.detected_protocol, Some(ProtocolKind::Imap));
            }
            _ => panic!("expected completed bundle"),
        }
    }
}
