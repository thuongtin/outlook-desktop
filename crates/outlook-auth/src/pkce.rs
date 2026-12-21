use std::collections::HashMap;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use outlook_core::ProtocolKind;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use url::Url;

use crate::config::{OAuthEndpoints, scopes_for_protocol};
use crate::error::AuthError;
use crate::refresh::{TokenBundle, post_token_form};

#[derive(Debug, Clone)]
pub struct PkcePair {
    pub verifier: String,
    pub challenge: String,
}

/// Generates an RFC 7636 S256 PKCE verifier (64 random bytes -> 86 base64url chars) and challenge.
pub fn generate_pkce_pair() -> Result<PkcePair, AuthError> {
    let mut verifier_bytes = [0u8; 64];
    getrandom::fill(&mut verifier_bytes)
        .map_err(|_| AuthError::Network("failed to generate PKCE randomness".into()))?;
    let verifier = URL_SAFE_NO_PAD.encode(verifier_bytes);
    let digest = Sha256::digest(verifier.as_bytes());
    let challenge = URL_SAFE_NO_PAD.encode(digest);
    Ok(PkcePair {
        verifier,
        challenge,
    })
}

fn generate_state() -> Result<String, AuthError> {
    let mut state_bytes = [0u8; 32];
    getrandom::fill(&mut state_bytes)
        .map_err(|_| AuthError::Network("failed to generate OAuth state".into()))?;
    Ok(URL_SAFE_NO_PAD.encode(state_bytes))
}

pub struct LoopbackLoginSession {
    pub authorize_url: String,
    pub redirect_uri: String,
    pub state: String,
    code_verifier: String,
    client_id: String,
    token_url: String,
    listener: TcpListener,
}

impl LoopbackLoginSession {
    /// Binds an ephemeral loopback listener on `127.0.0.1:0` and constructs the RFC 8252 + PKCE
    /// Microsoft authorization URL for Thunderbird's public client ID.
    pub async fn start(
        endpoints: &OAuthEndpoints,
        client_id: &str,
        protocol: ProtocolKind,
        login_hint: Option<&str>,
    ) -> Result<Self, AuthError> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let redirect_uri = format!("http://127.0.0.1:{port}");
        let pkce = generate_pkce_pair()?;
        let state = generate_state()?;
        let scope = scopes_for_protocol(protocol);

        let mut url = Url::parse(&endpoints.authorize_url)
            .map_err(|e| AuthError::Network(format!("invalid authorize_url: {e}")))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("client_id", client_id);
            pairs.append_pair("response_type", "code");
            pairs.append_pair("redirect_uri", &redirect_uri);
            pairs.append_pair("response_mode", "query");
            pairs.append_pair("scope", scope);
            pairs.append_pair("state", &state);
            pairs.append_pair("code_challenge", &pkce.challenge);
            pairs.append_pair("code_challenge_method", "S256");
            if let Some(hint) = login_hint.filter(|h| !h.trim().is_empty()) {
                pairs.append_pair("login_hint", hint.trim());
            } else {
                pairs.append_pair("prompt", "select_account");
            }
        }

        Ok(Self {
            authorize_url: url.into(),
            redirect_uri,
            state,
            code_verifier: pkce.verifier,
            client_id: client_id.to_owned(),
            token_url: endpoints.token_url.clone(),
            listener,
        })
    }

    /// Waits for the browser redirect callback, verifies `state`, exchanges the authorization code
    /// with PKCE `code_verifier`, and returns the resulting token bundle.
    pub async fn complete(
        self,
        client: &reqwest::Client,
        timeout: Duration,
        mut cancel_rx: oneshot::Receiver<()>,
    ) -> Result<TokenBundle, AuthError> {
        let (mut stream, _) = tokio::select! {
            _ = &mut cancel_rx => return Err(AuthError::Cancelled),
            accepted = tokio::time::timeout(timeout, self.listener.accept()) => {
                match accepted {
                    Ok(Ok(pair)) => pair,
                    Ok(Err(e)) => return Err(AuthError::Io(e)),
                    Err(_) => return Err(AuthError::TimedOut),
                }
            }
        };

        // Accumulate until the full HTTP request line (ending in \r\n or \n) arrives so
        // TCP fragmentation across multiple reads never truncates `code` or `state`.
        const MAX_REQ_BYTES: usize = 16 * 1024;
        let mut buf = Vec::with_capacity(1024);
        let mut chunk = [0u8; 1024];
        let read_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while !buf.contains(&b'\n') && buf.len() < MAX_REQ_BYTES {
            let remaining = read_deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(AuthError::TimedOut);
            }
            let n = tokio::select! {
                _ = &mut cancel_rx => return Err(AuthError::Cancelled),
                res = tokio::time::timeout(remaining, stream.read(&mut chunk)) => {
                    match res {
                        Ok(Ok(n)) => n,
                        Ok(Err(e)) => return Err(AuthError::Io(e)),
                        Err(_) => return Err(AuthError::TimedOut),
                    }
                }
            };
            if n == 0 {
                break;
            }
            let take = n.min(MAX_REQ_BYTES - buf.len());
            buf.extend_from_slice(&chunk[..take]);
        }
        let req_text = String::from_utf8_lossy(&buf);
        let request_target = req_text
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .unwrap_or("/");

        let full_url = Url::parse(&format!("http://127.0.0.1{request_target}"))
            .map_err(|_| AuthError::Network("malformed callback URL".into()))?;
        let params: HashMap<String, String> = full_url.query_pairs().into_owned().collect();

        if let Some(err_code) = params.get("error") {
            let desc = params
                .get("error_description")
                .map(String::as_str)
                .unwrap_or("sign-in rejected");
            let _ = send_html_response(
                &mut stream,
                "400 Bad Request",
                "Sign-in was cancelled or rejected. You can close this tab and return to Outlook Desktop.",
            )
            .await;
            let status = crate::error::classify_oauth_error(400, err_code, desc, &[]);
            return Err(AuthError::OAuth {
                status,
                code: err_code.clone(),
                message: crate::error::clean_oauth_description(Some(desc), "sign-in rejected"),
                retry_after_ms: None,
            });
        }

        let returned_state = params.get("state").map(String::as_str).unwrap_or("");
        if returned_state != self.state {
            let _ = send_html_response(
                &mut stream,
                "400 Bad Request",
                "Invalid OAuth state parameter. Please restart sign-in from Outlook Desktop.",
            )
            .await;
            return Err(AuthError::StateMismatch);
        }

        let Some(code) = params.get("code").filter(|c| !c.is_empty()) else {
            let _ = send_html_response(
                &mut stream,
                "400 Bad Request",
                "Missing authorization code. Please retry from Outlook Desktop.",
            )
            .await;
            return Err(AuthError::Network("callback missing code".into()));
        };

        let _ = send_html_response(
            &mut stream,
            "200 OK",
            "Signed in successfully. You can close this tab and return to Outlook Desktop.",
        )
        .await;

        let form = [
            ("grant_type", "authorization_code"),
            ("client_id", self.client_id.as_str()),
            ("code", code.as_str()),
            ("redirect_uri", self.redirect_uri.as_str()),
            ("code_verifier", self.code_verifier.as_str()),
        ];
        post_token_form(client, &self.token_url, &form).await
    }
}

