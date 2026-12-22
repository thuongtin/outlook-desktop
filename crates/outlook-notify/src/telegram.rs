//! The one Bot API call the app makes: `sendMessage`.
//!
//! The token is part of the URL, so no `reqwest::Error`, URL or raw response ever leaves
//! this module.

use std::time::Duration;

use outlook_core::{SecretString, sanitize_error_message};
use serde::Deserialize;

const BASE_URL: &str = "https://api.telegram.org";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const DEFAULT_RETRY_AFTER_S: u64 = 30;

/// What is known about a send attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TelegramOutcome {
    Sent {
        message_id: i64,
    },
    RateLimited {
        retry_after_s: u64,
    },
    /// The group became a supergroup with a new id.
    Migrated {
        chat_id: i64,
    },
    /// Telegram did not accept the message, so sending again cannot duplicate it.
    RetryLater {
        code: String,
    },
    Rejected {
        code: String,
    },
    InvalidToken,
    /// The message may have been delivered.
    Unknown {
        code: String,
    },
}

/// Whether a pasted value has the shape of a bot token (`<digits>:<key>`).
pub fn is_bot_token(value: &str) -> bool {
    value.split_once(':').is_some_and(|(id, key)| {
        !id.is_empty()
            && id.bytes().all(|b| b.is_ascii_digit())
            && !key.is_empty()
            && key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    })
}

#[derive(Deserialize)]
struct ApiReply {
    ok: bool,
    error_code: Option<u16>,
    description: Option<String>,
    parameters: Option<ApiParameters>,
    result: Option<ApiResult>,
}

#[derive(Deserialize)]
struct ApiParameters {
    retry_after: Option<u64>,
    migrate_to_chat_id: Option<i64>,
}

#[derive(Deserialize)]
struct ApiResult {
    message_id: i64,
}

#[derive(Clone)]
pub struct TelegramClient {
    http: Option<reqwest::Client>,
    base: String,
}

impl Default for TelegramClient {
    fn default() -> Self {
        Self::new()
    }
}

impl TelegramClient {
    pub fn new() -> Self {
        Self::with_base(BASE_URL.to_owned(), REQUEST_TIMEOUT)
    }

    fn with_base(base: String, timeout: Duration) -> Self {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(timeout)
            .build()
            .ok();
        Self { http, base }
    }

    #[cfg(test)]
    pub(crate) fn for_test(base: String, timeout: Duration) -> Self {
        Self::with_base(base, timeout)
    }

    pub async fn send_message(
        &self,
        token: &SecretString,
        chat_id: &str,
        text: &str,
    ) -> TelegramOutcome {
        if !is_bot_token(token.expose()) {
            return TelegramOutcome::InvalidToken;
        }
        let Some(http) = &self.http else {
            return TelegramOutcome::RetryLater {
                code: "client_setup".into(),
            };
        };
        let url = format!("{}/bot{}/sendMessage", self.base, token.expose());
        let body = serde_json::json!({
            "chat_id": chat_id,
            "text": text,
            "link_preview_options": { "is_disabled": true },
        });
        let response = match http.post(url).json(&body).send().await {
            Ok(response) => response,
            // Nothing was written to Telegram if the connection never opened.
            Err(e) if e.is_connect() => {
                return TelegramOutcome::RetryLater {
                    code: "connect".into(),
                };
            }
            Err(e) => {
                let code = if e.is_timeout() { "timeout" } else { "network" };
                return TelegramOutcome::Unknown { code: code.into() };
            }
        };
        let status = response.status().as_u16();
        let reply = response.json::<ApiReply>().await.ok();
        classify(status, reply, token)
    }
}

fn classify(status: u16, reply: Option<ApiReply>, token: &SecretString) -> TelegramOutcome {
    let Some(reply) = reply else {
        return match status {
            429 => TelegramOutcome::RateLimited {
                retry_after_s: DEFAULT_RETRY_AFTER_S,
            },
            401 => TelegramOutcome::InvalidToken,
            _ => TelegramOutcome::Unknown {
                code: format!("http_{status}"),
            },
        };
    };
    if reply.ok {
        return match reply.result {
            Some(result) => TelegramOutcome::Sent {
                message_id: result.message_id,
            },
            None => TelegramOutcome::Unknown {
                code: "no_result".into(),
            },
        };
    }
    let code = reply.error_code.unwrap_or(status);
    let parameters = reply.parameters;
    if let Some(chat_id) = parameters.as_ref().and_then(|p| p.migrate_to_chat_id) {
        return TelegramOutcome::Migrated { chat_id };
    }
    match code {
        429 => TelegramOutcome::RateLimited {
            retry_after_s: parameters
                .and_then(|p| p.retry_after)
                .unwrap_or(DEFAULT_RETRY_AFTER_S),
        },
        // Telegram answers 404 to a token it cannot parse.
        401 | 404 => TelegramOutcome::InvalidToken,
        500..=599 => TelegramOutcome::RetryLater {
            code: format!("http_{code}"),
        },
        _ => {
            let description = reply
                .description
                .unwrap_or_default()
                .replace(token.expose(), "[REDACTED]");
            TelegramOutcome::Rejected {
                code: sanitize_error_message(&format!("{code} {description}"), 120),
            }
        }
    }
}

#[cfg(test)]
#[path = "telegram_tests.rs"]
mod tests;