async fn send_html_response(
    stream: &mut tokio::net::TcpStream,
    status: &str,
    message: &str,
) -> std::io::Result<()> {
    let body = format!(
        "<!doctype html><html><head><meta charset='utf-8'><title>Outlook Desktop</title>\
         <style>body{{font-family:-apple-system,sans-serif;max-width:480px;margin:80px auto;padding:24px;color:#111827;}}\
         h1{{font-size:18px;margin-bottom:8px;}}p{{color:#4b5563;line-height:1.5;}}</style></head>\
         <body><h1>Outlook Desktop</h1><p>{message}</p></body></html>"
    );
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.flush().await
}

#[cfg(test)]
mod tests {
    use outlook_core::THUNDERBIRD_CLIENT_ID;
    use tokio::io::AsyncWriteExt;
    use tokio::net::TcpStream;
    use wiremock::matchers::{body_string_contains, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    #[tokio::test]
    async fn loopback_pkce_exchanges_code_and_rejects_state_mismatch() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .and(body_string_contains("grant_type=authorization_code"))
            .and(body_string_contains("code=auth_code_123"))
            .and(body_string_contains("code_verifier="))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "acc_pkce",
                "refresh_token": "M.C501_BAY_pkce_refresh_0123456789abcdefghijk",
                "expires_in": 3600,
                "scope": "https://graph.microsoft.com/Mail.ReadWrite offline_access"
            })))
            .mount(&server)
            .await;

        let endpoints = OAuthEndpoints {
            token_url: format!("{}/token", server.uri()),
            ..Default::default()
        };
        let client = reqwest::Client::new();

        // 1. State mismatch rejected
        let session_bad = LoopbackLoginSession::start(
            &endpoints,
            THUNDERBIRD_CLIENT_ID,
            ProtocolKind::Graph,
            Some("alice@outlook.com"),
        )
        .await
        .unwrap();
        let addr_bad = session_bad.redirect_uri.replace("http://", "");
        let (_tx1, rx1) = oneshot::channel();
        let h_bad = tokio::spawn(async move {
            session_bad
                .complete(&client, Duration::from_secs(5), rx1)
                .await
        });
        let mut s = TcpStream::connect(&addr_bad).await.unwrap();
        s.write_all(b"GET /?code=x&state=wrong HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .await
            .unwrap();
        assert!(matches!(
            h_bad.await.unwrap(),
            Err(AuthError::StateMismatch)
        ));

        // 2. Valid PKCE callback fragmented across multiple TCP writes succeeds
        let client2 = reqwest::Client::new();
        let session_ok = LoopbackLoginSession::start(
            &endpoints,
            THUNDERBIRD_CLIENT_ID,
            ProtocolKind::Graph,
            Some("alice@outlook.com"),
        )
        .await
        .unwrap();
        assert!(
            session_ok
                .authorize_url
                .contains("code_challenge_method=S256")
        );
        assert!(
            session_ok
                .authorize_url
                .contains("login_hint=alice%40outlook.com")
        );
        let addr_ok = session_ok.redirect_uri.replace("http://", "");
        let state_ok = session_ok.state.clone();
        let (_tx2, rx2) = oneshot::channel();
        let h_ok = tokio::spawn(async move {
            session_ok
                .complete(&client2, Duration::from_secs(5), rx2)
                .await
        });
        let mut s2 = TcpStream::connect(&addr_ok).await.unwrap();
        s2.write_all(b"GET /?code=auth_code_").await.unwrap();
        s2.flush().await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        let tail = format!("123&state={state_ok} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        s2.write_all(tail.as_bytes()).await.unwrap();
        let bundle = h_ok.await.unwrap().unwrap();
        assert_eq!(bundle.access_token.expose(), "acc_pkce");
        assert_eq!(bundle.detected_protocol, Some(ProtocolKind::Graph));
    }
}
